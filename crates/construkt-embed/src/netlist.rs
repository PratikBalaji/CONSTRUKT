//! Fingerprints of netlist modules and instances.

use std::collections::{HashMap, HashSet};

use construkt_graph::{Connectivity, Direction, InstId};
use construkt_netlist::{Module, Netlist, Pin};

use crate::{add_hashed, soft, Fingerprint};

/// Buckets for hashed cell and device names.
const BUCKETS: usize = 64;
/// Positions kept when describing how widely each pin's net spreads.
const PORT_SLOTS: usize = 8;
/// Buckets for net signatures (what each net joins).
const NET_BUCKETS: usize = 128;

/// What a cell does, from its library name: the part after the last `__`
/// without a drive-strength suffix. `sky130_fd_sc_hd__nand2_4` becomes
/// `nand2`; names without that pattern are returned as they are.
///
/// ```
/// assert_eq!(construkt_embed::function_name("sky130_fd_sc_hd__nand2_4"), "nand2");
/// assert_eq!(construkt_embed::function_name("sky130_fd_pr__nfet_01v8"), "nfet_01v8");
/// assert_eq!(construkt_embed::function_name("INVX2"), "INVX2");
/// ```
#[must_use]
pub fn function_name(master: &str) -> &str {
    let base = master.rsplit_once("__").map_or(master, |(_, rest)| rest);
    match base.rsplit_once('_') {
        Some((stem, size)) if !stem.is_empty() && size.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => base,
    }
}

/// One fingerprint per module (or subcircuit) that has something inside
/// it, in file order. Black-box cells are skipped.
///
/// Blocks:
///
/// - `parts` (weight 3): what the module is built from, by function
///   (`nfet_01v8`, `pfet_01v8_hvt`, `nand2`, ...), in proportion.
/// - `nets` (weight 2): what each net joins, such as "two transistor
///   source/drains" or "an output pin and two gates", with counts reduced
///   so that parallel fingers do not matter.
/// - `net_kinds` (weight 2): the same without counts, which holds up when
///   tools merge or split transistor fingers differently. Series stacks, parallel fingers and shared gates each leave a
///   typical pattern, which tells apart cells built from the same parts
///   (an AND-OR from an OR-AND, for example).
/// - `fanout` (weight 2): how many terminals each pin of the module
///   reaches, largest first.
/// - `pins` (weight 1): how many input, output, two-way and unknown pins.
///
/// Counts are used as proportions, so a cell with four parallel fingers
/// (a stronger drive) still resembles its single-finger sibling.
#[must_use]
pub fn module_fingerprints<'a>(netlist: &'a Netlist) -> Vec<(String, Fingerprint)> {
    netlist
        .modules
        .iter()
        .filter(|m| !m.instances.is_empty())
        .map(|module| {
            let canon = alias_roots(module);
            let canonical = |net: &'a str| -> &'a str { canon.get(net).copied().unwrap_or(net) };
            let mut parts = vec![0.0; BUCKETS];
            // For each net: the kinds of terminal on it, like "nfet_01v8.sd".
            let mut terminals: HashMap<&str, Vec<String>> = HashMap::new();
            for instance in &module.instances {
                let function = function_name(&instance.master);
                add_hashed(&mut parts, function, 1.0);
                for connection in &instance.connections {
                    let kind = format!("{function}.{}", terminal_role(function, &connection.pin));
                    for net in &connection.nets {
                        terminals
                            .entry(canonical(net.as_str()))
                            .or_default()
                            .push(kind.clone());
                    }
                }
            }
            let port_bits: HashSet<&str> = module
                .ports
                .iter()
                .flat_map(|p| p.bits.iter().map(|b| canonical(b.as_str())))
                .collect();
            let mut nets = vec![0.0; NET_BUCKETS];
            let mut net_kinds = vec![0.0; NET_BUCKETS];
            for (net, kinds) in &mut terminals {
                let role = if port_bits.contains(net) {
                    "pin"
                } else {
                    "inner"
                };
                add_hashed(&mut nets, &format!("{role}:{}", net_pattern(kinds)), 1.0);
                // The same without counts, which survives tools that merge
                // or split fingers differently.
                let mut distinct = kinds.clone();
                distinct.dedup();
                add_hashed(
                    &mut net_kinds,
                    &format!("{role}:{}", distinct.join(",")),
                    1.0,
                );
            }
            let mut reach: Vec<usize> = module
                .ports
                .iter()
                .flat_map(|p| &p.bits)
                .map(|bit| terminals.get(canonical(bit.as_str())).map_or(0, Vec::len))
                .collect();
            reach.sort_unstable_by(|a, b| b.cmp(a));
            let mut fanout = vec![0.0; PORT_SLOTS];
            for (slot, n) in fanout.iter_mut().zip(&reach) {
                #[allow(clippy::cast_precision_loss)]
                let n = *n as f64;
                *slot = soft(n);
            }
            let mut pins = vec![0.0; 4];
            for port in &module.ports {
                #[allow(clippy::cast_precision_loss)]
                let width = port.bits.len() as f32;
                pins[direction_slot(port.direction)] += width;
            }
            (
                module.name.clone(),
                Fingerprint::new()
                    .with_block("parts", 3.0, parts)
                    .with_block("nets", 2.0, nets)
                    .with_block("net_kinds", 2.0, net_kinds)
                    .with_block("fanout", 2.0, fanout)
                    .with_block("pins", 1.0, pins),
            )
        })
        .collect()
}

