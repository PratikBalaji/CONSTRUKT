//! Low-level GDSII records: the binary building blocks of a stream.
//!
//! Every record is a 4-byte header (big-endian `u16` total length, record
//! type, data type) followed by a payload of `length - 4` bytes.

use std::io::{self, Read, Write};
use std::num::FpCategory;

use crate::error::{Error, Result};

/// Record type codes used by this crate.
pub(crate) mod rt {
    pub const HEADER: u8 = 0x00;
    pub const BGNLIB: u8 = 0x01;
    pub const LIBNAME: u8 = 0x02;
    pub const UNITS: u8 = 0x03;
    pub const ENDLIB: u8 = 0x04;
    pub const BGNSTR: u8 = 0x05;
    pub const STRNAME: u8 = 0x06;
    pub const ENDSTR: u8 = 0x07;
    pub const BOUNDARY: u8 = 0x08;
    pub const PATH: u8 = 0x09;
    pub const SREF: u8 = 0x0A;
    pub const AREF: u8 = 0x0B;
    pub const TEXT: u8 = 0x0C;
    pub const LAYER: u8 = 0x0D;
    pub const DATATYPE: u8 = 0x0E;
    pub const WIDTH: u8 = 0x0F;
    pub const XY: u8 = 0x10;
    pub const ENDEL: u8 = 0x11;
    pub const SNAME: u8 = 0x12;
    pub const COLROW: u8 = 0x13;
    pub const NODE: u8 = 0x15;
    pub const TEXTTYPE: u8 = 0x16;
    pub const STRING: u8 = 0x19;
    pub const STRANS: u8 = 0x1A;
    pub const MAG: u8 = 0x1B;
    pub const ANGLE: u8 = 0x1C;
    pub const PATHTYPE: u8 = 0x21;
    pub const BOX: u8 = 0x2D;
    pub const BOXTYPE: u8 = 0x2E;
    pub const BGNEXTN: u8 = 0x30;
    pub const ENDEXTN: u8 = 0x31;
}

/// Payload data type codes.
pub(crate) mod dt {
    pub const NONE: u8 = 0;
    pub const BITARRAY: u8 = 1;
    pub const INT2: u8 = 2;
    pub const INT4: u8 = 3;
    pub const REAL8: u8 = 5;
    pub const ASCII: u8 = 6;
}

/// One decoded record.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub rtype: u8,
    pub dtype: u8,
    pub data: Vec<u8>,
    /// Byte offset of the record header in the stream, for error messages.
    pub offset: u64,
}

impl Record {
    fn check(&self, dtype: u8, unit: usize, what: &str) -> Result<()> {
        if self.dtype != dtype {
            return Err(Error::malformed(
                self.offset,
                format!(
                    "record 0x{:02X}: expected {what} data, found data type {}",
                    self.rtype, self.dtype
                ),
            ));
        }
        if !self.data.len().is_multiple_of(unit) {
            return Err(Error::malformed(
                self.offset,
                format!(
                    "record 0x{:02X}: payload of {} bytes is not a whole number of {what} values",
                    self.rtype,
                    self.data.len()
                ),
            ));
        }
        Ok(())
    }

    pub fn i16s(&self) -> Result<Vec<i16>> {
        self.check(dt::INT2, 2, "2-byte integer")?;
        Ok(self
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_be_bytes(*c))
            .collect())
    }

    pub fn i16(&self) -> Result<i16> {
        self.i16s()?
            .first()
            .copied()
            .ok_or_else(|| Error::malformed(self.offset, "empty 2-byte integer record"))
    }

    pub fn i32s(&self) -> Result<Vec<i32>> {
        self.check(dt::INT4, 4, "4-byte integer")?;
        Ok(self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_be_bytes(*c))
            .collect())
    }

    pub fn i32(&self) -> Result<i32> {
        self.i32s()?
            .first()
            .copied()
            .ok_or_else(|| Error::malformed(self.offset, "empty 4-byte integer record"))
    }

    pub fn f64s(&self) -> Result<Vec<f64>> {
        self.check(dt::REAL8, 8, "8-byte real")?;
        Ok(self
            .data
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| decode_real8(*c))
            .collect())
    }

    pub fn f64(&self) -> Result<f64> {
        self.f64s()?
            .first()
            .copied()
            .ok_or_else(|| Error::malformed(self.offset, "empty 8-byte real record"))
    }

    pub fn bits(&self) -> Result<u16> {
        self.check(dt::BITARRAY, 2, "bit array")?;
        match self.data.as_slice() {
            [a, b, ..] => Ok(u16::from_be_bytes([*a, *b])),
            _ => Err(Error::malformed(self.offset, "empty bit array record")),
        }
    }

    /// Decodes an ASCII payload, dropping the NUL padding GDSII uses for odd lengths.
    pub fn ascii(&self) -> Result<String> {
        self.check(dt::ASCII, 1, "ASCII")?;
        let end = self.data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        Ok(String::from_utf8_lossy(&self.data[..end]).into_owned())
    }
}

