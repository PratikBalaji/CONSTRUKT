//! Records, modal variables and repetitions: turning an OASIS byte stream
//! into cells and elements.

// Geometry reads best with its usual names: x, y, w(idth), h(eight), and
// b for the byte cursor.
#![allow(clippy::many_single_char_names)]

use std::collections::HashMap;
use std::io::Read as _;

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{
    ArrayRef, Boundary, BoxElement, Cell, Element, Library, Path, PathEnd, Reference, Text,
    Transform, Units,
};

use crate::bytes::Bytes;
use crate::{Error, Limits};

/// A cell or text string named directly or by a reference number into a
/// name table that may come later in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Name {
    Number(u64),
    Text(String),
}

/// Where copies of an element go, relative to the first one.
#[derive(Debug, Clone)]
enum Repetition {
    /// `na` copies along `a` times `nb` copies along `b`.
    Grid {
        a: Point,
        b: Point,
        na: u64,
        nb: u64,
    },
    /// Any list of offsets, the first being (0, 0).
    List(Vec<Point>),
}

impl Repetition {
    fn count(&self) -> u64 {
        match self {
            Self::Grid { na, nb, .. } => na.saturating_mul(*nb),
            Self::List(points) => points.len() as u64,
        }
    }

    /// Calls `f` with each offset in turn, without building a list.
    fn each_offset(
        &self,
        mut f: impl FnMut(Point) -> Result<(), Error>,
        overflow: impl Fn() -> Error,
    ) -> Result<(), Error> {
        match self {
            Self::List(points) => points.iter().try_for_each(|&d| f(d)),
            Self::Grid { a, b, na, nb } => {
                for j in 0..*nb {
                    for i in 0..*na {
                        f(lattice(*a, *b, i, j).ok_or_else(&overflow)?)?;
                    }
                }
                Ok(())
            }
        }
    }
}

/// `i * a + j * b`, or `None` on overflow.
fn lattice(a: Point, b: Point, i: u64, j: u64) -> Option<Point> {
    let i = i64::try_from(i).ok()?;
    let j = i64::try_from(j).ok()?;
    Some(Point::new(
        a.x.checked_mul(i)?.checked_add(b.x.checked_mul(j)?)?,
        a.y.checked_mul(i)?.checked_add(b.y.checked_mul(j)?)?,
    ))
}

/// The "modal variables": values a record may leave out because they are
/// the same as in the previous record. Reset at the start of every cell.
#[derive(Debug, Default)]
struct Modal {
    relative: bool,
    repetition: Option<Repetition>,
    placement_cell: Option<Name>,
    placement_x: i64,
    placement_y: i64,
    layer: Option<u64>,
    datatype: Option<u64>,
    text_layer: Option<u64>,
    text_type: Option<u64>,
    text_x: i64,
    text_y: i64,
    text_string: Option<Name>,
    geometry_x: i64,
    geometry_y: i64,
    width: Option<i64>,
    height: Option<i64>,
    polygon_points: Option<Vec<Point>>,
    path_half_width: Option<i64>,
    path_start: Option<i64>,
    path_end: Option<i64>,
    path_points: Option<Vec<Point>>,
    ctrapezoid_type: Option<u64>,
    circle_radius: Option<i64>,
}

/// Fills in a name once all name tables have been read.
enum Fixup {
    Cell {
        cell: usize,
        element: usize,
        id: u64,
    },
    Text {
        cell: usize,
        element: usize,
        id: u64,
    },
}

pub(crate) struct Parser {
    limits: Limits,
    units: Option<f64>,
    cell_names: HashMap<u64, String>,
    text_strings: HashMap<u64, String>,
    next_cell_name: u64,
    next_text_string: u64,
    cells: Vec<Cell>,
    names: Vec<Name>,
    fixups: Vec<Fixup>,
    current: Option<usize>,
    modal: Modal,
    elements: u64,
    inflated: u64,
    ended: bool,
}

/// What to do after a record.
enum Flow {
    Continue,
    End,
}

