//! A spatial index over chip layout geometry.
//!
//! [`LayoutIndex::build`] sorts each cell's own shapes into an R-tree per
//! layer, and the cells it places into another R-tree, all in that cell's
//! own coordinates. Nothing is copied per placement: a standard cell used a
//! million times is stored once. [`LayoutIndex::query`] then answers "which
//! shapes on these layers touch this region?" by walking down only the
//! placements whose area overlaps the region, placing the few candidate
//! shapes in top-level coordinates on the spot, and testing each one with
//! exact integer geometry. The answers are the same, to the last unit, as
//! flattening the whole design first.
//!
//! Every hit says where it came from (cell, element and instance path), so
//! answers can cite the source.
//!
//! ```
//! use construkt_core::{Layer, Point, Rect};
//! use construkt_gds::{Boundary, Cell, Element, Library, Units};
//! use construkt_index::LayoutIndex;
//!
//! let metal1 = Layer { layer: 68, datatype: 20 };
//! let mut cell = Cell::new("TOP");
//! cell.elements.push(Element::Boundary(Boundary {
//!     layer: metal1,
//!     points: vec![Point::new(0, 0), Point::new(100, 0), Point::new(100, 20), Point::new(0, 20)],
//! }));
//! let mut library = Library::new("demo", Units::default());
//! library.cells.push(cell);
//!
//! let index = LayoutIndex::build(&library, "TOP")?;
//! let region = Rect::new(Point::new(90, 10), Point::new(200, 200));
//! let hits = index.query(region, Some(&[metal1]));
//! assert_eq!(hits.len(), 1);
//! assert_eq!(hits[0].cell, "TOP");
//! # Ok::<(), construkt_index::IndexError>(())
//! ```

mod build;
mod geometry;
mod outline;
mod shape;
mod transform;

use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Element, Library, Units};

use build::{aabb, outward, to_f, Builder, CellData, ChildKind};
pub use outline::Outline;
pub use shape::WireEnd;
use shape::{grow, place_shape, SLACK};
pub use transform::Affine;

/// Why an index could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IndexError {
    /// The requested top cell does not exist.
    UnknownCell(String),
    /// A reference names a cell that does not exist.
    MissingReference {
        /// The cell containing the reference.
        parent: String,
        /// The missing cell.
        missing: String,
    },
    /// A cell places itself, directly or through other cells.
    Cycle(Vec<String>),
    /// The design, counting every copy of every cell, is larger than the
    /// configured [`BuildLimits`].
    LimitExceeded {
        /// Which limit was hit.
        limit: &'static str,
        /// Its configured value.
        max: u64,
    },
    /// A placed shape lands outside the supported coordinate range,
    /// usually because of an extreme magnification.
    CoordinateOutOfRange {
        /// The cell containing the shape.
        cell: String,
    },
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCell(name) => write!(f, "no cell named {name:?}"),
            Self::MissingReference { parent, missing } => {
                write!(f, "cell {parent:?} references missing cell {missing:?}")
            }
            Self::Cycle(path) => write!(f, "cell hierarchy loops: {}", path.join(" -> ")),
            Self::LimitExceeded { limit, max } => {
                write!(f, "design exceeds the {limit} limit of {max}")
            }
            Self::CoordinateOutOfRange { cell } => write!(
                f,
                "a shape in cell {cell:?} lands outside the supported coordinate range"
            ),
        }
    }
}

impl std::error::Error for IndexError {}

/// Safety limits for [`LayoutIndex::build_with_limits`].
///
/// A few hundred bytes of GDSII can describe billions of shapes (for example
/// arrays of arrays of arrays). The index stores each cell once, so building
/// it stays cheap, but a query over such a design could still run for ever.
/// These limits make such files fail fast with
/// [`IndexError::LimitExceeded`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildLimits {
    /// Most shapes the design may contain, counting every copy.
    pub max_shapes: u64,
    /// Most cell placements, counting every copy and each array element.
    pub max_placements: u64,
    /// Deepest allowed nesting of cells.
    pub max_depth: usize,
    /// Largest absolute coordinate or wire width, in database units, after placement.
    pub max_coordinate: i64,
}

impl Default for BuildLimits {
    /// Generous defaults, sized for full chips: 100 billion shapes, 10
    /// billion placements, 256 levels, and coordinates within ±2^48
    /// database units (about ±280 m at 1 nm).
    fn default() -> Self {
        Self {
            max_shapes: 100_000_000_000,
            max_placements: 10_000_000_000,
            max_depth: 256,
            max_coordinate: 1 << 48,
        }
    }
}

