//! Parsing a record stream into a [`Library`].

use std::io::Read;

use construkt_core::{Layer, Point, Rect};

use crate::error::{Error, Result};
use crate::model::{
    ArrayRef, Boundary, BoxElement, Cell, Element, Library, Path, PathEnd, Reference, Text,
    Transform, Units,
};
use crate::record::{rt, Record, RecordReader};

pub(crate) const STRANS_REFLECT: u16 = 0x8000;
pub(crate) const STRANS_ABS_MAG: u16 = 0x0004;
pub(crate) const STRANS_ABS_ANGLE: u16 = 0x0002;

/// Reads a complete GDSII library from a byte stream.
///
/// Records that do not affect geometry (properties, fonts, timestamps, node
/// elements and so on) are skipped.
///
/// # Errors
///
/// Returns [`Error::Io`] if the reader fails and [`Error::Malformed`] if the
/// stream is not valid GDSII.
pub fn read<R: Read>(reader: R) -> Result<Library> {
    Parser::new(reader).library()
}

struct Parser<R> {
    records: RecordReader<R>,
    last_offset: u64,
}

impl<R: Read> Parser<R> {
    fn new(reader: R) -> Self {
        Self {
            records: RecordReader::new(reader),
            last_offset: 0,
        }
    }

    fn next(&mut self) -> Result<Record> {
        match self.records.next_record()? {
            Some(r) => {
                self.last_offset = r.offset;
                Ok(r)
            }
            None => Err(Error::malformed(
                self.last_offset,
                "stream ends before ENDLIB",
            )),
        }
    }

    fn expect(&mut self, rtype: u8, name: &str) -> Result<Record> {
        let r = self.next()?;
        if r.rtype == rtype {
            Ok(r)
        } else {
            Err(Error::malformed(
                r.offset,
                format!("expected {name}, found record type 0x{:02X}", r.rtype),
            ))
        }
    }

    fn library(&mut self) -> Result<Library> {
        self.expect(rt::HEADER, "HEADER")?;
        self.expect(rt::BGNLIB, "BGNLIB")?;

        let mut name = None;
        let units = loop {
            let r = self.next()?;
            match r.rtype {
                rt::LIBNAME => name = Some(r.ascii()?),
                rt::UNITS => {
                    let values = r.f64s()?;
                    let [user, meters] = values[..] else {
                        return Err(Error::malformed(r.offset, "UNITS must hold two values"));
                    };
                    break Units {
                        user_units_per_db_unit: user,
                        meters_per_db_unit: meters,
                    };
                }
                // Optional library header records such as REFLIBS, FONTS and GENERATIONS.
                _ => {}
            }
        };
        let name = name.ok_or_else(|| Error::malformed(self.last_offset, "missing LIBNAME"))?;

        let mut library = Library::new(name, units);
        loop {
            let r = self.next()?;
            match r.rtype {
                rt::BGNSTR => library.cells.push(self.cell()?),
                rt::ENDLIB => return Ok(library),
                other => {
                    return Err(Error::malformed(
                        r.offset,
                        format!("expected BGNSTR or ENDLIB, found record type 0x{other:02X}"),
                    ))
                }
            }
        }
    }

    fn cell(&mut self) -> Result<Cell> {
        let name = self.expect(rt::STRNAME, "STRNAME")?.ascii()?;
        let mut cell = Cell::new(name);
        loop {
            let r = self.next()?;
            match r.rtype {
                rt::ENDSTR => return Ok(cell),
                rt::BOUNDARY | rt::PATH | rt::SREF | rt::AREF | rt::TEXT | rt::BOX | rt::NODE => {
                    if let Some(element) = self.element(&r)? {
                        cell.elements.push(element);
                    }
                }
                // STRCLASS and other optional structure-level records.
                _ => {}
            }
        }
    }

    fn element(&mut self, start: &Record) -> Result<Option<Element>> {
        let mut f = Fields::default();
        loop {
            let r = self.next()?;
            match r.rtype {
                rt::ENDEL => break,
                rt::LAYER => f.layer = Some(r.i16()?),
                rt::DATATYPE | rt::TEXTTYPE | rt::BOXTYPE => f.datatype = Some(r.i16()?),
                rt::WIDTH => f.width = Some(r.i32()?),
                rt::PATHTYPE => f.path_type = Some(r.i16()?),
                rt::BGNEXTN => f.begin_ext = Some(r.i32()?),
                rt::ENDEXTN => f.end_ext = Some(r.i32()?),
                rt::XY => f.xy = r.i32s()?,
                rt::SNAME => f.sname = Some(r.ascii()?),
                rt::COLROW => f.colrow = Some(r.i16s()?),
                rt::STRANS => f.strans = Some(r.bits()?),
                rt::MAG => f.mag = Some(r.f64()?),
                rt::ANGLE => f.angle = Some(r.f64()?),
                rt::STRING => f.string = Some(r.ascii()?),
                // ELFLAGS, PLEX, PRESENTATION, NODETYPE, properties, etc.
                _ => {}
            }
        }
        f.build(start)
    }
}