impl Parser {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            units: None,
            cell_names: HashMap::new(),
            text_strings: HashMap::new(),
            next_cell_name: 0,
            next_text_string: 0,
            cells: Vec::new(),
            names: Vec::new(),
            fixups: Vec::new(),
            current: None,
            modal: Modal::default(),
            elements: 0,
            inflated: 0,
            ended: false,
        }
    }

    /// Reads records until END (or the end of a compressed block).
    pub fn run(&mut self, b: &mut Bytes<'_>, in_block: bool) -> Result<(), Error> {
        while !b.is_empty() {
            if let Flow::End = self.record(b, in_block)? {
                self.ended = true;
                return Ok(());
            }
        }
        if !in_block {
            return Err(b.error("file ends without an END record"));
        }
        Ok(())
    }

    /// Resolves names and returns the library.
    pub fn finish(self, name: String) -> Result<Library, Error> {
        let Some(per_micron) = self.units else {
            return Err(Error::Malformed {
                offset: 0,
                message: "no START record".to_owned(),
            });
        };
        let mut cells = self.cells;
        for (cell, name) in cells.iter_mut().zip(self.names) {
            cell.name = match name {
                Name::Text(t) => t,
                Name::Number(id) => lookup(&self.cell_names, id, "CELLNAME")?,
            };
        }
        for fixup in self.fixups {
            match fixup {
                Fixup::Cell { cell, element, id } => {
                    let name = lookup(&self.cell_names, id, "CELLNAME")?;
                    match &mut cells[cell].elements[element] {
                        Element::Ref(r) => r.cell = name,
                        Element::Array(a) => a.cell = name,
                        _ => {}
                    }
                }
                Fixup::Text { cell, element, id } => {
                    if let Element::Text(t) = &mut cells[cell].elements[element] {
                        t.text = lookup(&self.text_strings, id, "TEXTSTRING")?;
                    }
                }
            }
        }
        let units = Units {
            user_units_per_db_unit: 1.0 / per_micron,
            // Written this way so 1000 units per micron gives exactly 1e-9.
            meters_per_db_unit: 1.0 / (per_micron * 1e6),
        };
        let mut library = Library::new(name, units);
        library.cells = cells;
        Ok(library)
    }

    #[allow(clippy::too_many_lines)]
    fn record(&mut self, b: &mut Bytes<'_>, in_block: bool) -> Result<Flow, Error> {
        let id = b.unsigned()?;
        match id {
            // PAD, and PROPERTY "repeat the last one": nothing to keep.
            0 | 29 => {}
            1 => self.start(b)?,
            2 => return Ok(Flow::End),
            3 | 4 => {
                let name = b.string()?;
                let n = self.refnum(b, id == 4, |p| &mut p.next_cell_name)?;
                self.cell_names.insert(n, name);
            }
            5 | 6 => {
                let text = b.string()?;
                let n = self.refnum(b, id == 6, |p| &mut p.next_text_string)?;
                self.text_strings.insert(n, text);
            }
            // PROPNAME, PROPSTRING: properties are not kept.
            7 | 9 => {
                b.string()?;
            }
            8 | 10 => {
                b.string()?;
                b.unsigned()?;
            }
            11 | 12 => {
                b.string()?;
                interval(b)?;
                interval(b)?;
            }
            13 | 14 => {
                let name = if id == 13 {
                    Name::Number(b.unsigned()?)
                } else {
                    Name::Text(b.string()?)
                };
                self.cells.push(Cell::new(String::new()));
                self.names.push(name);
                self.current = Some(self.cells.len() - 1);
                self.modal = Modal::default();
            }
            15 => self.modal.relative = false,
            16 => self.modal.relative = true,
            17 | 18 => self.placement(b, id == 18)?,
            19 => self.text(b)?,
            20 => self.rectangle(b)?,
            21 => self.polygon(b)?,
            22 => self.path(b)?,
            23..=25 => self.trapezoid(b, id)?,
            26 => self.ctrapezoid(b)?,
            27 => self.circle(b)?,
            28 => property(b)?,
            // XNAME (implicit number) and XELEMENT: extension data, skipped.
            30 | 32 => {
                b.unsigned()?;
                b.string()?;
            }
            31 => {
                b.unsigned()?;
                b.string()?;
                b.unsigned()?;
            }
            33 => self.xgeometry(b)?,
            34 => {
                if in_block {
                    return Err(b.error("compressed block inside a compressed block"));
                }
                self.cblock(b)?;
                if self.ended {
                    return Ok(Flow::End);
                }
            }
            _ => return Err(b.error(format!("unknown record type {id}"))),
        }
        Ok(Flow::Continue)
    }

    fn start(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        if self.units.is_some() {
            return Err(b.error("second START record"));
        }
        let version = b.string()?;
        if version != "1.0" {
            return Err(b.error(format!("unsupported OASIS version {version:?}")));
        }
        let unit = b.real()?;
        if unit <= 0.0 {
            return Err(b.error("database unit must be positive"));
        }
        self.units = Some(unit);
        if b.unsigned()? == 0 {
            // Table offsets: where the name tables are, which we do not need.
            for _ in 0..12 {
                b.unsigned()?;
            }
        }
        Ok(())
    }

    /// An explicit reference number, or the next implicit one.
    fn refnum(
        &mut self,
        b: &mut Bytes<'_>,
        explicit: bool,
        counter: impl Fn(&mut Self) -> &mut u64,
    ) -> Result<u64, Error> {
        if explicit {
            return b.unsigned();
        }
        let next = counter(self);
        let n = *next;
        *next += 1;
        Ok(n)
    }

    fn cblock(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let at = b.offset();
        let kind = b.unsigned()?;
        if kind != 0 {
            return Err(b.error(format!("unknown compression type {kind}")));
        }
        let size = b.unsigned()?;
        let compressed = usize::try_from(b.unsigned()?).map_err(|_| b.error("block too large"))?;
        let data = b.take(compressed)?;
        self.inflated = self.inflated.saturating_add(size);
        if self.inflated > self.limits.max_inflated_bytes {
            return Err(Error::LimitExceeded(format!(
                "compressed blocks expand to more than {} bytes",
                self.limits.max_inflated_bytes
            )));
        }
        let mut out = Vec::with_capacity(usize::try_from(size.min(1 << 26)).unwrap_or(0));
        flate2::read::DeflateDecoder::new(data)
            .take(size.saturating_add(1))
            .read_to_end(&mut out)
            .map_err(|e| Error::Malformed {
                offset: at,
                message: format!("bad compressed block: {e}"),
            })?;
        if out.len() as u64 != size {
            return Err(Error::Malformed {
                offset: at,
                message: "compressed block has the wrong size".to_owned(),
            });
        }
        self.run(&mut Bytes::new(&out, at, true), true)
    }

    fn cell(&self, b: &Bytes<'_>) -> Result<usize, Error> {
        self.current
            .ok_or_else(|| b.error("geometry or placement outside a CELL"))
    }

    /// Reads x and y if their bits are set, applying relative mode.
    fn xy(
        &self,
        b: &mut Bytes<'_>,
        has_x: bool,
        has_y: bool,
        (x, y): (i64, i64),
    ) -> Result<(i64, i64), Error> {
        let mut read = |present: bool, old: i64| -> Result<i64, Error> {
            if !present {
                return Ok(old);
            }
            let v = b.signed()?;
            if self.modal.relative {
                old.checked_add(v)
                    .ok_or_else(|| b.error("coordinate overflow"))
            } else {
                Ok(v)
            }
        };
        let x = read(has_x, x)?;
        let y = read(has_y, y)?;
        Ok((x, y))
    }

    /// Reads a repetition if `present`, updating the modal one.
    fn repetition(
        &mut self,
        b: &mut Bytes<'_>,
        present: bool,
    ) -> Result<Option<Repetition>, Error> {
        if !present {
            return Ok(None);
        }
        let kind = b.unsigned()?;
        if kind == 0 {
            return self
                .modal
                .repetition
                .clone()
                .map(Some)
                .ok_or_else(|| b.error("repetition reused before one was given"));
        }
        let rep = read_repetition(b, kind, self.limits.max_elements)?;
        self.modal.repetition = Some(rep.clone());
        Ok(Some(rep))
    }

    fn layer(&mut self, b: &mut Bytes<'_>, info: u8) -> Result<Layer, Error> {
        if info & 0x01 != 0 {
            self.modal.layer = Some(b.unsigned()?);
        }
        if info & 0x02 != 0 {
            self.modal.datatype = Some(b.unsigned()?);
        }
        layer_pair(b, self.modal.layer, self.modal.datatype)
    }

    fn placement(&mut self, b: &mut Bytes<'_>, general: bool) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        if info & 0x80 != 0 {
            self.modal.placement_cell = Some(if info & 0x40 != 0 {
                Name::Number(b.unsigned()?)
            } else {
                Name::Text(b.string()?)
            });
        }
        let target = self
            .modal
            .placement_cell
            .clone()
            .ok_or_else(|| b.error("PLACEMENT without a cell"))?;
        let mut transform = Transform {
            reflect_x: info & 0x01 != 0,
            ..Transform::IDENTITY
        };
        if general {
            if info & 0x04 != 0 {
                transform.magnification = b.real()?;
                if transform.magnification <= 0.0 {
                    return Err(b.error("magnification must be positive"));
                }
            }
            if info & 0x02 != 0 {
                transform.angle_degrees = b.real()?;
            }
        } else {
            transform.angle_degrees = f64::from((info >> 1) & 3) * 90.0;
        }
        let (x, y) = self.xy(
            b,
            info & 0x20 != 0,
            info & 0x10 != 0,
            (self.modal.placement_x, self.modal.placement_y),
        )?;
        (self.modal.placement_x, self.modal.placement_y) = (x, y);
        let origin = Point::new(x, y);
        let rep = self.repetition(b, info & 0x08 != 0)?;

        let (name, id) = match target {
            Name::Text(t) => (t, None),
            Name::Number(n) => (String::new(), Some(n)),
        };
        let mut placed = Vec::new();
        match rep {
            // A grid becomes one array element, like a GDSII AREF.
            Some(Repetition::Grid { a, b: bv, na, nb })
                if u16::try_from(na).is_ok() && u16::try_from(nb).is_ok() =>
            {
                self.budget(1)?;
                let ends = lattice(a, bv, na, 0)
                    .zip(lattice(a, bv, 0, nb))
                    .and_then(|(c, r)| Some((add(origin, c)?, add(origin, r)?)));
                let (column_end, row_end) =
                    ends.ok_or_else(|| b.error("placement array overflows"))?;
                placed.push(Element::Array(ArrayRef {
                    cell: name,
                    columns: u16::try_from(na).unwrap_or(u16::MAX),
                    rows: u16::try_from(nb).unwrap_or(u16::MAX),
                    origin,
                    column_end,
                    row_end,
                    transform,
                }));
            }
            other => {
                let single = Repetition::List(vec![Point::new(0, 0)]);
                let rep = other.as_ref().unwrap_or(&single);
                self.budget(rep.count())?;
                rep.each_offset(
                    |d| {
                        placed.push(Element::Ref(Reference {
                            cell: name.clone(),
                            origin: add(origin, d).ok_or_else(|| b.error("coordinate overflow"))?,
                            transform,
                        }));
                        Ok(())
                    },
                    || b.error("repetition offset overflows"),
                )?;
            }
        }
        for element in placed {
            let index = self.cells[cell].elements.len();
            if let Some(id) = id {
                self.fixups.push(Fixup::Cell {
                    cell,
                    element: index,
                    id,
                });
            }
            self.cells[cell].elements.push(element);
        }
        Ok(())
    }

    fn text(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        if info & 0x40 != 0 {
            self.modal.text_string = Some(if info & 0x20 != 0 {
                Name::Number(b.unsigned()?)
            } else {
                Name::Text(b.string()?)
            });
        }
        if info & 0x01 != 0 {
            self.modal.text_layer = Some(b.unsigned()?);
        }
        if info & 0x02 != 0 {
            self.modal.text_type = Some(b.unsigned()?);
        }
        let (x, y) = self.xy(
            b,
            info & 0x10 != 0,
            info & 0x08 != 0,
            (self.modal.text_x, self.modal.text_y),
        )?;
        (self.modal.text_x, self.modal.text_y) = (x, y);
        let rep = self.repetition(b, info & 0x04 != 0)?;
        let string = self
            .modal
            .text_string
            .clone()
            .ok_or_else(|| b.error("TEXT without a string"))?;
        let layer = layer_pair(b, self.modal.text_layer, self.modal.text_type)?;
        let (text, id) = match string {
            Name::Text(t) => (t, None),
            Name::Number(n) => (String::new(), Some(n)),
        };
        let label = Element::Text(Text {
            layer,
            position: Point::new(x, y),
            text,
            transform: Transform::IDENTITY,
        });
        let first = self.cells[cell].elements.len();
        self.place(b, cell, &label, rep.as_ref())?;
        if let Some(id) = id {
            for element in first..self.cells[cell].elements.len() {
                self.fixups.push(Fixup::Text { cell, element, id });
            }
        }
        Ok(())
    }

    fn rectangle(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        let layer = self.layer(b, info)?;
        if info & 0x40 != 0 {
            self.modal.width = Some(b.length()?);
        }
        if info & 0x80 != 0 {
            self.modal.height = self.modal.width;
        } else if info & 0x20 != 0 {
            self.modal.height = Some(b.length()?);
        }
        let (w, h) = self.size(b)?;
        let (x, y) = self.geometry_xy(b, info)?;
        let rep = self.repetition(b, info & 0x04 != 0)?;
        let lo = Point::new(x, y);
        let hi = add(lo, Point::new(w, h)).ok_or_else(|| b.error("coordinate overflow"))?;
        let shape = Element::Box(BoxElement {
            layer,
            rect: Rect::new(lo, hi),
        });
        self.place(b, cell, &shape, rep.as_ref())
    }

    fn polygon(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        let layer = self.layer(b, info)?;
        if info & 0x20 != 0 {
            self.modal.polygon_points = Some(point_list(b, true, self.limits.max_points)?);
        }
        let (x, y) = self.geometry_xy(b, info)?;
        let rep = self.repetition(b, info & 0x04 != 0)?;
        let points = self
            .modal
            .polygon_points
            .as_ref()
            .ok_or_else(|| b.error("POLYGON without points"))?;
        let points =
            shift(points, Point::new(x, y)).ok_or_else(|| b.error("coordinate overflow"))?;
        self.place(
            b,
            cell,
            &Element::Boundary(Boundary { layer, points }),
            rep.as_ref(),
        )
    }

    fn path(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        let layer = self.layer(b, info)?;
        if info & 0x40 != 0 {
            self.modal.path_half_width = Some(b.length()?);
        }
        if info & 0x80 != 0 {
            let scheme = b.unsigned()?;
            let half = self.modal.path_half_width;
            let mut extension = |code: u64, slot: &mut Option<i64>| -> Result<(), Error> {
                match code {
                    1 => *slot = Some(0),
                    2 => *slot = Some(half.ok_or_else(|| b.error("PATH without a width"))?),
                    3 => *slot = Some(b.signed()?),
                    _ => {} // 0: keep the previous value
                }
                Ok(())
            };
            extension((scheme >> 2) & 3, &mut self.modal.path_start)?;
            extension(scheme & 3, &mut self.modal.path_end)?;
        }
        if info & 0x20 != 0 {
            self.modal.path_points = Some(point_list(b, false, self.limits.max_points)?);
        }
        let (x, y) = self.geometry_xy(b, info)?;
        let rep = self.repetition(b, info & 0x04 != 0)?;
        let missing = |what: &str| b.error(format!("PATH without {what}"));
        let half = self
            .modal
            .path_half_width
            .ok_or_else(|| missing("a width"))?;
        let start = self
            .modal
            .path_start
            .ok_or_else(|| missing("a start extension"))?;
        let end = self
            .modal
            .path_end
            .ok_or_else(|| missing("an end extension"))?;
        let points = self
            .modal
            .path_points
            .as_ref()
            .ok_or_else(|| missing("points"))?;
        let points =
            shift(points, Point::new(x, y)).ok_or_else(|| b.error("coordinate overflow"))?;
        let fits = |v: i64| i32::try_from(v).map_err(|_| b.error("path width too large"));
        let width = fits(
            half.checked_mul(2)
                .ok_or_else(|| b.error("path width too large"))?,
        )?;
        let end_style = if start == 0 && end == 0 {
            PathEnd::Flush
        } else if start == half && end == half {
            PathEnd::HalfWidth
        } else {
            PathEnd::Custom {
                begin: fits(start)?,
                end: fits(end)?,
            }
        };
        let wire = Element::Path(Path {
            layer,
            width,
            end: end_style,
            points,
        });
        self.place(b, cell, &wire, rep.as_ref())
    }

    fn trapezoid(&mut self, b: &mut Bytes<'_>, id: u64) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        let layer = self.layer(b, info)?;
        if info & 0x40 != 0 {
            self.modal.width = Some(b.length()?);
        }
        if info & 0x20 != 0 {
            self.modal.height = Some(b.length()?);
        }
        let da = if id == 23 || id == 24 { b.signed()? } else { 0 };
        let db = if id == 23 || id == 25 { b.signed()? } else { 0 };
        let (w, h) = self.size(b)?;
        let (x, y) = self.geometry_xy(b, info)?;
        let rep = self.repetition(b, info & 0x04 != 0)?;
        // Corners relative to the bounding box's lower left, as in the
        // specification: delta A shapes one end, delta B the other.
        let corners = if info & 0x80 != 0 {
            [
                (0, da.max(0)),
                (0, h + db.min(0)),
                (w, h - db.max(0)),
                (w, -da.min(0)),
            ]
        } else {
            [
                (da.max(0), h),
                (w + db.min(0), h),
                (w - db.max(0), 0),
                (-da.min(0), 0),
            ]
        };
        self.emit_polygon(b, cell, layer, Point::new(x, y), &corners, rep.as_ref())
    }

    fn ctrapezoid(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        let layer = self.layer(b, info)?;
        if info & 0x80 != 0 {
            self.modal.ctrapezoid_type = Some(b.unsigned()?);
        }
        if info & 0x40 != 0 {
            self.modal.width = Some(b.length()?);
        }
        if info & 0x20 != 0 {
            self.modal.height = Some(b.length()?);
        }
        let (x, y) = self.geometry_xy(b, info)?;
        let rep = self.repetition(b, info & 0x04 != 0)?;
        let kind = self
            .modal
            .ctrapezoid_type
            .ok_or_else(|| b.error("CTRAPEZOID without a type"))?;
        let table = usize::try_from(kind)
            .ok()
            .and_then(|k| CTRAPEZOIDS.get(k))
            .ok_or_else(|| b.error(format!("unknown CTRAPEZOID type {kind}")))?;
        // Types that are fully set by one size do not need the other.
        let uses_w = table.iter().any(|c| c[0] != 0 || c[2] != 0);
        let uses_h = table.iter().any(|c| c[1] != 0 || c[3] != 0);
        let w = if uses_w {
            self.modal
                .width
                .ok_or_else(|| b.error("CTRAPEZOID without a width"))?
        } else {
            0
        };
        let h = if uses_h {
            self.modal
                .height
                .ok_or_else(|| b.error("CTRAPEZOID without a height"))?
        } else {
            0
        };
        let mut corners = [(0, 0); 4];
        for (corner, c) in corners.iter_mut().zip(table) {
            let x = c[0]
                .checked_mul(w)
                .and_then(|v| v.checked_add(c[1].checked_mul(h)?));
            let y = c[2]
                .checked_mul(w)
                .and_then(|v| v.checked_add(c[3].checked_mul(h)?));
            *corner = x.zip(y).ok_or_else(|| b.error("coordinate overflow"))?;
        }
        // The size of the shape becomes the modal width and height.
        self.modal.width = corners.iter().map(|c| c.0).max();
        self.modal.height = corners.iter().map(|c| c.1).max();
        let n = if corners[3] == corners[0] { 3 } else { 4 };
        self.emit_polygon(
            b,
            cell,
            layer,
            Point::new(x, y),
            &corners[..n],
            rep.as_ref(),
        )
    }

    fn circle(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let cell = self.cell(b)?;
        let info = b.byte()?;
        let layer = self.layer(b, info)?;
        if info & 0x20 != 0 {
            self.modal.circle_radius = Some(b.length()?);
        }
        let (x, y) = self.geometry_xy(b, info)?;
        let rep = self.repetition(b, info & 0x04 != 0)?;
        let r = self
            .modal
            .circle_radius
            .ok_or_else(|| b.error("CIRCLE without a radius"))?;
        let points = circle_points(Point::new(x, y), r, self.limits.max_points)
            .map_err(|why| b.error(why))?;
        self.place(
            b,
            cell,
            &Element::Boundary(Boundary { layer, points }),
            rep.as_ref(),
        )
    }

    fn xgeometry(&mut self, b: &mut Bytes<'_>) -> Result<(), Error> {
        let info = b.byte()?;
        b.unsigned()?;
        if info & 0x01 != 0 {
            self.modal.layer = Some(b.unsigned()?);
        }
        if info & 0x02 != 0 {
            self.modal.datatype = Some(b.unsigned()?);
        }
        b.string()?;
        let (x, y) = self.geometry_xy(b, info)?;
        (self.modal.geometry_x, self.modal.geometry_y) = (x, y);
        self.repetition(b, info & 0x04 != 0)?;
        Ok(())
    }

    fn size(&self, b: &Bytes<'_>) -> Result<(i64, i64), Error> {
        let w = self
            .modal
            .width
            .ok_or_else(|| b.error("shape without a width"))?;
        let h = self
            .modal
            .height
            .ok_or_else(|| b.error("shape without a height"))?;
        Ok((w, h))
    }

    /// Reads a shape's x and y (bits 0x10 and 0x08) and updates them.
    fn geometry_xy(&mut self, b: &mut Bytes<'_>, info: u8) -> Result<(i64, i64), Error> {
        let (x, y) = self.xy(
            b,
            info & 0x10 != 0,
            info & 0x08 != 0,
            (self.modal.geometry_x, self.modal.geometry_y),
        )?;
        (self.modal.geometry_x, self.modal.geometry_y) = (x, y);
        Ok((x, y))
    }

    fn emit_polygon(
        &mut self,
        b: &Bytes<'_>,
        cell: usize,
        layer: Layer,
        at: Point,
        corners: &[(i64, i64)],
        rep: Option<&Repetition>,
    ) -> Result<(), Error> {
        let points = corners
            .iter()
            .map(|&(x, y)| add(at, Point::new(x, y)))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| b.error("coordinate overflow"))?;
        self.place(b, cell, &Element::Boundary(Boundary { layer, points }), rep)
    }

    /// Adds `element`, and a moved copy for every repetition offset.
    fn place(
        &mut self,
        b: &Bytes<'_>,
        cell: usize,
        element: &Element,
        rep: Option<&Repetition>,
    ) -> Result<(), Error> {
        let Some(rep) = rep else {
            self.budget(1)?;
            self.cells[cell].elements.push(element.clone());
            return Ok(());
        };
        self.budget(rep.count())?;
        let elements = &mut self.cells[cell].elements;
        rep.each_offset(
            |d| {
                let moved = translate(element, d).ok_or_else(|| b.error("coordinate overflow"))?;
                elements.push(moved);
                Ok(())
            },
            || b.error("repetition offset overflows"),
        )
    }

    fn budget(&mut self, n: u64) -> Result<(), Error> {
        self.elements = self.elements.saturating_add(n);
        if self.elements > self.limits.max_elements {
            return Err(Error::LimitExceeded(format!(
                "more than {} elements after expanding repetitions",
                self.limits.max_elements
            )));
        }
        Ok(())
    }
}

