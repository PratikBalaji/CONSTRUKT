//! Collecting the facts for each kind of question.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::ControlFlow;

use construkt_core::{Layer, Rect};
use construkt_graph::{Connectivity, Direction, InstId, NetId, PinNet, SourceLine};
use construkt_index::{Geometry, Hit, LayoutIndex, Placed, PlacementId};
use construkt_xref::{net_labels, trace, NetTrace, PinCount, Stack, Start, Trace, TraceLimits};

use crate::source::user_box;
use crate::{Answer, AskError, Design, Fact, Question, Source};

/// Most placed cells or shapes to look at for one question.
const MAX_SCANNED: usize = 5_000_000;
/// Most shapes of a [`Question::Place`] whose net is worked out.
const MAX_NAMED: usize = 20;
/// Most labels of one net to look at.
const MAX_LABELS: usize = 1_000;
/// How far to follow metal just to learn its net's name.
const NAMING: TraceLimits = TraceLimits {
    max_shapes: 20_000,
    max_checks: 1_000_000,
};

const NEEDS_LAYOUT: &str = "a layout file (GDSII or OASIS)";
const NEEDS_NETLIST: &str = "a netlist file (Verilog or SPICE)";

/// A layout file's name and index.
type Layout<'a> = (&'a str, &'a LayoutIndex);

pub(crate) fn answer(
    design: &Design<'_>,
    question: &Question,
    max_facts: usize,
) -> Result<Answer, AskError> {
    let mut asked = Asked {
        design: *design,
        max_facts,
        out: Answer {
            complete: true,
            ..Answer::default()
        },
    };
    match question {
        Question::Net(name) => asked.net(name)?,
        Question::Instance(path) => asked.instance(path)?,
        Question::Cell(name) => asked.cell(name)?,
        Question::Place { region, layers } => asked.place(*region, layers.as_deref())?,
        Question::Connection {
            from,
            to,
            max_fanout,
        } => asked.connection(from, to, *max_fanout)?,
    }
    Ok(asked.out)
}

/// A question being answered.
struct Asked<'a> {
    design: Design<'a>,
    max_facts: usize,
    out: Answer,
}

impl<'a> Asked<'a> {
    /// Adds a fact. Beyond the limit it is counted but not put into words.
    fn add(&mut self, fact: impl FnOnce() -> (String, Source)) {
        self.out.total += 1;
        if self.out.facts.len() < self.max_facts {
            let (claim, source) = fact();
            self.out.facts.push(Fact { claim, source });
        }
    }

    fn note(&mut self, note: impl Into<String>) {
        self.out.notes.push(note.into());
    }