/// Reads records one at a time from a byte stream.
pub(crate) struct RecordReader<R> {
    inner: R,
    offset: u64,
}

impl<R: Read> RecordReader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner, offset: 0 }
    }

    /// Returns the next record, or `None` at a clean end of stream.
    pub fn next_record(&mut self) -> Result<Option<Record>> {
        let offset = self.offset;
        let mut header = [0u8; 4];
        if !read_exact_or_eof(&mut self.inner, &mut header)? {
            return Ok(None);
        }
        let len = u16::from_be_bytes([header[0], header[1]]);
        if len < 4 || !len.is_multiple_of(2) {
            return Err(Error::malformed(
                offset,
                format!("invalid record length {len}"),
            ));
        }
        let mut data = vec![0u8; usize::from(len - 4)];
        self.inner.read_exact(&mut data).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                Error::malformed(offset, "stream ends in the middle of a record")
            } else {
                Error::Io(e)
            }
        })?;
        self.offset += u64::from(len);
        Ok(Some(Record {
            rtype: header[2],
            dtype: header[3],
            data,
            offset,
        }))
    }
}

/// Like `read_exact`, but returns `Ok(false)` if the stream is already at its end.
fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => {
                return Err(Error::malformed(
                    0,
                    "stream ends in the middle of a record header",
                ))
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::Io(e)),
        }
    }
    Ok(true)
}

/// Writes records to a byte stream.
pub(crate) struct RecordWriter<W> {
    inner: W,
}

impl<W: Write> RecordWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }

    pub fn into_inner(self) -> W {
        self.inner
    }

    fn raw(&mut self, rtype: u8, dtype: u8, payload: &[u8]) -> Result<()> {
        let len = u16::try_from(payload.len() + 4).map_err(|_| {
            Error::Unrepresentable(format!(
                "record 0x{rtype:02X} payload of {} bytes exceeds the 65531-byte limit",
                payload.len()
            ))
        })?;
        let [hi, lo] = len.to_be_bytes();
        self.inner.write_all(&[hi, lo, rtype, dtype])?;
        self.inner.write_all(payload)?;
        Ok(())
    }

    pub fn empty(&mut self, rtype: u8) -> Result<()> {
        self.raw(rtype, dt::NONE, &[])
    }

    pub fn i16s(&mut self, rtype: u8, values: &[i16]) -> Result<()> {
        let payload: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
        self.raw(rtype, dt::INT2, &payload)
    }

    pub fn i32s(&mut self, rtype: u8, values: &[i32]) -> Result<()> {
        let payload: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
        self.raw(rtype, dt::INT4, &payload)
    }

    pub fn f64s(&mut self, rtype: u8, values: &[f64]) -> Result<()> {
        let mut payload = Vec::with_capacity(values.len() * 8);
        for &v in values {
            payload.extend_from_slice(&encode_real8(v)?);
        }
        self.raw(rtype, dt::REAL8, &payload)
    }

    pub fn bits(&mut self, rtype: u8, value: u16) -> Result<()> {
        self.raw(rtype, dt::BITARRAY, &value.to_be_bytes())
    }

    pub fn ascii(&mut self, rtype: u8, s: &str) -> Result<()> {
        let mut payload = s.as_bytes().to_vec();
        if !payload.len().is_multiple_of(2) {
            payload.push(0);
        }
        self.raw(rtype, dt::ASCII, &payload)
    }
}

/// Decodes a GDSII 8-byte real.
///
/// The format predates IEEE 754: one sign bit, a 7-bit base-16 exponent in
/// excess-64 notation, and a 56-bit mantissa in `[1/16, 1)`.
pub(crate) fn decode_real8(b: [u8; 8]) -> f64 {
    let sign = if b[0] & 0x80 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from(b[0] & 0x7F) - 64;
    let mantissa = b[1..]
        .iter()
        .fold(0u64, |acc, &byte| (acc << 8) | u64::from(byte));
    // A 56-bit mantissa can exceed f64's 53 bits; for values written from an f64 it never does.
    #[allow(clippy::cast_precision_loss)]
    let fraction = mantissa as f64 / 2f64.powi(56);
    sign * fraction * 16f64.powi(exponent)
}