/// Everything an element can carry, collected before we know it is complete.
#[derive(Default)]
struct Fields {
    layer: Option<i16>,
    datatype: Option<i16>,
    width: Option<i32>,
    path_type: Option<i16>,
    begin_ext: Option<i32>,
    end_ext: Option<i32>,
    xy: Vec<i32>,
    sname: Option<String>,
    colrow: Option<Vec<i16>>,
    strans: Option<u16>,
    mag: Option<f64>,
    angle: Option<f64>,
    string: Option<String>,
}

impl Fields {
    fn build(self, start: &Record) -> Result<Option<Element>> {
        let at = start.offset;
        let element = match start.rtype {
            rt::BOUNDARY => {
                let mut points = self.points(at)?;
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                if points.len() < 3 {
                    return Err(Error::malformed(at, "BOUNDARY needs at least 3 vertices"));
                }
                Element::Boundary(Boundary {
                    layer: self.layer(at)?,
                    points,
                })
            }
            rt::PATH => {
                let end = match self.path_type.unwrap_or(0) {
                    1 => PathEnd::Round,
                    2 => PathEnd::HalfWidth,
                    4 => PathEnd::Custom {
                        begin: self.begin_ext.unwrap_or(0),
                        end: self.end_ext.unwrap_or(0),
                    },
                    _ => PathEnd::Flush,
                };
                let points = self.points(at)?;
                if points.len() < 2 {
                    return Err(Error::malformed(at, "PATH needs at least 2 points"));
                }
                Element::Path(Path {
                    layer: self.layer(at)?,
                    width: self.width.unwrap_or(0),
                    end,
                    points,
                })
            }
            rt::BOX => {
                let points = self.points(at)?;
                let rect = bounding_rect(&points)
                    .ok_or_else(|| Error::malformed(at, "BOX has no points"))?;
                Element::Box(BoxElement {
                    layer: self.layer(at)?,
                    rect,
                })
            }
            rt::TEXT => Element::Text(Text {
                layer: self.layer(at)?,
                position: self.single_point(at)?,
                transform: self.transform(),
                text: self
                    .string
                    .ok_or_else(|| Error::malformed(at, "TEXT is missing STRING"))?,
            }),
            rt::SREF => Element::Ref(Reference {
                origin: self.single_point(at)?,
                transform: self.transform(),
                cell: self
                    .sname
                    .ok_or_else(|| Error::malformed(at, "SREF is missing SNAME"))?,
            }),
            rt::AREF => {
                let points = self.points(at)?;
                let [origin, column_end, row_end] = points[..] else {
                    return Err(Error::malformed(at, "AREF needs exactly 3 points"));
                };
                let (columns, rows) = match self.colrow.as_deref() {
                    Some(&[c, r]) => (count(c, at)?, count(r, at)?),
                    _ => return Err(Error::malformed(at, "AREF is missing COLROW")),
                };
                Element::Array(ArrayRef {
                    columns,
                    rows,
                    origin,
                    column_end,
                    row_end,
                    transform: self.transform(),
                    cell: self
                        .sname
                        .ok_or_else(|| Error::malformed(at, "AREF is missing SNAME"))?,
                })
            }
            // NODE elements carry electrical hints that real flows don't use.
            _ => return Ok(None),
        };
        Ok(Some(element))
    }

    fn layer(&self, at: u64) -> Result<Layer> {
        let layer = self
            .layer
            .ok_or_else(|| Error::malformed(at, "element is missing LAYER"))?;
        Ok(Layer {
            layer: non_negative(layer, "LAYER", at)?,
            datatype: non_negative(self.datatype.unwrap_or(0), "datatype", at)?,
        })
    }

    fn points(&self, at: u64) -> Result<Vec<Point>> {
        if self.xy.is_empty() || !self.xy.len().is_multiple_of(2) {
            return Err(Error::malformed(at, "element has missing or odd XY data"));
        }
        Ok(self
            .xy
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| Point::new(i64::from(x), i64::from(y)))
            .collect())
    }

    fn single_point(&self, at: u64) -> Result<Point> {
        match self.points(at)?[..] {
            [p] => Ok(p),
            _ => Err(Error::malformed(at, "element needs exactly 1 point")),
        }
    }

    fn transform(&self) -> Transform {
        let bits = self.strans.unwrap_or(0);
        Transform {
            reflect_x: bits & STRANS_REFLECT != 0,
            absolute_magnification: bits & STRANS_ABS_MAG != 0,
            absolute_angle: bits & STRANS_ABS_ANGLE != 0,
            magnification: self.mag.unwrap_or(1.0),
            angle_degrees: self.angle.unwrap_or(0.0),
        }
    }
}

fn non_negative(value: i16, what: &str, at: u64) -> Result<u16> {
    u16::try_from(value).map_err(|_| Error::malformed(at, format!("negative {what} {value}")))
}

fn count(value: i16, at: u64) -> Result<u16> {
    match u16::try_from(value) {
        Ok(n) if n > 0 => Ok(n),
        _ => Err(Error::malformed(at, format!("invalid AREF count {value}"))),
    }
}

fn bounding_rect(points: &[Point]) -> Option<Rect> {
    let first = *points.first()?;
    let (min, max) = points.iter().fold((first, first), |(lo, hi), p| {
        (
            Point::new(lo.x.min(p.x), lo.y.min(p.y)),
            Point::new(hi.x.max(p.x), hi.y.max(p.y)),
        )
    });
    Some(Rect::new(min, max))
}