    fn graph(&self) -> Result<&'a Connectivity, AskError> {
        self.design.graph.ok_or(AskError::Missing(NEEDS_NETLIST))
    }

    fn net(&mut self, name: &str) -> Result<(), AskError> {
        let Some(graph) = self.design.graph else {
            return self.labeled_net(name);
        };
        let id = graph.net_id(name).ok_or_else(|| unknown("net", name))?;
        let net = graph.net(id).name.to_string();
        if net != name {
            self.note(format!("{name} is another name of net {net}"));
        }
        self.wiring(graph, id);
        let Some(layout) = self.design.layout else {
            return Ok(());
        };

        // Where it is labeled. Labels inside cells name the cells' own
        // pins, so only the top cell's count.
        let labels = net_labels(layout.1, graph, id, true, MAX_LABELS);
        self.out.complete &= labels.complete;
        for hit in &labels.hits {
            self.add(|| label_fact(layout, hit, Some(net.clone())));
        }

        let Some(stack) = self.design.stack else {
            self.note("without a layer stack, the net's metal cannot be followed");
            return Ok(());
        };
        let mut starts: Vec<Start> = labels.hits.iter().map(Start::at_label).collect();
        if starts.is_empty() {
            starts.extend(self.design.links.and_then(|links| links.start(id)));
        }
        let found = trace(layout.1, stack, &starts, TraceLimits::default());
        if found.shapes.is_empty() {
            self.note(format!("no metal in the layout could be tied to net {net}"));
            return Ok(());
        }
        self.metal(layout, stack, &found, &net);
        if found.complete {
            let checked = NetTrace::check(found, graph, id);
            self.metal_against_netlist(layout, graph, id, &checked);
            self.pins_in_layout(layout, graph, id, &checked.trace);
        }
        Ok(())
    }

    /// What the netlist says about a net.
    fn wiring(&mut self, graph: &Connectivity, id: NetId) {
        let net = graph.net(id);
        let name = &net.name;
        let drivers: Vec<String> = net
            .pins
            .iter()
            .map(|&pin| graph.pin(pin))
            .filter(|(_, pin)| pin.direction == Direction::Output)
            .map(|(leaf, pin)| format!("{}.{}", leaf.path, pin.pin))
            .collect();
        let first = net
            .pins
            .iter()
            .find(|&&pin| graph.pin(pin).1.direction == Direction::Output)
            .or(net.pins.first());
        if let Some(first) = first {
            self.add(|| {
                let driven = match &drivers[..] {
                    [] => String::new(),
                    [one] => format!(", driven by {one}"),
                    [one, ..] => format!(", driven by {} pins including {one}", drivers.len()),
                };
                (
                    format!("net {name} connects {} cell pin(s){driven}", net.pins.len()),
                    in_netlist(graph, first.instance, Some(id)),
                )
            });
        }
        for port in graph.ports().iter().filter(|port| port.net == id) {
            self.add(|| {
                let direction = match port.direction {
                    Direction::Unknown => String::new(),
                    known => format!(" {}", known.as_str()),
                };
                (
                    format!("net {name} is the chip's{direction} pin {}", port.name),
                    Source {
                        cell: Some(graph.top().to_owned()),
                        net: Some(name.to_string()),
                        ..line(graph.top_source())
                    },
                )
            });
        }
        for &pin in &net.pins {
            self.add(|| {
                let (_, p) = graph.pin(pin);
                pin_fact(graph, pin.instance, p)
            });
        }
    }

    /// A net in a layout without a netlist: only its labels name it.
    fn labeled_net(&mut self, name: &str) -> Result<(), AskError> {
        let layout = self.design.layout.ok_or(AskError::Missing(NEEDS_NETLIST))?;
        let mut labels: Vec<Hit<'_>> = layout
            .1
            .top_labels()
            .filter(|hit| label_text(hit) == Some(name))
            .take(MAX_LABELS + 1)
            .collect();
        if labels.len() > MAX_LABELS {
            labels.truncate(MAX_LABELS);
            self.out.complete = false;
        }
        if labels.is_empty() {
            return Err(unknown("net label in the layout's top cell", name));
        }
        for hit in &labels {
            self.add(|| label_fact(layout, hit, Some(name.to_owned())));
        }
        self.note("without a netlist, only what the layout shows is known");
        let Some(stack) = self.design.stack else {
            self.note("without a layer stack, the net's metal cannot be followed");
            return Ok(());
        };
        let starts: Vec<Start> = labels.iter().map(Start::at_label).collect();
        let found = trace(layout.1, stack, &starts, TraceLimits::default());
        self.metal(layout, stack, &found, name);
        Ok(())
    }

    /// Where a net's metal runs, layer by layer.
    fn metal(&mut self, layout: Layout<'_>, stack: &Stack, found: &Trace<'_>, net: &str) {
        let mut layers: BTreeMap<usize, (Layer, usize, Rect)> = BTreeMap::new();
        for traced in &found.shapes {
            let shape = &traced.hit.shape;
            let entry = layers
                .entry(traced.part)
                .or_insert((shape.layer, 0, shape.bbox));
            entry.1 += 1;
            entry.2 = entry.2.union(&shape.bbox);
        }
        let at_least = if found.complete { "" } else { "at least " };
        for (part, (layer, count, bbox)) in layers {
            self.add(|| {
                let part = &stack.parts()[part];
                let what = if part.is_via() { "via" } else { "metal" };
                (
                    format!(
                        "net {net} has {at_least}{count} shape(s) on {what} {}, all within this box",
                        part.name()
                    ),
                    Source {
                        layer: Some(layer),
                        bbox: Some(user_box(&bbox, layout.1.units())),
                        net: Some(net.to_owned()),
                        ..Source::file(layout.0)
                    },
                )
            });
        }
        if !found.complete {
            self.out.complete = false;
            self.note(format!(
                "net {net} is too large to follow completely, so its metal was not compared with the netlist"
            ));
        } else if found.pieces > 1 {
            self.note(format!(
                "the metal of net {net} is in {} pieces that nothing in the layer stack joins",
                found.pieces
            ));
        }
    }

    /// Does a net's metal reach the pins it should, and nothing else?
    fn metal_against_netlist(
        &mut self,
        layout: Layout<'_>,
        graph: &Connectivity,
        id: NetId,
        checked: &NetTrace<'_>,
    ) {
        let net = &graph.net(id).name;
        let check = &checked.pins;
        let source = || Source {
            bbox: checked
                .trace
                .bounds()
                .map(|b| user_box(&b, layout.1.units())),
            net: Some(net.to_string()),
            ..Source::file(layout.0)
        };
        if check.agrees() {
            self.add(|| {
                let claim = format!(
                    "the metal of net {net} reaches all {} cell pin(s) that the netlist puts on it, and no others",
                    check.matched
                );
                (claim, source())
            });
        }
        for (pins, problem) in [
            (
                &check.only_in_netlist,
                "does not reach pins that the netlist puts on it",
            ),
            (
                &check.only_in_layout,
                "reaches pins that the netlist does not put on it",
            ),
        ] {
            if !pins.is_empty() {
                self.add(|| {
                    let claim = format!("the metal of net {net} {problem}: {}", pin_counts(pins));
                    (claim, source())
                });
            }
        }
        for &other in &checked.also_named {
            let other = &graph.net(other).name;
            self.add(|| {
                let claim = format!(
                    "the metal of net {net} also carries a label of net {other}, a possible short circuit"
                );
                (claim, source())
            });
        }
    }

    /// Where a net's metal meets each cell pin.
    fn pins_in_layout(
        &mut self,
        layout: Layout<'_>,
        graph: &Connectivity,
        id: NetId,
        found: &Trace<'_>,
    ) {
        let mut labels: HashMap<(InstId, &str), &Hit<'_>> = HashMap::new();
        for hit in &found.labels {
            if let (Some(instance), Some(text)) =
                (instance_of(&self.design, &hit.placement), label_text(hit))
            {
                labels.entry((instance, text)).or_insert(hit);
            }
        }
        for &pin in &graph.net(id).pins {
            let (leaf, p) = graph.pin(pin);
            if let Some(hit) = labels.get(&(pin.instance, &*p.pin)) {
                self.add(|| {
                    let source = Source {
                        instance: Some(leaf.path.to_string()),
                        net: Some(graph.net(id).name.to_string()),
                        ..at_hit(layout, hit)
                    };
                    (format!("pin {}.{} is here", leaf.path, p.pin), source)
                });
            }
        }
    }

    fn instance(&mut self, path: &str) -> Result<(), AskError> {
        let graph = self.graph()?;
        let id = graph
            .instance_id(path)
            .ok_or_else(|| unknown("instance", path))?;
        let leaf = graph.instance(id);
        self.add(|| {
            let claim = format!(
                "instance {path} is a {} with {} connected pin(s)",
                leaf.master,
                leaf.pins.len()
            );
            (claim, in_netlist(graph, id, None))
        });
        for pin in &leaf.pins {
            self.add(|| pin_fact(graph, id, pin));
        }

        let Some(layout) = self.design.layout else {
            return Ok(());
        };
        let Some(links) = self.design.links else {
            self.note("without a layer stack, the instance cannot be found in the layout");
            return Ok(());
        };
        let placed = links.placement(id).and_then(|p| layout.1.placed(p));
        let Some(placed) = placed else {
            self.note(format!(
                "the wiring does not tell which copy of {} in the layout is instance {path}",
                leaf.master
            ));
            return Ok(());
        };
        self.add(|| {
            let claim = format!("by its wiring, instance {path} is this placed cell");
            (claim, at_placed(layout, &placed, Some(path.to_owned())))
        });
        let mut seen = BTreeSet::new();
        for hit in self.labels_of(layout.1, &placed) {
            let Some(text) = label_text(&hit) else {
                continue;
            };
            let pin = leaf.pins.iter().find(|p| &*p.pin == text);
            let Some(pin) = pin.filter(|p| seen.insert(p.pin.clone())) else {
                continue;
            };
            self.add(|| {
                let source = Source {
                    instance: Some(path.to_owned()),
                    net: Some(graph.net(pin.net).name.to_string()),
                    ..at_hit(layout, &hit)
                };
                (format!("pin {path}.{} is here", pin.pin), source)
            });
        }
        Ok(())
    }

    /// The labels on metal of one placed cell: its pins.
    fn labels_of<'b>(&self, index: &'b LayoutIndex, placed: &Placed<'_>) -> Vec<Hit<'b>> {
        let mut out = Vec::new();
        let mut scanned = 0;
        index.query_each(placed.bbox, None, |hit| {
            scanned += 1;
            let on_metal = self
                .design
                .stack
                .is_some_and(|s| s.labeled_by(hit.shape.layer).is_some());
            if on_metal && hit.placement == placed.placement && label_text(&hit).is_some() {
                out.push(hit);
            }
            if scanned < MAX_SCANNED {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        });
        out
    }

    fn cell(&mut self, name: &str) -> Result<(), AskError> {
        let instances: Vec<InstId> = self.design.graph.map_or_else(Vec::new, |graph| {
            graph
                .instance_ids()
                .filter(|&id| &*graph.instance(id).master == name)
                .collect()
        });
        let copies = self.design.layout.and_then(|(_, index)| {
            let cells = index.placed_cells();
            cells.iter().find(|c| c.name == name).map(|c| c.copies)
        });
        if instances.is_empty() && copies.is_none() {
            return Err(unknown("cell in use", name));
        }
        if let (Some(graph), Some(&first)) = (self.design.graph, instances.first()) {
            self.add(|| {
                let claim = format!(
                    "the netlist uses cell {name} {} time(s), first here",
                    instances.len()
                );
                (claim, in_netlist(graph, first, None))
            });
        }
        let Some(layout) = self.design.layout else {
            return Ok(());
        };
        let copies = copies.unwrap_or(0);
        self.add(|| {
            let source = Source {
                cell: Some(name.to_owned()),
                ..Source::file(layout.0)
            };
            (
                format!("the layout has {copies} placed copies of cell {name}"),
                source,
            )
        });
        if self.design.graph.is_some() && copies != instances.len() as u64 {
            self.note(format!(
                "the layout and the netlist do not have the same number of {name}"
            ));
        }
        if copies == 0 {
            return Ok(());
        }
        // Copies beyond the limit are counted already: no need to visit them.
        let design = self.design;
        let room = self.max_facts.saturating_sub(self.out.facts.len());
        let mut shown = 0;
        let mut scanned = 0;
        layout.1.each_placement(None, |placed| {
            scanned += 1;
            if shown == room || scanned > MAX_SCANNED {
                return ControlFlow::Break(());
            }
            if placed.cell == name {
                shown += 1;
                self.add(|| {
                    placed_fact(
                        &design,
                        layout,
                        &format!("a copy of {name} is here"),
                        &placed,
                    )
                });
            }
            ControlFlow::Continue(())
        });
        let rest = usize::try_from(copies).unwrap_or(usize::MAX) - shown;
        self.out.total = self.out.total.saturating_add(rest);
        self.out.complete &= shown == room || rest == 0;
        Ok(())
    }

    fn place(&mut self, region: Rect, layers: Option<&[Layer]>) -> Result<(), AskError> {
        let layout = self.design.layout.ok_or(AskError::Missing(NEEDS_LAYOUT))?;
        let design = self.design;
        if layers.is_none() {
            let mut scanned = 0;
            self.out.complete &= layout.1.each_placement(Some(region), |placed| {
                if scanned == MAX_SCANNED {
                    return ControlFlow::Break(());
                }
                scanned += 1;
                if placed.is_leaf {
                    self.add(|| {
                        let what = format!("a copy of cell {} is here", placed.cell);
                        placed_fact(&design, layout, &what, &placed)
                    });
                }
                ControlFlow::Continue(())
            });
        }
        let mut names = NetNames::new(&design, layout.1);
        let mut scanned = 0;
        self.out.complete &= layout.1.query_each(region, layers, |hit| {
            if scanned == MAX_SCANNED {
                return ControlFlow::Break(());
            }
            scanned += 1;
            self.add(|| shape_fact(&design, layout, &hit, names.of(&hit)));
            ControlFlow::Continue(())
        });
        if self.design.stack.is_none() {
            self.note("without a layer stack, the nets of these shapes are not known");
        } else if names.gave_up {
            self.note(format!(
                "the nets of some shapes were not worked out: their metal is too large (often power), or there are more than {MAX_NAMED} pieces to follow"
            ));
        }
        if self.out.total == 0 {
            self.note("nothing is drawn there");
        }
        Ok(())
    }

    fn connection(&mut self, from: &str, to: &str, max_fanout: usize) -> Result<(), AskError> {
        let graph = self.graph()?;
        let id = |path: &str| {
            graph
                .instance_id(path)
                .ok_or_else(|| unknown("instance", path))
        };
        let (start, end) = (id(from)?, id(to)?);
        let Some(hops) = graph.trace(start, end, max_fanout) else {
            self.note(format!(
                "no chain of nets joins {from} and {to} without going through a net with more than {max_fanout} pins"
            ));
            return Ok(());
        };
        self.add(|| {
            let claim = format!(
                "{from} (a {}) reaches {to} through {} net(s)",
                graph.instance(start).master,
                hops.len()
            );
            (claim, in_netlist(graph, start, None))
        });
        let mut previous = start;
        for hop in hops {
            self.add(|| {
                let claim = format!(
                    "net {} joins {} to {} (a {})",
                    graph.net(hop.net).name,
                    pins_on(graph, previous, hop.net),
                    pins_on(graph, hop.instance, hop.net),
                    graph.instance(hop.instance).master,
                );
                (claim, in_netlist(graph, hop.instance, Some(hop.net)))
            });
            previous = hop.instance;
        }
        Ok(())
    }
}