/// A shape in top-level coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// A filled polygon (from a GDSII boundary or box).
    Polygon(Vec<Point>),
    /// A wire, already expanded into the rectangles it covers.
    Wire {
        /// Center-line points.
        points: Vec<Point>,
        /// Width in database units.
        width: i64,
        /// Covered area, one rectangle (or conservative box) per segment.
        segments: Vec<Rect>,
        /// How the wire ends. Round ends are half disks of diameter `width`
        /// centered on the first and last point, which `segments` does not
        /// include.
        end: WireEnd,
    },
    /// A text label at a point.
    Label {
        /// Anchor position.
        position: Point,
        /// The text.
        text: String,
    },
}

/// One placed shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// Layer and datatype.
    pub layer: Layer,
    /// Geometry in top-level coordinates.
    pub geometry: Geometry,
    /// Bounding box in top-level coordinates.
    pub bbox: Rect,
    /// Index of the source element inside its cell.
    pub element: usize,
}

impl Shape {
    /// Returns `true` if the shape itself (not just its bounding box)
    /// touches `region`. This is the exact test behind every query.
    #[must_use]
    pub fn intersects(&self, region: &Rect) -> bool {
        if !self.bbox.intersects(region) {
            return false;
        }
        match &self.geometry {
            Geometry::Polygon(points) => geometry::polygon_intersects_rect(points, region),
            Geometry::Wire {
                points,
                width,
                segments,
                end,
            } => {
                segments.iter().any(|s| s.intersects(region))
                    || (*end == WireEnd::Round
                        && [points.first(), points.last()]
                            .into_iter()
                            .flatten()
                            .any(|&c| geometry::disk_intersects_rect(c, *width, region)))
            }
            Geometry::Label { position, .. } => region.contains_point(*position),
        }
    }

    /// Do the two shapes overlap or touch? A shared edge or corner counts.
    ///
    /// To test one shape against many, keep its [`Outline`] instead.
    #[must_use]
    pub fn touches(&self, other: &Self) -> bool {
        self.bbox.expand(1).intersects(&other.bbox)
            && Outline::of(self).touches(&Outline::of(other))
    }
}

/// Identifies one placement of a cell: the chain of placements from the
/// top cell down to it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlacementId(Arc<Step>);

#[derive(Debug, PartialEq, Eq, Hash)]
struct Step {
    cell: usize,
    parent: Option<PlacementId>,
    /// The element in the parent cell that created this placement, and the array position if any.
    via: Option<(usize, Option<(u16, u16)>)>,
}

impl PlacementId {
    /// Is this the top cell itself, rather than a cell placed in it?
    #[must_use]
    pub fn is_top(&self) -> bool {
        self.0.parent.is_none()
    }

    fn root(cell: usize) -> Self {
        Self(Arc::new(Step {
            cell,
            parent: None,
            via: None,
        }))
    }

    fn child(&self, cell: usize, element: usize, position: Option<(u16, u16)>) -> Self {
        Self(Arc::new(Step {
            cell,
            parent: Some(self.clone()),
            via: Some((element, position)),
        }))
    }
}

/// A query result.
#[derive(Debug, Clone)]
pub struct Hit<'a> {
    /// The shape, placed in top-level coordinates.
    pub shape: Shape,
    /// Name of the cell that defines the shape.
    pub cell: &'a str,
    /// Which placement of that cell, for [`LayoutIndex::instance_path`].
    pub placement: PlacementId,
}

/// One placed copy of a cell. See [`LayoutIndex::each_placement`].
#[derive(Debug, Clone)]
pub struct Placed<'a> {
    /// The cell's name.
    pub cell: &'a str,
    /// Which copy it is, for [`LayoutIndex::instance_path`].
    pub placement: PlacementId,
    /// Box around everything in it, in top-level coordinates. As exact as
    /// [`LayoutIndex::bounds`].
    pub bbox: Rect,
    /// `true` if the cell places no other cells (a standard cell, usually).
    pub is_leaf: bool,
}

/// One cell of the design and how often it is used. See
/// [`LayoutIndex::placed_cells`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedCell<'a> {
    /// The cell's name.
    pub name: &'a str,
    /// Copies in the whole design, counting every level of nesting.
    pub copies: u64,
    /// `true` if the cell places no other cells (a standard cell, usually).
    pub is_leaf: bool,
}