/// The 26 compact trapezoid shapes of the specification: for each of up
/// to four corners, `[x per w, x per h, y per w, y per h]`.
const CTRAPEZOIDS: [[[i64; 4]; 4]; 26] = [
    [[0, 0, 0, 0], [0, 0, 0, 1], [1, -1, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 0, 1], [1, 0, 0, 1], [1, -1, 0, 0]],
    [[0, 0, 0, 0], [0, 1, 0, 1], [1, 0, 0, 1], [1, 0, 0, 0]],
    [[0, 1, 0, 0], [0, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 1, 0, 1], [1, -1, 0, 1], [1, 0, 0, 0]],
    [[0, 1, 0, 0], [0, 0, 0, 1], [1, 0, 0, 1], [1, -1, 0, 0]],
    [[0, 0, 0, 0], [0, 1, 0, 1], [1, 0, 0, 1], [1, -1, 0, 0]],
    [[0, 1, 0, 0], [0, 0, 0, 1], [1, -1, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 0, 1], [1, 0, -1, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, -1, 1], [1, 0, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 0, 1], [1, 0, 0, 1], [1, 0, 1, 0]],
    [[0, 0, 1, 0], [0, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 0, 1], [1, 0, -1, 1], [1, 0, 1, 0]],
    [[0, 0, 1, 0], [0, 0, -1, 1], [1, 0, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, -1, 1], [1, 0, 0, 1], [1, 0, 1, 0]],
    [[0, 0, 1, 0], [0, 0, 0, 1], [1, 0, -1, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 1, 0], [1, 0, 0, 0], [0, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 1, 0], [1, 0, 1, 0], [0, 0, 0, 0]],
    [[0, 0, 0, 0], [1, 0, 1, 0], [1, 0, 0, 0], [0, 0, 0, 0]],
    [[0, 0, 1, 0], [1, 0, 1, 0], [1, 0, 0, 0], [0, 0, 1, 0]],
    [[0, 0, 0, 0], [0, 1, 0, 1], [0, 2, 0, 0], [0, 0, 0, 0]],
    [[0, 0, 0, 1], [0, 2, 0, 1], [0, 1, 0, 0], [0, 0, 0, 1]],
    [[0, 0, 0, 0], [0, 0, 2, 0], [1, 0, 1, 0], [0, 0, 0, 0]],
    [[1, 0, 0, 0], [0, 0, 1, 0], [1, 0, 2, 0], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 0, 1], [1, 0, 0, 1], [1, 0, 0, 0]],
    [[0, 0, 0, 0], [0, 0, 1, 0], [1, 0, 1, 0], [1, 0, 0, 0]],
];