/// Works out which net shapes are on, following the metal of each net once.
struct NetNames<'a> {
    design: Design<'a>,
    index: &'a LayoutIndex,
    /// Net names per shape, by placement and element.
    known: HashMap<(PlacementId, usize), Option<String>>,
    followed: usize,
    /// Some shape's metal was too large, or there were too many shapes.
    gave_up: bool,
}

impl<'a> NetNames<'a> {
    fn new(design: &Design<'a>, index: &'a LayoutIndex) -> Self {
        Self {
            design: *design,
            index,
            known: HashMap::new(),
            followed: 0,
            gave_up: false,
        }
    }

    /// The net that a shape is on, or several joined by "and" if its metal
    /// carries more than one name.
    fn of(&mut self, hit: &Hit<'_>) -> Option<String> {
        let stack = self.design.stack?;
        stack.part_on(hit.shape.layer)?;
        let point = match &hit.shape.geometry {
            Geometry::Polygon(points) | Geometry::Wire { points, .. } => *points.first()?,
            Geometry::Label { .. } => return None,
        };
        let key = (hit.placement.clone(), hit.shape.element);
        if let Some(name) = self.known.get(&key) {
            return name.clone();
        }
        if self.followed == MAX_NAMED {
            self.gave_up = true;
            return None;
        }
        self.followed += 1;
        let start = Start {
            point,
            layer: hit.shape.layer,
        };
        let found = trace(self.index, stack, &[start], NAMING);
        let name = self.name(&found);
        self.gave_up |= !found.complete && name.is_none();
        for traced in &found.shapes {
            let key = (traced.hit.placement.clone(), traced.hit.shape.element);
            self.known.insert(key, name.clone());
        }
        name
    }