/// A spatial index over a cell hierarchy.
#[derive(Debug)]
pub struct LayoutIndex {
    /// Per library cell; `None` for cells the top cell does not use.
    cells: Vec<Option<CellData>>,
    /// Built cells, children before parents.
    order: Vec<usize>,
    root: usize,
    max_coordinate: i64,
    units: Units,
    top: String,
}

/// Where a search currently is: a placement and its map to the top cell.
struct At<'p> {
    cell: usize,
    to_world: Affine,
    id: &'p PlacementId,
}

type Visitor<'v, 'a> = dyn FnMut(Hit<'a>) -> ControlFlow<()> + 'v;

impl LayoutIndex {
    /// Indexes `top` and everything it places.
    ///
    /// Labels are indexed too, on their own layers, because they usually name
    /// pins and nets.
    ///
    /// Uses the default [`BuildLimits`].
    ///
    /// # Errors
    ///
    /// Fails if `top` or a referenced cell does not exist, if the hierarchy
    /// loops, or if the design exceeds the default limits.
    pub fn build(library: &Library, top: &str) -> Result<Self, IndexError> {
        Self::build_with_limits(library, top, BuildLimits::default())
    }

    /// Like [`LayoutIndex::build`], with explicit safety limits.
    ///
    /// # Errors
    ///
    /// As [`LayoutIndex::build`], checked against `limits`.
    pub fn build_with_limits(
        library: &Library,
        top: &str,
        limits: BuildLimits,
    ) -> Result<Self, IndexError> {
        let mut builder = Builder::new(library, limits);
        let root = builder
            .find(top)
            .ok_or_else(|| IndexError::UnknownCell(top.to_owned()))?;
        builder.visit(root, 0)?;
        let index = Self {
            cells: builder.cells,
            order: builder.order,
            root,
            max_coordinate: limits.max_coordinate,
            units: library.units,
            top: top.to_owned(),
        };
        let data = index.cell(root);
        if data.placements > limits.max_placements {
            return Err(build::exceeded("placement", limits.max_placements));
        }
        if data
            .counts
            .values()
            .fold(0_u64, |a, n| a.saturating_add(*n))
            > limits.max_shapes
        {
            return Err(build::exceeded("shape", limits.max_shapes));
        }
        let at = At {
            cell: root,
            to_world: Affine::IDENTITY,
            id: &PlacementId::root(root),
        };
        if let Some(cell) = index.out_of_range(&at) {
            return Err(IndexError::CoordinateOutOfRange { cell });
        }
        Ok(index)
    }

    fn cell(&self, i: usize) -> &CellData {
        self.cells[i]
            .as_ref()
            .expect("only built cells are reachable")
    }

    /// Shapes on the given layers (all layers if `None`) that touch `region`.
    ///
    /// Results are exact, not just bounding-box overlaps, and sorted by layer
    /// and then by position for stable output.
    #[must_use]
    pub fn query(&self, region: Rect, layers: Option<&[Layer]>) -> Vec<Hit<'_>> {
        let mut hits = Vec::new();
        self.query_each(region, layers, |hit| {
            hits.push(hit);
            ControlFlow::Continue(())
        });
        hits.sort_by_key(|h| (h.shape.layer, h.shape.bbox.min().x, h.shape.bbox.min().y));
        hits
    }

    /// Calls `found` for each shape that [`LayoutIndex::query`] would
    /// return, in no particular order, until it returns
    /// [`ControlFlow::Break`]. Use it to stop early on huge results.
    ///
    /// Returns `false` if `found` stopped the search.
    pub fn query_each<'a>(
        &'a self,
        region: Rect,
        layers: Option<&[Layer]>,
        mut found: impl FnMut(Hit<'a>) -> ControlFlow<()>,
    ) -> bool {
        let id = PlacementId::root(self.root);
        let at = At {
            cell: self.root,
            to_world: Affine::IDENTITY,
            id: &id,
        };
        self.search(&at, region, layers, &mut found).is_continue()
    }

    fn search<'a>(
        &'a self,
        at: &At<'_>,
        region: Rect,
        layers: Option<&[Layer]>,
        found: &mut Visitor<'_, 'a>,
    ) -> ControlFlow<()> {
        let data = self.cell(at.cell);
        if layers.is_some_and(|ls| !ls.iter().any(|l| data.counts.contains_key(l))) {
            return ControlFlow::Continue(());
        }
        // The region in this cell's own coordinates, grown so that rounding
        // and unscaled wire widths cannot hide a shape that touches it.
        let grown = grow(region, SLACK.saturating_add(data.absolute_width));
        let mut local = at.to_world.inverse().map_or_else(
            || {
                Rect::new(
                    Point::new(i64::MIN, i64::MIN),
                    Point::new(i64::MAX, i64::MAX),
                )
            },
            |inverse| outward(inverse.map_box(to_f(&grown))),
        );
        // A wire's exact test uses a box around each slanted segment, square
        // to the top cell. When this cell is tilted (say by 45°), that box
        // pokes out of the wire's reach as seen from here, by at most the
        // reach's own size. Growing the region by the largest such size
        // keeps every candidate.
        if !at.to_world.is_manhattan() {
            local = grow(local, build::ceil(data.wire_span) + 1);
        }
        let envelope = aabb(&local);

        for (layer, tree) in &data.trees {
            if layers.is_some_and(|ls| !ls.contains(layer)) {
                continue;
            }
            for entry in tree.locate_in_envelope_intersecting(envelope) {
                let (index, element) = &data.shapes[entry.index];
                let Some(shape) = place_shape(element, &at.to_world, *index, self.max_coordinate)
                else {
                    continue;
                };
                if shape.intersects(&region) {
                    found(Hit {
                        shape,
                        cell: &data.name,
                        placement: at.id.clone(),
                    })?;
                }
            }
        }

        for entry in data.child_tree.locate_in_envelope_intersecting(envelope) {
            let child = &data.children[entry.index];
            for_each_copy(&child.kind, child.kind.first_reach(), &local, |c, r| {
                let id = at
                    .id
                    .child(child.cell, child.element, position(&child.kind, c, r));
                let next = At {
                    cell: child.cell,
                    to_world: at.to_world.compose(&child.kind.instance(c, r)),
                    id: &id,
                };
                self.search(&next, region, layers, found)
            })?;
        }
        ControlFlow::Continue(())
    }

    /// Calls `found` for every placed cell (not the top cell itself) whose
    /// box touches `region`, or for all of them if `None`, parents before
    /// what they place, until it returns [`ControlFlow::Break`]. Cells that
    /// hold no shapes are left out.
    ///
    /// Returns `false` if `found` stopped the search.
    pub fn each_placement<'a>(
        &'a self,
        region: Option<Rect>,
        mut found: impl FnMut(Placed<'a>) -> ControlFlow<()>,
    ) -> bool {
        let id = PlacementId::root(self.root);
        let at = At {
            cell: self.root,
            to_world: Affine::IDENTITY,
            id: &id,
        };
        self.placements_below(&at, region, &mut found).is_continue()
    }

    fn placements_below<'a>(
        &'a self,
        at: &At<'_>,
        region: Option<Rect>,
        found: &mut dyn FnMut(Placed<'a>) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let everywhere = Rect::new(
            Point::new(i64::MIN, i64::MIN),
            Point::new(i64::MAX, i64::MAX),
        );
        for child in &self.cell(at.cell).children {
            let data = self.cell(child.cell);
            let Some(bbox) = data.bbox else { continue };
            // The first copy's box and the region, both as this cell sees
            // them, to visit only nearby array copies. The region is grown
            // by all that `placed_bbox` and rounding may add to the box.
            let base = child.kind.instance(0, 0);
            let first = base.map_box(bbox);
            let margin = SLACK
                .saturating_add(data.absolute_width)
                .saturating_add(build::ceil(at.to_world.scale() * base.scale()));
            let mut local = region
                .zip(at.to_world.inverse())
                .map_or(everywhere, |(region, inverse)| {
                    outward(inverse.map_box(to_f(&grow(region, margin))))
                });
            // Seen from a tilted cell, the upright box around a copy sticks
            // out of the copy's own box, by less than that box's size.
            if !at.to_world.is_manhattan() {
                let size = (first[2] - first[0]) + (first[3] - first[1]);
                local = grow(local, build::ceil(size) + 1);
            }
            for_each_copy(&child.kind, first, &local, |c, r| {
                let id = at
                    .id
                    .child(child.cell, child.element, position(&child.kind, c, r));
                let to_world = at.to_world.compose(&child.kind.instance(c, r));
                let Some(bbox) = self.placed_box(child.cell, &to_world) else {
                    return ControlFlow::Continue(());
                };
                if region.is_some_and(|r| !r.intersects(&bbox)) {
                    return ControlFlow::Continue(());
                }
                found(Placed {
                    cell: &data.name,
                    placement: id.clone(),
                    bbox,
                    is_leaf: data.children.is_empty(),
                })?;
                let next = At {
                    cell: child.cell,
                    to_world,
                    id: &id,
                };
                self.placements_below(&next, region, found)
            })?;
        }
        ControlFlow::Continue(())
    }

    /// The box around everything in a cell, once placed.
    fn placed_box(&self, cell: usize, to_world: &Affine) -> Option<Rect> {
        let data = self.cell(cell);
        let b = data.bbox?;
        Some(corners(build::placed_bbox(
            to_world.map_box(b),
            data,
            to_world,
        )))
    }

    /// The placed cell that `id` stands for.
    ///
    /// Returns `None` if the cell holds no shapes.
    #[must_use]
    pub fn placed(&self, id: &PlacementId) -> Option<Placed<'_>> {
        let data = self.cell(id.0.cell);
        Some(Placed {
            cell: &data.name,
            placement: id.clone(),
            bbox: self.placed_box(id.0.cell, &self.placement_map(id))?,
            is_leaf: data.children.is_empty(),
        })
    }

    /// The map from a placed cell's coordinates to the top cell's.
    fn placement_map(&self, id: &PlacementId) -> Affine {
        let (Some(parent), Some((element, position))) = (&id.0.parent, id.0.via) else {
            return Affine::IDENTITY;
        };
        let children = &self.cell(parent.0.cell).children;
        let (c, r) = position.unwrap_or((0, 0));
        // Children are listed in element order.
        let child = children
            .binary_search_by_key(&element, |child| child.element)
            .map_or(Affine::IDENTITY, |i| children[i].kind.instance(c, r));
        self.placement_map(parent).compose(&child)
    }

    /// Calls `found` for every label whose text satisfies `matches`, in the
    /// order a walk of the design meets them, until it returns
    /// [`ControlFlow::Break`]. Only parts of the design that hold a
    /// matching label are visited.
    pub fn find_labels<'a>(
        &'a self,
        matches: impl Fn(&str) -> bool,
        mut found: impl FnMut(Hit<'a>) -> ControlFlow<()>,
    ) {
        let mut relevant = vec![None; self.cells.len()];
        if !self.holds_label(self.root, &matches, &mut relevant) {
            return;
        }
        let id = PlacementId::root(self.root);
        let at = At {
            cell: self.root,
            to_world: Affine::IDENTITY,
            id: &id,
        };
        let _ = self.labels_below(&at, &matches, &relevant, &mut found);
    }

    /// The labels placed directly in the top cell (not inside the cells it
    /// places), in file order. Top-cell labels usually name the chip's pins.
    pub fn top_labels(&self) -> impl Iterator<Item = Hit<'_>> + '_ {
        let data = self.cell(self.root);
        let id = PlacementId::root(self.root);
        data.shapes.iter().filter_map(move |(index, element)| {
            if !matches!(element, Element::Text(_)) {
                return None;
            }
            let shape = place_shape(element, &Affine::IDENTITY, *index, self.max_coordinate)?;
            Some(Hit {
                shape,
                cell: &data.name,
                placement: id.clone(),
            })
        })
    }

    /// Does `cell` or anything it places hold a matching label? Memoized.
    fn holds_label(
        &self,
        cell: usize,
        matches: &impl Fn(&str) -> bool,
        relevant: &mut Vec<Option<bool>>,
    ) -> bool {
        if let Some(known) = relevant[cell] {
            return known;
        }
        let data = self.cell(cell);
        let mut holds = data.labels > 0
            && data
                .shapes
                .iter()
                .any(|(_, e)| matches!(e, Element::Text(t) if matches(&t.text)));
        for child in &data.children {
            if self.cell(child.cell).labels > 0 {
                holds |= self.holds_label(child.cell, matches, relevant);
            }
        }
        relevant[cell] = Some(holds);
        holds
    }

    fn labels_below<'a>(
        &'a self,
        at: &At<'_>,
        matches: &impl Fn(&str) -> bool,
        relevant: &[Option<bool>],
        found: &mut Visitor<'_, 'a>,
    ) -> ControlFlow<()> {
        let data = self.cell(at.cell);
        // Own labels and children, in element order, as the file lists them.
        let mut children = data.children.iter().peekable();
        let mut shapes = data.shapes.iter().peekable();
        loop {
            let next_shape = shapes.peek().map(|(i, _)| *i);
            let next_child = children.peek().map(|c| c.element);
            match (next_shape, next_child) {
                (None, None) => return ControlFlow::Continue(()),
                (Some(s), c) if c.is_none_or(|c| s < c) => {
                    let (index, element) = shapes.next().expect("peeked");
                    if !matches!(element, Element::Text(t) if matches(&t.text)) {
                        continue;
                    }
                    if let Some(shape) =
                        place_shape(element, &at.to_world, *index, self.max_coordinate)
                    {
                        found(Hit {
                            shape,
                            cell: &data.name,
                            placement: at.id.clone(),
                        })?;
                    }
                }
                _ => {
                    let child = children.next().expect("peeked");
                    if relevant[child.cell] != Some(true) {
                        continue;
                    }
                    let everywhere = Rect::new(
                        Point::new(i64::MIN, i64::MIN),
                        Point::new(i64::MAX, i64::MAX),
                    );
                    for_each_copy(
                        &child.kind,
                        child.kind.first_reach(),
                        &everywhere,
                        |c, r| {
                            let id =
                                at.id
                                    .child(child.cell, child.element, position(&child.kind, c, r));
                            let next = At {
                                cell: child.cell,
                                to_world: at.to_world.compose(&child.kind.instance(c, r)),
                                id: &id,
                            };
                            self.labels_below(&next, matches, relevant, found)
                        },
                    )?;
                }
            }
        }
    }

    /// The first cell holding a shape that lands outside the coordinate
    /// range, looking only where the conservative boxes say it might.
    fn out_of_range(&self, at: &At<'_>) -> Option<String> {
        let data = self.cell(at.cell);
        let limit = build::to_f64(self.max_coordinate);
        let fits = |b: [f64; 4]| b.iter().all(|v| v.abs() <= limit);
        let reach_fits = data.reach.is_none_or(|r| fits(at.to_world.map_box(r)));
        let widths_fit = data.scaled_width * at.to_world.scale() <= limit
            && data.absolute_width <= self.max_coordinate;
        if reach_fits && widths_fit {
            return None;
        }
        for (index, element) in &data.shapes {
            if place_shape(element, &at.to_world, *index, self.max_coordinate).is_none() {
                return Some(data.name.clone());
            }
        }
        let everywhere = Rect::new(
            Point::new(i64::MIN, i64::MIN),
            Point::new(i64::MAX, i64::MAX),
        );
        let mut culprit = None;
        for child in &data.children {
            let _ = for_each_copy(
                &child.kind,
                child.kind.first_reach(),
                &everywhere,
                |c, r| {
                    let next = At {
                        cell: child.cell,
                        to_world: at.to_world.compose(&child.kind.instance(c, r)),
                        id: at.id,
                    };
                    culprit = self.out_of_range(&next);
                    if culprit.is_some() {
                        ControlFlow::Break(())
                    } else {
                        ControlFlow::Continue(())
                    }
                },
            );
            if culprit.is_some() {
                break;
            }
        }
        culprit
    }

    /// A readable path from the top cell to a placement, e.g. `TOP/INV#e1[2,0]`.
    ///
    /// Each step is the placed cell's name, the index of the reference element
    /// in its parent (`#e1`), and for arrays the column and row.
    #[must_use]
    pub fn instance_path(&self, id: &PlacementId) -> String {
        let mut steps = Vec::new();
        let mut current = Some(id);
        while let Some(PlacementId(step)) = current {
            let name = &self.cell(step.cell).name;
            steps.push(match step.via {
                None => name.clone(),
                Some((element, None)) => format!("{name}#e{element}"),
                Some((element, Some((c, r)))) => format!("{name}#e{element}[{c},{r}]"),
            });
            current = step.parent.as_ref();
        }
        steps.reverse();
        steps.join("/")
    }

    /// Number of shapes on each layer, labels included, counting every copy.
    pub fn layers(&self) -> impl Iterator<Item = (Layer, u64)> + '_ {
        self.cell(self.root).counts.iter().map(|(l, n)| (*l, *n))
    }

    /// Total number of shapes, labels included, counting every copy.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.layers().fold(0, |a, (_, n)| a.saturating_add(n))
    }

    /// Number of labels, counting every copy.
    #[must_use]
    pub fn label_count(&self) -> u64 {
        self.cell(self.root).labels
    }

    /// Every cell the design uses, with how many copies of it the whole
    /// design contains (the top cell counts once), parents before children.
    #[must_use]
    pub fn placed_cells(&self) -> Vec<PlacedCell<'_>> {
        let mut copies = vec![0_u64; self.cells.len()];
        copies[self.root] = 1;
        let mut out = Vec::with_capacity(self.order.len());
        for &cell in self.order.iter().rev() {
            let data = self.cell(cell);
            for child in &data.children {
                let more = copies[cell].saturating_mul(child.kind.copies());
                copies[child.cell] = copies[child.cell].saturating_add(more);
            }
            out.push(PlacedCell {
                name: &data.name,
                copies: copies[cell],
                is_leaf: data.children.is_empty(),
            });
        }
        out
    }

    /// Number of distinct cells the top cell uses, itself included.
    #[must_use]
    pub fn cell_count(&self) -> usize {
        self.cells.iter().flatten().count()
    }

    /// Returns `true` if the design holds no shapes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bounding box of everything indexed.
    ///
    /// Exact when every placement is at a multiple of 90° without
    /// magnification, as in almost all designs. Otherwise it may be a few
    /// units larger than the shapes themselves.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        self.cell(self.root).bbox.map(corners)
    }

    /// Units of the source library.
    #[must_use]
    pub fn units(&self) -> Units {
        self.units
    }

    /// Name of the top cell.
    #[must_use]
    pub fn top(&self) -> &str {
        &self.top
    }
}

