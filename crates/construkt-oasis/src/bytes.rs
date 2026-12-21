//! The basic OASIS data types: variable-length integers, reals, strings
//! and the compact "delta" encodings of displacements.

use construkt_core::Point;

use crate::Error;

/// A cursor over the bytes of a file or of a decompressed block.
pub(crate) struct Bytes<'a> {
    data: &'a [u8],
    pos: usize,
    /// Where `data` starts in the file, for error messages. Inside a
    /// compressed block this is the block's own position.
    base: u64,
    in_block: bool,
}

impl<'a> Bytes<'a> {
    pub fn new(data: &'a [u8], base: u64, in_block: bool) -> Self {
        Self {
            data,
            pos: 0,
            base,
            in_block,
        }
    }

    /// Position in the file of the next byte (or of the compressed block).
    pub fn offset(&self) -> u64 {
        if self.in_block {
            self.base
        } else {
            self.base + self.pos as u64
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn error(&self, message: impl Into<String>) -> Error {
        Error::Malformed {
            offset: self.offset(),
            message: message.into(),
        }
    }

    pub fn byte(&mut self) -> Result<u8, Error> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| self.error("unexpected end of data"))?;
        self.pos += 1;
        Ok(b)
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.data.len())
            .ok_or_else(|| self.error("unexpected end of data"))?;
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// An unsigned integer: 7 bits per byte, lowest bits first, high bit
    /// set on every byte but the last.
    pub fn unsigned(&mut self) -> Result<u64, Error> {
        let mut value: u64 = 0;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            let bits = u64::from(b & 0x7f);
            if shift == 63 && bits > 1 {
                return Err(self.error("integer does not fit in 64 bits"));
            }
            value |= bits << shift;
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(self.error("integer does not fit in 64 bits"))
    }

    /// An unsigned integer that must fit in `i64` (sizes and counts used
    /// in coordinate arithmetic).
    pub fn length(&mut self) -> Result<i64, Error> {
        let v = self.unsigned()?;
        i64::try_from(v).map_err(|_| self.error("value too large"))
    }

    /// A signed integer: the lowest bit is the sign, the rest the size.
    pub fn signed(&mut self) -> Result<i64, Error> {
        let v = self.unsigned()?;
        let magnitude = i64::try_from(v >> 1).map_err(|_| self.error("value too large"))?;
        Ok(if v & 1 == 1 { -magnitude } else { magnitude })
    }