    /// The name of followed metal: from its labels in the top cell, or else
    /// from the netlist instances whose pins it reaches.
    fn name(&self, found: &Trace<'_>) -> Option<String> {
        let mut names: BTreeSet<String> = match self.design.graph {
            None => found.names().into_iter().map(str::to_owned).collect(),
            Some(graph) => found
                .names()
                .into_iter()
                .filter_map(|label| graph.net_id(label))
                .map(|net| graph.net(net).name.to_string())
                .collect(),
        };
        if names.is_empty() {
            let graph = self.design.graph?;
            for pin in found.pins() {
                let Some(instance) = instance_of(&self.design, &pin.placement) else {
                    continue;
                };
                let mut pins = graph.instance(instance).pins.iter();
                if let Some(p) = pins.find(|p| *p.pin == *pin.pin) {
                    names.insert(graph.net(p.net).name.to_string());
                }
            }
        }
        let names: Vec<String> = names.into_iter().collect();
        (!names.is_empty()).then(|| names.join(" and "))
    }
}

fn unknown(kind: &'static str, name: &str) -> AskError {
    AskError::Unknown {
        kind,
        name: name.to_owned(),
    }
}

fn instance_of(design: &Design<'_>, placement: &PlacementId) -> Option<InstId> {
    design.links?.instance(placement)
}

