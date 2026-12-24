//! Building the index: one small map per cell, from the bottom up.
//!
//! Each cell gets an R-tree of its own shapes and an R-tree of the cells it
//! places, both in the cell's own coordinates. Nothing is copied per
//! placement, so a cell used a million times is stored once.

use std::collections::{BTreeMap, HashMap};

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Element, Library};
use rstar::{RTree, RTreeObject, AABB};

use crate::shape::{grow, place_shape, reach};
use crate::transform::Affine;
use crate::{BuildLimits, IndexError};

/// An R-tree entry: a box and the position of what it stands for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    pub(crate) envelope: AABB<[i64; 2]>,
    pub(crate) index: usize,
}

impl RTreeObject for Entry {
    type Envelope = AABB<[i64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

pub(crate) fn aabb(r: &Rect) -> AABB<[i64; 2]> {
    AABB::from_corners([r.min().x, r.min().y], [r.max().x, r.max().y])
}

/// One placement element (a reference or an array) inside a cell.
#[derive(Debug)]
pub(crate) struct Child {
    /// The placed cell.
    pub(crate) cell: usize,
    /// Index of the placing element in its parent.
    pub(crate) element: usize,
    pub(crate) kind: ChildKind,
}

#[derive(Debug)]
pub(crate) enum ChildKind {
    /// A single placement, mapping the child into the parent.
    Single(Affine),
    /// A grid of placements.
    Array {
        origin: Point,
        transform: construkt_gds::Transform,
        columns: u16,
        rows: u16,
        column: Point,
        row: Point,
        /// The reach of the copy at column 0, row 0, in the parent.
        first: [f64; 4],
    },
}

impl ChildKind {
    /// The reach of the first copy of an array, in the parent. A single
    /// placement needs none, as there are no copies to pick from.
    pub(crate) fn first_reach(&self) -> [f64; 4] {
        match self {
            Self::Single(_) => [0.0; 4],
            Self::Array { first, .. } => *first,
        }
    }

    /// The map from the child into the parent for one array position.
    /// Computed exactly as a flat walk would, so placed shapes match it
    /// to the last unit.
    pub(crate) fn instance(&self, c: u16, r: u16) -> Affine {
        match self {
            Self::Single(a) => *a,
            Self::Array {
                origin,
                transform,
                column,
                row,
                ..
            } => {
                let (ci, ri) = (i64::from(c), i64::from(r));
                let shift =
                    Affine::translation(ci * column.x + ri * row.x, ci * column.y + ri * row.y);
                shift.compose(&Affine::placement(*origin, transform))
            }
        }
    }

    /// Number of placements this element makes.
    pub(crate) fn copies(&self) -> u64 {
        match self {
            Self::Single(_) => 1,
            Self::Array { columns, rows, .. } => u64::from(*columns) * u64::from(*rows),
        }
    }
}

/// Everything the index keeps about one cell.
#[derive(Debug)]
pub(crate) struct CellData {
    pub(crate) name: String,
    /// The cell's own shapes (not its children's), with their element index.
    pub(crate) shapes: Vec<(usize, Element)>,
    /// Per layer, an R-tree over `shapes` by reach box.
    pub(crate) trees: BTreeMap<Layer, RTree<Entry>>,
    pub(crate) children: Vec<Child>,
    /// An R-tree over `children` by the reach of everything each one places.
    pub(crate) child_tree: RTree<Entry>,
    /// Bounding box of every shape here and below, in this cell's
    /// coordinates, from the shapes' own boxes.
    pub(crate) bbox: Option<[f64; 4]>,
    /// Like `bbox`, but from reach boxes: wide enough for any placement.
    pub(crate) reach: Option<[f64; 4]>,
    /// Widest wire here or below whose width does not scale.
    pub(crate) absolute_width: i64,
    /// Widest scaling wire here or below, in this cell's units.
    pub(crate) scaled_width: f64,
    /// Largest wire span ([`crate::shape::Reach::span`]) here or below, in
    /// this cell's units.
    pub(crate) wire_span: f64,
    /// Shapes on each layer, here and below, counting every copy.
    pub(crate) counts: BTreeMap<Layer, u64>,
    /// Labels here and below, counting every copy.
    pub(crate) labels: u64,
    /// Placements of cells here and below, counting this cell once.
    pub(crate) placements: u64,
    /// Longest chain of cells from here down, counting this one.
    height: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    New,
    Open,
    Done,
}

pub(crate) struct Builder<'a> {
    library: &'a Library,
    by_name: HashMap<&'a str, usize>,
    limits: BuildLimits,
    pub(crate) cells: Vec<Option<CellData>>,
    /// Built cells, children before parents.
    pub(crate) order: Vec<usize>,
    state: Vec<State>,
    stack: Vec<usize>,
}

pub(crate) fn exceeded(limit: &'static str, max: u64) -> IndexError {
    IndexError::LimitExceeded { limit, max }
}

impl<'a> Builder<'a> {
    pub(crate) fn new(library: &'a Library, limits: BuildLimits) -> Self {
        let by_name = library
            .cells
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.as_str(), i))
            .collect();
        let n = library.cells.len();
        Self {
            library,
            by_name,
            limits,
            cells: (0..n).map(|_| None).collect(),
            order: Vec::new(),
            state: vec![State::New; n],
            stack: Vec::new(),
        }
    }

    pub(crate) fn find(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// Builds `cell` and everything it places, depth first. `depth` is the
    /// number of cells above it.
    pub(crate) fn visit(&mut self, cell: usize, depth: usize) -> Result<(), IndexError> {
        let max_depth = self.limits.max_depth;
        let too_deep = || {
            exceeded(
                "nesting depth",
                u64::try_from(max_depth).unwrap_or(u64::MAX),
            )
        };
        match self.state[cell] {
            State::Done => {
                let height = self.cells[cell].as_ref().map_or(0, |c| c.height);
                return if depth + height > max_depth {
                    Err(too_deep())
                } else {
                    Ok(())
                };
            }
            State::Open => {
                let start = self.stack.iter().position(|&c| c == cell).unwrap_or(0);
                let mut path: Vec<String> = self.stack[start..]
                    .iter()
                    .map(|&c| self.library.cells[c].name.clone())
                    .collect();
                path.push(self.library.cells[cell].name.clone());
                return Err(IndexError::Cycle(path));
            }
            State::New if depth >= max_depth => return Err(too_deep()),
            State::New => {}
        }
        self.state[cell] = State::Open;
        self.stack.push(cell);

        let library = self.library;
        let source = &library.cells[cell];
        let mut children = Vec::new();
        let mut shapes = Vec::new();
        for (index, element) in source.elements.iter().enumerate() {
            let (name, kind) = match element {
                Element::Ref(r) => (
                    &r.cell,
                    ChildKind::Single(Affine::placement(r.origin, &r.transform)),
                ),
                Element::Array(a) => (
                    &a.cell,
                    ChildKind::Array {
                        origin: a.origin,
                        transform: a.transform,
                        columns: a.columns,
                        rows: a.rows,
                        column: a.column_pitch(),
                        row: a.row_pitch(),
                        first: [0.0; 4],
                    },
                ),
                shape => {
                    shapes.push((index, shape.clone()));
                    continue;
                }
            };
            let child = self
                .find(name)
                .ok_or_else(|| IndexError::MissingReference {
                    parent: source.name.clone(),
                    missing: name.clone(),
                })?;
            self.visit(child, depth + 1)?;
            children.push(Child {
                cell: child,
                element: index,
                kind,
            });
        }

        let data = self.summarize(cell, shapes, children)?;
        self.cells[cell] = Some(data);
        self.stack.pop();
        self.state[cell] = State::Done;
        self.order.push(cell);
        Ok(())
    }

    /// Builds the R-trees and totals of a cell whose children are done.
    fn summarize(
        &self,
        cell: usize,
        shapes: Vec<(usize, Element)>,
        mut children: Vec<Child>,
    ) -> Result<CellData, IndexError> {
        let name = self.library.cells[cell].name.clone();
        let mut per_layer: BTreeMap<Layer, Vec<Entry>> = BTreeMap::new();
        let mut counts: BTreeMap<Layer, u64> = BTreeMap::new();
        let (mut bbox, mut reach_box) = (None, None);
        let (mut absolute_width, mut scaled_width, mut labels) = (0, 0.0_f64, 0_u64);
        let mut wire_span = 0.0_f64;
        let out_of_range = || IndexError::CoordinateOutOfRange { cell: name.clone() };
        for (i, (index, element)) in shapes.iter().enumerate() {
            let r = reach(element).ok_or_else(out_of_range)?;
            let own = place_shape(element, &Affine::IDENTITY, *index, i64::MAX >> 2)
                .ok_or_else(out_of_range)?;
            let layer = own.layer;
            per_layer.entry(layer).or_default().push(Entry {
                envelope: aabb(&r.bbox),
                index: i,
            });
            *counts.entry(layer).or_default() += 1;
            labels += u64::from(matches!(element, Element::Text(_)));
            bbox = union(bbox, Some(to_f(&own.bbox)));
            reach_box = union(reach_box, Some(to_f(&r.bbox)));
            absolute_width = absolute_width.max(r.absolute_width);
            scaled_width = scaled_width.max(to_f64(r.scaled_width));
            wire_span = wire_span.max(to_f64(r.span));
        }

        let mut placements = 1_u64;
        let mut height = 1;
        let mut child_entries = Vec::with_capacity(children.len());
        for (i, child) in children.iter_mut().enumerate() {
            let data = self.cells[child.cell]
                .as_ref()
                .expect("children are built first");
            height = height.max(data.height + 1);
            let copies = child.kind.copies();
            placements = placements.saturating_add(copies.saturating_mul(data.placements));
            for (layer, n) in &data.counts {
                let total = counts.entry(*layer).or_default();
                *total = total.saturating_add(copies.saturating_mul(*n));
            }
            labels = labels.saturating_add(copies.saturating_mul(data.labels));
            absolute_width = absolute_width.max(data.absolute_width);
            let base = child.kind.instance(0, 0);
            scaled_width = scaled_width.max(data.scaled_width * base.scale());
            wire_span = wire_span.max(data.wire_span * base.scale());
            if let ChildKind::Array { first, .. } = &mut child.kind {
                *first = data.reach.map_or([0.0; 4], |r| base.map_box(r));
            }
            let child_bbox = data
                .bbox
                .map(|b| spread(&child.kind, placed_bbox(base.map_box(b), data, &base)));
            let child_reach = data.reach.map(|r| spread(&child.kind, base.map_box(r)));
            bbox = union(bbox, child_bbox);
            reach_box = union(reach_box, child_reach);
            if let Some(r) = child_reach {
                child_entries.push(Entry {
                    envelope: aabb(&outward(r)),
                    index: i,
                });
            }
        }

        Ok(CellData {
            name,
            shapes,
            trees: per_layer
                .into_iter()
                .map(|(layer, entries)| (layer, RTree::bulk_load(entries)))
                .collect(),
            children,
            child_tree: RTree::bulk_load(child_entries),
            bbox,
            reach: reach_box,
            absolute_width,
            scaled_width,
            wire_span,
            counts,
            labels,
            placements,
            height,
        })
    }
}