/// For nets joined by `assign a = b;`, maps each name to one shared
/// representative, so that an aliased wire counts as the single wire it is.
/// Names without aliases are left out of the map.
fn alias_roots(module: &Module) -> HashMap<&str, &str> {
    fn find<'a>(parent: &mut HashMap<&'a str, &'a str>, x: &'a str) -> &'a str {
        let mut root = x;
        while let Some(&p) = parent.get(root) {
            if p == root {
                break;
            }
            root = p;
        }
        // Point everything on the way straight at the root, so long alias
        // chains stay fast.
        let mut at = x;
        while at != root {
            let next = parent[at];
            parent.insert(at, root);
            at = next;
        }
        root
    }
    let mut parent: HashMap<&str, &str> = HashMap::new();
    for (a, b) in &module.aliases {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            // The smaller name wins, so the result does not depend on order.
            let (root, child) = if ra < rb { (ra, rb) } else { (rb, ra) };
            parent.insert(child, root);
            parent.entry(root).or_insert(root);
        }
    }
    let names: Vec<&str> = parent.keys().copied().collect();
    names
        .into_iter()
        .map(|n| (n, find(&mut parent, n)))
        .collect()
}

/// What a net joins, as `kind*count` terms with the counts divided by
/// their greatest common divisor: parallel fingers (a stronger drive)
/// multiply every count alike and so leave the pattern unchanged, while a
/// series stack or a shared gate still changes it.
fn net_pattern(kinds: &mut [String]) -> String {
    kinds.sort_unstable();
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for kind in kinds.iter() {
        match counts.last_mut() {
            Some((k, n)) if *k == kind.as_str() => *n += 1,
            _ => counts.push((kind, 1)),
        }
    }
    let divisor = counts.iter().fold(0, |g, (_, n)| gcd(g, *n)).max(1);
    counts
        .iter()
        .map(|(k, n)| format!("{k}*{}", n / divisor))
        .collect::<Vec<_>>()
        .join(",")
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// The role of a terminal, with a transistor's interchangeable source and
/// drain merged (extraction tools may list them either way round). SPICE
/// subcircuit calls to transistor models list terminals by position: drain,
/// gate, source, bulk.
fn terminal_role(function: &str, pin: &Pin) -> String {
    let transistor = function.contains("fet") || function.contains("mos");
    match pin {
        Pin::Named(name) if transistor && (name == "d" || name == "s") => "sd".to_owned(),
        Pin::Named(name) => name.clone(),
        Pin::Position(0 | 2) if transistor => "sd".to_owned(),
        Pin::Position(i) => i.to_string(),
    }
}

fn direction_slot(direction: Direction) -> usize {
    match direction {
        Direction::Input => 0,
        Direction::Output => 1,
        Direction::Inout => 2,
        Direction::Unknown => 3,
    }
}

/// A fingerprint of one cell in a flattened design and its surroundings.
/// Nets with more than `max_fanout` pins (power, ground, clocks) are
/// ignored, as in [`Connectivity::neighbors`].
///
/// Blocks:
///
/// - `function` (weight 2): what the cell is (`nand2`, `dfxtp`, ...).
/// - `neighbors` (weight 2): what the cells sharing a net with it are.
/// - `pins` (weight 1): how many input, output, two-way and unknown pins
///   it has on the nets that count.
#[must_use]
pub fn instance_fingerprint(graph: &Connectivity, id: InstId, max_fanout: usize) -> Fingerprint {
    let leaf = graph.instance(id);
    let mut function = vec![0.0; BUCKETS];
    add_hashed(&mut function, function_name(&leaf.master), 1.0);

    let mut neighbors = vec![0.0; BUCKETS];
    for (other, nets) in graph.neighbors(id, max_fanout) {
        #[allow(clippy::cast_precision_loss)]
        let shared = nets.len() as f32;
        add_hashed(
            &mut neighbors,
            function_name(&graph.instance(other).master),
            shared,
        );
    }

    let mut pins = vec![0.0; 4];
    for pin in &leaf.pins {
        if graph.net(pin.net).pins.len() <= max_fanout {
            pins[direction_slot(pin.direction)] += 1.0;
        }
    }
    Fingerprint::new()
        .with_block("function", 2.0, function)
        .with_block("neighbors", 2.0, neighbors)
        .with_block("pins", 1.0, pins)
}