fn label_text<'h>(hit: &'h Hit<'_>) -> Option<&'h str> {
    match &hit.shape.geometry {
        Geometry::Label { text, .. } => Some(text),
        _ => None,
    }
}

/// A line of a netlist.
fn line(written: Option<SourceLine<'_>>) -> Source {
    match written {
        Some(at) => Source {
            file: at.file.to_owned(),
            line: Some(at.line),
            ..Source::default()
        },
        None => Source::file("netlist"),
    }
}

/// The netlist line that places an instance.
fn in_netlist(graph: &Connectivity, id: InstId, net: Option<NetId>) -> Source {
    let leaf = graph.instance(id);
    Source {
        instance: Some(leaf.path.to_string()),
        cell: Some(leaf.master.to_string()),
        net: net.map(|n| graph.net(n).name.to_string()),
        ..line(graph.source(id))
    }
}

/// Where a shape or label is.
fn at_hit((file, index): Layout<'_>, hit: &Hit<'_>) -> Source {
    Source {
        cell: Some(hit.cell.to_owned()),
        layout_path: Some(index.instance_path(&hit.placement)),
        layer: Some(hit.shape.layer),
        bbox: Some(user_box(&hit.shape.bbox, index.units())),
        ..Source::file(file)
    }
}

/// Where a cell is placed.
fn at_placed((file, index): Layout<'_>, placed: &Placed<'_>, instance: Option<String>) -> Source {
    Source {
        cell: Some(placed.cell.to_owned()),
        layout_path: Some(index.instance_path(&placed.placement)),
        bbox: Some(user_box(&placed.bbox, index.units())),
        instance,
        ..Source::file(file)
    }
}