fn lookup(table: &HashMap<u64, String>, id: u64, kind: &str) -> Result<String, Error> {
    table.get(&id).cloned().ok_or_else(|| Error::Malformed {
        offset: 0,
        message: format!("{kind} {id} is used but never defined"),
    })
}

fn layer_pair(b: &Bytes<'_>, layer: Option<u64>, datatype: Option<u64>) -> Result<Layer, Error> {
    let layer = layer.ok_or_else(|| b.error("shape without a layer"))?;
    let datatype = datatype.ok_or_else(|| b.error("shape without a datatype"))?;
    let narrow = |v: u64| {
        u16::try_from(v).map_err(|_| b.error(format!("layer or datatype {v} is above 65535")))
    };
    Ok(Layer {
        layer: narrow(layer)?,
        datatype: narrow(datatype)?,
    })
}

fn interval(b: &mut Bytes<'_>) -> Result<(), Error> {
    match b.unsigned()? {
        0 => {}
        1..=3 => {
            b.unsigned()?;
        }
        4 => {
            b.unsigned()?;
            b.unsigned()?;
        }
        kind => return Err(b.error(format!("unknown interval type {kind}"))),
    }
    Ok(())
}

/// Reads (and discards) a PROPERTY record.
fn property(b: &mut Bytes<'_>) -> Result<(), Error> {
    let info = b.byte()?;
    if info & 0x04 != 0 {
        if info & 0x02 != 0 {
            b.unsigned()?;
        } else {
            b.string()?;
        }
    }
    if info & 0x08 != 0 {
        return Ok(()); // reuses the previous values
    }
    let mut count = u64::from(info >> 4);
    if count == 15 {
        count = b.unsigned()?;
    }
    for _ in 0..count {
        let kind = b.unsigned()?;
        match kind {
            0..=7 => {
                // A real number: put the type back by reading its body.
                real_body(b, kind)?;
            }
            8 | 9 | 13..=15 => {
                b.unsigned()?;
            }
            10..=12 => {
                b.string()?;
            }
            _ => return Err(b.error(format!("unknown property value type {kind}"))),
        }
    }
    Ok(())
}

