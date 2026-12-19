//! Writing a [`Library`] as a GDSII stream.

use std::io::Write;

use construkt_core::{Layer, Point};

use crate::error::{Error, Result};
use crate::model::{Element, Library, PathEnd, Transform};
use crate::read::{STRANS_ABS_ANGLE, STRANS_ABS_MAG, STRANS_REFLECT};
use crate::record::{rt, RecordWriter};

/// GDSII stream version written in the HEADER record.
const VERSION: i16 = 600;

/// Fixed timestamp (2000-01-01 00:00:00) so output is reproducible.
const TIMESTAMP: [i16; 12] = [2000, 1, 1, 0, 0, 0, 2000, 1, 1, 0, 0, 0];

/// Writes `library` as a GDSII stream.
///
/// The output is deterministic: writing the same library twice yields the
/// same bytes.
///
/// # Errors
///
/// Returns [`Error::Io`] if the writer fails, or [`Error::Unrepresentable`]
/// if a value does not fit GDSII (for example a coordinate outside the 32-bit
/// range or an element with more than 8191 points).
pub fn write<W: Write>(library: &Library, writer: W) -> Result<W> {
    let mut w = RecordWriter::new(writer);
    w.i16s(rt::HEADER, &[VERSION])?;
    w.i16s(rt::BGNLIB, &TIMESTAMP)?;
    w.ascii(rt::LIBNAME, &library.name)?;
    w.f64s(
        rt::UNITS,
        &[
            library.units.user_units_per_db_unit,
            library.units.meters_per_db_unit,
        ],
    )?;
    for cell in &library.cells {
        w.i16s(rt::BGNSTR, &TIMESTAMP)?;
        w.ascii(rt::STRNAME, &cell.name)?;
        for element in &cell.elements {
            write_element(&mut w, element)?;
        }
        w.empty(rt::ENDSTR)?;
    }
    w.empty(rt::ENDLIB)?;
    Ok(w.into_inner())
}

fn write_element<W: Write>(w: &mut RecordWriter<W>, element: &Element) -> Result<()> {
    match element {
        Element::Boundary(b) => {
            w.empty(rt::BOUNDARY)?;
            write_layer(w, b.layer, rt::DATATYPE)?;
            let mut points = b.points.clone();
            if let Some(&first) = points.first() {
                points.push(first);
            }
            write_xy(w, &points)?;
        }
        Element::Path(p) => {
            w.empty(rt::PATH)?;
            write_layer(w, p.layer, rt::DATATYPE)?;
            let path_type = match p.end {
                PathEnd::Flush => 0,
                PathEnd::Round => 1,
                PathEnd::HalfWidth => 2,
                PathEnd::Custom { .. } => 4,
            };
            if path_type != 0 {
                w.i16s(rt::PATHTYPE, &[path_type])?;
            }
            w.i32s(rt::WIDTH, &[p.width])?;
            if let PathEnd::Custom { begin, end } = p.end {
                w.i32s(rt::BGNEXTN, &[begin])?;
                w.i32s(rt::ENDEXTN, &[end])?;
            }
            write_xy(w, &p.points)?;
        }
        Element::Box(b) => {
            w.empty(rt::BOX)?;
            write_layer(w, b.layer, rt::BOXTYPE)?;
            let (lo, hi) = (b.rect.min(), b.rect.max());
            write_xy(
                w,
                &[lo, Point::new(hi.x, lo.y), hi, Point::new(lo.x, hi.y), lo],
            )?;
        }
        Element::Text(t) => {
            w.empty(rt::TEXT)?;
            write_layer(w, t.layer, rt::TEXTTYPE)?;
            write_transform(w, &t.transform)?;
            write_xy(w, &[t.position])?;
            w.ascii(rt::STRING, &t.text)?;
        }
        Element::Ref(r) => {
            w.empty(rt::SREF)?;
            w.ascii(rt::SNAME, &r.cell)?;
            write_transform(w, &r.transform)?;
            write_xy(w, &[r.origin])?;
        }
        Element::Array(a) => {
            w.empty(rt::AREF)?;
            w.ascii(rt::SNAME, &a.cell)?;
            write_transform(w, &a.transform)?;
            w.i16s(rt::COLROW, &[to_i16(a.columns)?, to_i16(a.rows)?])?;
            write_xy(w, &[a.origin, a.column_end, a.row_end])?;
        }
    }
    w.empty(rt::ENDEL)
}

fn to_i16(value: u16) -> Result<i16> {
    i16::try_from(value)
        .map_err(|_| Error::Unrepresentable(format!("{value} does not fit a GDSII 2-byte integer")))
}

fn write_layer<W: Write>(w: &mut RecordWriter<W>, layer: Layer, type_record: u8) -> Result<()> {
    w.i16s(rt::LAYER, &[to_i16(layer.layer)?])?;
    w.i16s(type_record, &[to_i16(layer.datatype)?])
}

fn write_transform<W: Write>(w: &mut RecordWriter<W>, t: &Transform) -> Result<()> {
    if t.is_identity() {
        return Ok(());
    }
    let mut bits = 0;
    if t.reflect_x {
        bits |= STRANS_REFLECT;
    }
    if t.absolute_magnification {
        bits |= STRANS_ABS_MAG;
    }
    if t.absolute_angle {
        bits |= STRANS_ABS_ANGLE;
    }
    w.bits(rt::STRANS, bits)?;
    if t.has_magnification() {
        w.f64s(rt::MAG, &[t.magnification])?;
    }
    if t.has_angle() {
        w.f64s(rt::ANGLE, &[t.angle_degrees])?;
    }
    Ok(())
}

fn write_xy<W: Write>(w: &mut RecordWriter<W>, points: &[Point]) -> Result<()> {
    let mut values = Vec::with_capacity(points.len() * 2);
    for p in points {
        for c in [p.x, p.y] {
            values.push(i32::try_from(c).map_err(|_| {
                Error::Unrepresentable(format!("coordinate {c} is outside the 32-bit range"))
            })?);
        }
    }
    w.i32s(rt::XY, &values)
}