/// A child's mapped box, widened when the placement is magnified or tilted.
///
/// Wire widths do not simply scale with the box: an absolute (negative
/// GDSII) width stays the same, and an odd width rounds its half width in
/// the child's units before it is magnified (width 1 at magnification 100
/// is 100 wide, though its box in the child is 0 wide). Growing by half the
/// widest absolute width plus one child unit covers both. It also covers
/// the rounding of a tilted wire's corners. For a straight placement at
/// magnification 1 the mapped box is already exact.
pub(crate) fn placed_bbox(b: [f64; 4], data: &CellData, placement: &Affine) -> [f64; 4] {
    let scale = placement.scale();
    #[allow(clippy::float_cmp)]
    if scale == 1.0 && placement.is_manhattan() {
        return b;
    }
    let m = to_f64(data.absolute_width) / 2.0 + scale + 1.0;
    [b[0] - m, b[1] - m, b[2] + m, b[3] + m]
}

/// The box around every copy of an array, given the box of the first.
/// The copies sit on a grid, so the farthest ones are at its corners.
fn spread(kind: &ChildKind, b: [f64; 4]) -> [f64; 4] {
    let ChildKind::Array {
        columns,
        rows,
        column,
        row,
        ..
    } = kind
    else {
        return b;
    };
    let (c, r) = (
        f64::from(columns.saturating_sub(1)),
        f64::from(rows.saturating_sub(1)),
    );
    let mut out = b;
    for (dc, dr) in [(c, 0.0), (0.0, r), (c, r)] {
        let dx = dc * to_f64(column.x) + dr * to_f64(row.x);
        let dy = dc * to_f64(column.y) + dr * to_f64(row.y);
        out = [
            out[0].min(b[0] + dx),
            out[1].min(b[1] + dy),
            out[2].max(b[2] + dx),
            out[3].max(b[3] + dy),
        ];
    }
    out
}

pub(crate) fn union(a: Option<[f64; 4]>, b: Option<[f64; 4]>) -> Option<[f64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        (a, None) => a,
        (None, b) => b,
    }
}

pub(crate) fn to_f(r: &Rect) -> [f64; 4] {
    [
        to_f64(r.min().x),
        to_f64(r.min().y),
        to_f64(r.max().x),
        to_f64(r.max().y),
    ]
}

/// The smallest integer rectangle containing `b`, grown by one unit for
/// floating-point error. Saturates at the edges of the `i64` range.
pub(crate) fn outward(b: [f64; 4]) -> Rect {
    grow(
        Rect::new(
            Point::new(floor(b[0]), floor(b[1])),
            Point::new(ceil(b[2]), ceil(b[3])),
        ),
        1,
    )
}

/// Saturating float-to-integer conversions (`as` saturates; NaN becomes 0).
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn floor(v: f64) -> i64 {
    v.floor() as i64
}

#[allow(clippy::cast_possible_truncation)]
pub(crate) fn ceil(v: f64) -> i64 {
    v.ceil() as i64
}

#[allow(clippy::cast_precision_loss)]
pub(crate) const fn to_f64(v: i64) -> f64 {
    v as f64
}