/// Skips the body of a real number whose type is already read.
fn real_body(b: &mut Bytes<'_>, kind: u64) -> Result<(), Error> {
    match kind {
        0..=3 => {
            b.unsigned()?;
        }
        4 | 5 => {
            b.unsigned()?;
            b.unsigned()?;
        }
        6 => {
            b.take(4)?;
        }
        _ => {
            b.take(8)?;
        }
    }
    Ok(())
}

fn read_repetition(b: &mut Bytes<'_>, kind: u64, max: u64) -> Result<Repetition, Error> {
    let count = |b: &mut Bytes<'_>| -> Result<u64, Error> {
        b.unsigned()?
            .checked_add(2)
            .ok_or_else(|| b.error("repetition too large"))
    };
    // Lists are stored in full, so their length is checked before reading.
    let list_len = |b: &mut Bytes<'_>| -> Result<u64, Error> {
        let n = b.unsigned()?.saturating_add(2);
        if n > max {
            return Err(Error::LimitExceeded(format!(
                "a repetition of {n} copies is more than the {max} element limit"
            )));
        }
        Ok(n)
    };
    // A zero spacing is legal and means copies on top of each other, which
    // is how some writers store duplicated shapes: keep them all.
    let grid = |a: Point, b: Point, na: u64, nb: u64| Repetition::Grid { a, b, na, nb };
    let zero = Point::new(0, 0);
    Ok(match kind {
        1 => {
            let (nx, ny) = (count(b)?, count(b)?);
            let (dx, dy) = (b.length()?, b.length()?);
            grid(Point::new(dx, 0), Point::new(0, dy), nx, ny)
        }
        2 => {
            let nx = count(b)?;
            grid(Point::new(b.length()?, 0), zero, nx, 1)
        }
        3 => {
            let ny = count(b)?;
            grid(zero, Point::new(0, b.length()?), 1, ny)
        }
        4..=7 => {
            let n = list_len(b)?;
            let step = if kind == 5 || kind == 7 {
                b.length()?
            } else {
                1
            };
            let vertical = kind >= 6;
            let mut at = 0_i64;
            let mut points = vec![zero];
            for _ in 1..n {
                let d = b.length()?.checked_mul(step);
                at = d
                    .and_then(|d| at.checked_add(d))
                    .ok_or_else(|| b.error("repetition overflows"))?;
                points.push(if vertical {
                    Point::new(0, at)
                } else {
                    Point::new(at, 0)
                });
            }
            Repetition::List(points)
        }
        8 => {
            let (n, m) = (count(b)?, count(b)?);
            let (a, c) = (b.delta_g()?, b.delta_g()?);
            grid(a, c, n, m)
        }
        9 => {
            let n = count(b)?;
            grid(b.delta_g()?, zero, n, 1)
        }
        10 | 11 => {
            let n = list_len(b)?;
            let step = if kind == 11 { b.length()? } else { 1 };
            let mut at = zero;
            let mut points = vec![zero];
            for _ in 1..n {
                let d = b.delta_g()?;
                let d =
                    d.x.checked_mul(step)
                        .zip(d.y.checked_mul(step))
                        .map(|(x, y)| Point::new(x, y));
                at = d
                    .and_then(|d| add(at, d))
                    .ok_or_else(|| b.error("repetition overflows"))?;
                points.push(at);
            }
            Repetition::List(points)
        }
        _ => return Err(b.error(format!("unknown repetition type {kind}"))),
    })
}