/// `what`, plus the netlist's name for that placed cell if it is known.
fn placed_fact(
    design: &Design<'_>,
    layout: Layout<'_>,
    what: &str,
    placed: &Placed<'_>,
) -> (String, Source) {
    let instance = design
        .graph
        .zip(instance_of(design, &placed.placement))
        .map(|(graph, id)| graph.instance(id).path.to_string());
    let claim = match &instance {
        Some(path) => format!("{what}; by its wiring it is netlist instance {path}"),
        None => what.to_owned(),
    };
    (claim, at_placed(layout, placed, instance))
}

fn label_fact(layout: Layout<'_>, hit: &Hit<'_>, net: Option<String>) -> (String, Source) {
    let claim = format!(
        "the label {:?} is here",
        label_text(hit).unwrap_or_default()
    );
    let source = Source {
        net,
        ..at_hit(layout, hit)
    };
    (claim, source)
}

fn shape_fact(
    design: &Design<'_>,
    layout: Layout<'_>,
    hit: &Hit<'_>,
    net: Option<String>,
) -> (String, Source) {
    let what = match &hit.shape.geometry {
        Geometry::Label { .. } => return label_fact(layout, hit, net),
        Geometry::Polygon(_) => "a polygon".to_owned(),
        Geometry::Wire { width, .. } => {
            format!("a wire {} wide", layout.1.units().to_user(*width))
        }
    };
    let layer = hit.shape.layer;
    let named = design
        .stack
        .and_then(|s| Some(s.parts()[s.part_on(layer)?].name()));
    let on = named.map_or_else(
        || format!("layer {}/{}", layer.layer, layer.datatype),
        str::to_owned,
    );
    let of = net
        .as_ref()
        .map(|n| format!(", part of net {n}"))
        .unwrap_or_default();
    let source = Source {
        net,
        ..at_hit(layout, hit)
    };
    (format!("{what} on {on} is here{of}"), source)
}

fn pin_fact(graph: &Connectivity, id: InstId, pin: &PinNet) -> (String, Source) {
    let leaf = graph.instance(id);
    let role = match pin.direction {
        Direction::Unknown => String::new(),
        known => format!(" ({})", known.as_str()),
    };
    let claim = format!(
        "pin {}.{}{role} is on net {}",
        leaf.path,
        pin.pin,
        graph.net(pin.net).name
    );
    (claim, in_netlist(graph, id, Some(pin.net)))
}

/// An instance's pins on a net, such as `_1_.A`.
fn pins_on(graph: &Connectivity, id: InstId, net: NetId) -> String {
    let leaf = graph.instance(id);
    let pins: Vec<&str> = leaf
        .pins
        .iter()
        .filter(|p| p.net == net)
        .map(|p| &*p.pin)
        .collect();
    format!("{}.{}", leaf.path, pins.join("/"))
}

fn pin_counts(pins: &[PinCount]) -> String {
    const SHOWN: usize = 5;
    let mut out: Vec<String> = pins
        .iter()
        .take(SHOWN)
        .map(|p| format!("{} x {}.{}", p.count, p.cell, p.pin))
        .collect();
    if pins.len() > SHOWN {
        out.push(format!("and {} more kinds", pins.len() - SHOWN));
    }
    out.join(", ")
}