    /// A real number in one of OASIS's eight forms.
    pub fn real(&mut self) -> Result<f64, Error> {
        let kind = self.unsigned()?;
        // Precision loss is inherent: OASIS reals are converted to f64.
        #[allow(clippy::cast_precision_loss)]
        let whole = |v: u64| v as f64;
        let value = match kind {
            0 => whole(self.unsigned()?),
            1 => -whole(self.unsigned()?),
            2 => 1.0 / whole(self.unsigned()?),
            3 => -1.0 / whole(self.unsigned()?),
            4 => {
                let (n, d) = (self.unsigned()?, self.unsigned()?);
                whole(n) / whole(d)
            }
            5 => {
                let (n, d) = (self.unsigned()?, self.unsigned()?);
                -whole(n) / whole(d)
            }
            6 => {
                let b = self.take(4)?;
                f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            7 => {
                let b = self.take(8)?;
                f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
            }
            _ => return Err(self.error(format!("unknown real number type {kind}"))),
        };
        if value.is_finite() {
            Ok(value)
        } else {
            Err(self.error("real number is not finite"))
        }
    }

    /// A length-prefixed string. Invalid UTF-8 is replaced, not rejected.
    pub fn string(&mut self) -> Result<String, Error> {
        let n = usize::try_from(self.unsigned()?).map_err(|_| self.error("string too long"))?;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }

    /// A 2-delta: a horizontal or vertical step.
    pub fn delta2(&mut self) -> Result<Point, Error> {
        let v = self.unsigned()?;
        let m = self.magnitude(v >> 2)?;
        Ok(match v & 3 {
            0 => Point::new(m, 0),
            1 => Point::new(0, m),
            2 => Point::new(-m, 0),
            _ => Point::new(0, -m),
        })
    }

    /// A 3-delta: a horizontal, vertical or 45-degree step.
    pub fn delta3(&mut self) -> Result<Point, Error> {
        let v = self.unsigned()?;
        Ok(octant(v & 7, self.magnitude(v >> 3)?))
    }

    /// A g-delta: either an octant step, or any (x, y) step.
    pub fn delta_g(&mut self) -> Result<Point, Error> {
        let v = self.unsigned()?;
        if v & 1 == 0 {
            return Ok(octant((v >> 1) & 7, self.magnitude(v >> 4)?));
        }
        let x = self.magnitude(v >> 2)?;
        let x = if v & 2 == 0 { x } else { -x };
        let y = self.signed()?;
        Ok(Point::new(x, y))
    }

    fn magnitude(&self, v: u64) -> Result<i64, Error> {
        i64::try_from(v).map_err(|_| self.error("displacement too large"))
    }
}

/// A step of size `m` in one of eight directions: east, north, west,
/// south, then the four diagonals counterclockwise from north-east.
fn octant(direction: u64, m: i64) -> Point {
    match direction {
        0 => Point::new(m, 0),
        1 => Point::new(0, m),
        2 => Point::new(-m, 0),
        3 => Point::new(0, -m),
        4 => Point::new(m, m),
        5 => Point::new(-m, m),
        6 => Point::new(-m, -m),
        _ => Point::new(m, -m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(data: &[u8]) -> Bytes<'_> {
        Bytes::new(data, 0, false)
    }

    #[test]
    fn integers() {
        assert_eq!(bytes(&[0x00]).unsigned().unwrap(), 0);
        assert_eq!(bytes(&[0x7f]).unsigned().unwrap(), 127);
        assert_eq!(bytes(&[0x80, 0x01]).unsigned().unwrap(), 128);
        assert_eq!(bytes(&[0xff, 0x7f]).unsigned().unwrap(), 16_383);
        // Examples from the specification.
        assert_eq!(bytes(&[0x02]).signed().unwrap(), 1);
        assert_eq!(bytes(&[0x03]).signed().unwrap(), -1);
        assert_eq!(bytes(&[0x81, 0x01]).signed().unwrap(), -64);
        let max = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01];
        assert_eq!(bytes(&max).unsigned().unwrap(), u64::MAX);
        let too_big = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02];
        assert!(bytes(&too_big).unsigned().is_err());
        assert!(bytes(&[0x80; 20]).unsigned().is_err());
        assert!(bytes(&[0x80]).unsigned().is_err());
    }

    #[test]
    fn reals() {
        assert!((bytes(&[0, 5]).real().unwrap() - 5.0).abs() < 1e-12);
        assert!((bytes(&[3, 4]).real().unwrap() + 0.25).abs() < 1e-12);
        assert!((bytes(&[4, 3, 2]).real().unwrap() - 1.5).abs() < 1e-12);
        let mut double = vec![7];
        double.extend(1000.0_f64.to_le_bytes());
        assert!((bytes(&double).real().unwrap() - 1000.0).abs() < 1e-12);
        assert!(bytes(&[2, 0]).real().is_err(), "1/0 is rejected");
        assert!(bytes(&[8]).real().is_err());
    }

    #[test]
    fn deltas() {
        assert_eq!(bytes(&[(5 << 2) | 1]).delta2().unwrap(), Point::new(0, 5));
        assert_eq!(bytes(&[(5 << 3) | 6]).delta3().unwrap(), Point::new(-5, -5));
        assert_eq!(
            bytes(&[(3 << 4) | (2 << 1)]).delta_g().unwrap(),
            Point::new(-3, 0)
        );
        // Form 2: x = -7, y = +4.
        assert_eq!(
            bytes(&[(7 << 2) | 2 | 1, 4 << 1]).delta_g().unwrap(),
            Point::new(-7, 4)
        );
    }
}