/// Reads a point list. The first point is (0, 0). Manhattan lists of a
/// polygon get the extra corner that the specification leaves implied.
fn point_list(b: &mut Bytes<'_>, polygon: bool, max: u64) -> Result<Vec<Point>, Error> {
    let kind = b.unsigned()?;
    let n = b.unsigned()?;
    if n > max {
        return Err(Error::LimitExceeded(format!(
            "a point list of {n} points is more than the {max} point limit"
        )));
    }
    let n = usize::try_from(n).map_err(|_| b.error("point list too long"))?;
    let mut points = Vec::with_capacity(n + 2);
    let mut at = Point::new(0, 0);
    points.push(at);
    let step = |at: Point, d: Point, b: &Bytes<'_>| {
        add(at, d).ok_or_else(|| b.error("coordinate overflow"))
    };
    match kind {
        0 | 1 => {
            let mut horizontal = kind == 0;
            for _ in 0..n {
                let d = b.signed()?;
                let d = if horizontal {
                    Point::new(d, 0)
                } else {
                    Point::new(0, d)
                };
                at = step(at, d, b)?;
                points.push(at);
                horizontal = !horizontal;
            }
            if polygon {
                points.push(if horizontal {
                    Point::new(0, at.y)
                } else {
                    Point::new(at.x, 0)
                });
            }
        }
        2..=4 => {
            for _ in 0..n {
                let d = match kind {
                    2 => b.delta2()?,
                    3 => b.delta3()?,
                    _ => b.delta_g()?,
                };
                at = step(at, d, b)?;
                points.push(at);
            }
        }
        5 => {
            let mut d = Point::new(0, 0);
            for _ in 0..n {
                d = step(d, b.delta_g()?, b)?;
                at = step(at, d, b)?;
                points.push(at);
            }
        }
        _ => return Err(b.error(format!("unknown point list type {kind}"))),
    }
    Ok(points)
}