/// The smallest whole-number box around `b`.
fn corners(b: [f64; 4]) -> Rect {
    Rect::new(
        Point::new(build::floor(b[0]), build::floor(b[1])),
        Point::new(build::ceil(b[2]), build::ceil(b[3])),
    )
}

/// The array position to record in an instance path.
fn position(kind: &ChildKind, c: u16, r: u16) -> Option<(u16, u16)> {
    matches!(kind, ChildKind::Array { .. }).then_some((c, r))
}

/// Calls `each` for every copy that a placement element makes whose box may
/// touch `local`. `first` is the box of the copy at column 0, row 0, and both
/// are in the parent's coordinates.
///
/// For the usual grids, whose steps run along x and y, only the columns and
/// rows that can touch the region are visited. Other grids check each copy.
fn for_each_copy(
    kind: &ChildKind,
    first: [f64; 4],
    local: &Rect,
    mut each: impl FnMut(u16, u16) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let ChildKind::Array {
        columns,
        rows,
        column,
        row,
        ..
    } = kind
    else {
        return each(0, 0);
    };
    let region = to_f(local);
    let (cols, rws) = if column.y == 0 && row.x == 0 {
        (
            steps(first[0], first[2], column.x, *columns, region[0], region[2]),
            steps(first[1], first[3], row.y, *rows, region[1], region[3]),
        )
    } else if column.x == 0 && row.y == 0 {
        (
            steps(first[1], first[3], column.y, *columns, region[1], region[3]),
            steps(first[0], first[2], row.x, *rows, region[0], region[2]),
        )
    } else {
        (0..*columns, 0..*rows)
    };
    for c in cols {
        for r in rws.clone() {
            each(c, r)?;
        }
    }
    ControlFlow::Continue(())
}

/// The steps `k` in `0..n` for which `[lo, hi]` moved by `k * pitch`
/// overlaps `[a, b]`, widened by one step on each side for rounding.
fn steps(lo: f64, hi: f64, pitch: i64, n: u16, a: f64, b: f64) -> std::ops::Range<u16> {
    if n == 0 {
        return 0..0;
    }
    if pitch == 0 {
        return if hi >= a && lo <= b { 0..n } else { 0..0 };
    }
    let p = build::to_f64(pitch);
    let (k0, k1) = if p > 0.0 {
        ((a - hi) / p, (b - lo) / p)
    } else {
        ((b - lo) / p, (a - hi) / p)
    };
    let last = f64::from(n - 1);
    let (k0, k1) = ((k0.ceil() - 1.0).max(0.0), (k1.floor() + 1.0).min(last));
    if k0 > k1 {
        return 0..0;
    }
    // Both lie in 0..n, so the conversions are exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let range = (k0 as u16)..(k1 as u16 + 1);
    range
}