/// Encodes a value as a GDSII 8-byte real.
pub(crate) fn encode_real8(value: f64) -> Result<[u8; 8]> {
    match value.classify() {
        FpCategory::Zero => return Ok([0; 8]),
        FpCategory::Nan | FpCategory::Infinite => {
            return Err(Error::Unrepresentable(format!(
                "{value} is not a finite number"
            )))
        }
        FpCategory::Normal | FpCategory::Subnormal => {}
    }
    let mut fraction = value.abs();
    let mut exponent: i32 = 64;
    while fraction >= 1.0 {
        fraction /= 16.0;
        exponent += 1;
    }
    while fraction < 1.0 / 16.0 {
        fraction *= 16.0;
        exponent -= 1;
    }
    // `fraction` is in [1/16, 1) and has at most 53 significant bits starting at
    // 2^-4, so scaling by 2^56 gives an exact non-negative integer below 2^56.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mantissa = (fraction * 2f64.powi(56)) as u64;
    let exponent = u8::try_from(exponent)
        .ok()
        .filter(|e| *e <= 0x7F)
        .ok_or_else(|| Error::Unrepresentable(format!("{value} is out of GDSII real range")))?;
    let mut out = [0u8; 8];
    out[0] = exponent | if value < 0.0 { 0x80 } else { 0 };
    out[1..].copy_from_slice(&mantissa.to_be_bytes()[1..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64) {
        assert!((a - b).abs() <= b.abs() * 1e-15, "{a} is not close to {b}");
    }

    #[test]
    fn decodes_known_constants() {
        // 1e-3 and 1e-9 are the most common UNITS values in real files.
        assert_close(
            decode_real8([0x3E, 0x41, 0x89, 0x37, 0x4B, 0xC6, 0xA7, 0xEF]),
            1e-3,
        );
        assert_close(
            decode_real8([0x39, 0x44, 0xB8, 0x2F, 0xA0, 0x9B, 0x5A, 0x54]),
            1e-9,
        );
        assert_close(decode_real8([0x41, 0x10, 0, 0, 0, 0, 0, 0]), 1.0);
        assert_close(decode_real8([0xC1, 0x10, 0, 0, 0, 0, 0, 0]), -1.0);
    }

    #[test]
    fn encodes_known_constants() {
        assert_eq!(encode_real8(1.0).unwrap(), [0x41, 0x10, 0, 0, 0, 0, 0, 0]);
        // Files written by other tools often hold 1e-3 as ...A7 EF, produced from
        // the exact decimal. The nearest f64 to 1e-3 is a hair larger, so it
        // encodes as ...A7 F0. Both decode to 1e-3 at f64 precision.
        assert_eq!(
            encode_real8(1e-3).unwrap(),
            [0x3E, 0x41, 0x89, 0x37, 0x4B, 0xC6, 0xA7, 0xF0]
        );
        assert_eq!(encode_real8(0.0).unwrap(), [0; 8]);
    }

    #[test]
    fn real8_round_trips_bit_exactly() {
        // Every finite f64 in range fits the 56-bit mantissa, so the round trip is lossless.
        for v in [
            1e-9, 1e-3, 0.1, 0.5, 2.5, -2.5, 90.0, 270.0, 1234.5678, 1e20, -1e-20,
        ] {
            assert_eq!(
                decode_real8(encode_real8(v).unwrap()).to_bits(),
                v.to_bits()
            );
        }
    }

    #[test]
    fn real8_rejects_non_finite() {
        assert!(encode_real8(f64::NAN).is_err());
        assert!(encode_real8(f64::INFINITY).is_err());
    }

    #[test]
    fn ascii_strips_padding() {
        let r = Record {
            rtype: rt::LIBNAME,
            dtype: dt::ASCII,
            data: b"TOP\0".to_vec(),
            offset: 0,
        };
        assert_eq!(r.ascii().unwrap(), "TOP");
    }

    #[test]
    fn rejects_wrong_data_type() {
        let r = Record {
            rtype: rt::LAYER,
            dtype: dt::INT4,
            data: vec![0, 0, 0, 1],
            offset: 42,
        };
        let err = r.i16().unwrap_err();
        assert!(matches!(err, Error::Malformed { offset: 42, .. }));
    }
}