fn add(a: Point, b: Point) -> Option<Point> {
    Some(Point::new(a.x.checked_add(b.x)?, a.y.checked_add(b.y)?))
}

fn shift(points: &[Point], by: Point) -> Option<Vec<Point>> {
    points.iter().map(|&p| add(p, by)).collect()
}

fn translate(element: &Element, d: Point) -> Option<Element> {
    let mut e = element.clone();
    match &mut e {
        Element::Boundary(x) => x.points = shift(&x.points, d)?,
        Element::Path(x) => x.points = shift(&x.points, d)?,
        Element::Box(x) => x.rect = Rect::new(add(x.rect.min(), d)?, add(x.rect.max(), d)?),
        Element::Text(x) => x.position = add(x.position, d)?,
        Element::Ref(x) => x.origin = add(x.origin, d)?,
        Element::Array(x) => {
            x.origin = add(x.origin, d)?;
            x.column_end = add(x.column_end, d)?;
            x.row_end = add(x.row_end, d)?;
        }
    }
    Some(e)
}

/// A circle as a polygon whose corners lie on the circle, with enough
/// corners that no edge strays more than half a database unit inside it.
///
/// A huge circle that would need more than `max_points` corners is an
/// error rather than a coarser polygon, which would lose real geometry.
fn circle_points(center: Point, r: i64, max_points: u64) -> Result<Vec<Point>, &'static str> {
    const TOO_FAR: &str = "circle reaches past the coordinate range";
    if r == 0 {
        return Ok(vec![center]);
    }
    // Precision loss is irrelevant at chip scales (|r| < 2^53).
    #[allow(clippy::cast_precision_loss)]
    let radius = r as f64;
    // Sagitta r(1 - cos(pi/n)) <= 0.5  =>  n >= pi / acos(1 - 0.5/r).
    let n = (std::f64::consts::PI / (1.0 - 0.5 / radius).clamp(-1.0, 1.0).acos()).ceil();
    #[allow(clippy::cast_precision_loss)]
    if n > max_points as f64 {
        return Err("circle needs more corners than the point limit allows");
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = n.max(8.0) as usize;
    let mut points = Vec::with_capacity(n);
    for i in 0..n {
        #[allow(clippy::cast_precision_loss)]
        let t = std::f64::consts::TAU * i as f64 / n as f64;
        #[allow(clippy::cast_possible_truncation)]
        let p = Point::new(
            center
                .x
                .checked_add((radius * t.cos()).round() as i64)
                .ok_or(TOO_FAR)?,
            center
                .y
                .checked_add((radius * t.sin()).round() as i64)
                .ok_or(TOO_FAR)?,
        );
        if points.last() != Some(&p) {
            points.push(p);
        }
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manhattan_polygons_get_their_implied_corner() {
        // A 10 x 4 rectangle as two deltas: east 10, north 4.
        let data = [0, 2, 10 << 1, 4 << 1];
        let points = point_list(&mut Bytes::new(&data, 0, false), true, 100).unwrap();
        assert_eq!(
            points,
            [
                Point::new(0, 0),
                Point::new(10, 0),
                Point::new(10, 4),
                Point::new(0, 4)
            ]
        );
    }

    #[test]
    fn circles_stay_close_to_round() {
        for r in [1000, 100_000_000] {
            let points = circle_points(Point::new(0, 0), r, 10_000_000).unwrap();
            assert!(points.len() >= 8);
            #[allow(clippy::cast_precision_loss)]
            let radius = r as f64;
            #[allow(clippy::cast_precision_loss)]
            let distance = |x: f64, y: f64| x.hypot(y) - radius;
            for (i, p) in points.iter().enumerate() {
                let q = points[(i + 1) % points.len()];
                #[allow(clippy::cast_precision_loss)]
                let (px, py, qx, qy) = (p.x as f64, p.y as f64, q.x as f64, q.y as f64);
                assert!(
                    distance(px, py).abs() <= 0.75,
                    "corner off by {}",
                    distance(px, py)
                );
                // The middle of each edge is where it strays furthest inside.
                let mid = distance(f64::midpoint(px, qx), f64::midpoint(py, qy));
                assert!(mid >= -1.25, "edge {i} of r={r} is {mid} inside");
            }
        }
    }

    #[test]
    fn huge_circles_hit_the_point_limit_instead_of_getting_coarse() {
        let err = circle_points(Point::new(0, 0), 100_000_000, 4096).unwrap_err();
        assert!(err.contains("point limit"), "{err}");
    }
}
