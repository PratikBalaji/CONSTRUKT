//! Flattening a netlist into a [`Connectivity`].

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use construkt_netlist::{Direction, Instance, Module, Netlist, Pin};

use crate::{
    BuildLimits, Connectivity, GraphError, InstId, Leaf, Net, NetId, PinNet, PinRef, TopPort,
    Written,
};

pub(crate) fn build(
    netlist: &Netlist,
    top: Option<&str>,
    limits: BuildLimits,
) -> Result<Connectivity, GraphError> {
    let mut defs: HashMap<&str, &Module> = HashMap::new();
    for module in &netlist.modules {
        if defs.insert(&module.name, module).is_some() {
            return Err(GraphError::Duplicate(module.name.clone()));
        }
    }
    let top = choose_top(netlist, &defs, top)?;

    let mut builder = Builder {
        globals: netlist.globals.iter().map(String::as_str).collect(),
        defs,
        limits,
        parent: Vec::new(),
        names: Vec::new(),
        shared: HashMap::new(),
        leaves: Vec::new(),
        expansions: 0,
        stack: vec![&top.name],
    };
    let mut bindings = HashMap::new();
    let mut ports = Vec::new();
    for port in &top.ports {
        for bit in &port.bits {
            let id = builder.new_net(bit.clone());
            bindings.insert(bit.as_str(), id);
            ports.push((bit.clone(), port.direction, id));
        }
    }
    builder.expand(top, "", bindings, 0)?;
    Ok(Connectivity {
        files: netlist.files.clone(),
        ..builder.finish(top, ports)
    })
}

fn written(module: &Module, line: usize) -> Written {
    Written {
        file: module.file.and_then(|f| u16::try_from(f).ok()),
        line: u32::try_from(line).unwrap_or(u32::MAX),
    }
}

/// A definition with nothing inside is a black-box cell: a leaf.
fn is_leaf(module: &Module) -> bool {
    module.instances.is_empty() && module.aliases.is_empty()
}

fn choose_top<'a>(
    netlist: &'a Netlist,
    defs: &HashMap<&str, &'a Module>,
    top: Option<&str>,
) -> Result<&'a Module, GraphError> {
    if let Some(name) = top {
        return defs
            .get(name)
            .copied()
            .ok_or_else(|| GraphError::UnknownTop(name.to_owned()));
    }
    let used: HashSet<&str> = netlist
        .modules
        .iter()
        .flat_map(|m| m.instances.iter().map(|i| i.master.as_str()))
        .collect();
    let candidates: Vec<&Module> = netlist
        .modules
        .iter()
        .filter(|m| !is_leaf(m) && !used.contains(m.name.as_str()))
        .collect();
    match candidates.as_slice() {
        [] => Err(GraphError::NoTop),
        [only] => Ok(only),
        many => Err(GraphError::AmbiguousTop(
            many.iter().map(|m| m.name.clone()).collect(),
        )),
    }
}

/// A raw net before merging: an index into `Builder::parent`.
type Raw = u32;

/// A leaf before merging: path, master, (pin, direction, raw net), and where
/// it is written.
type RawLeaf<'a> = (String, &'a str, Vec<(String, Direction, Raw)>, Written);

struct Builder<'a> {
    defs: HashMap<&'a str, &'a Module>,
    limits: BuildLimits,
    /// Union-find forest over raw nets.
    parent: Vec<Raw>,
    /// The hierarchical name each raw net was created with.
    names: Vec<String>,
    /// Names that are one net design-wide: global nets (SPICE `0`,
    /// `.global`) and tie-off constants (`1'b0`, ...).
    globals: HashSet<&'a str>,
    shared: HashMap<&'a str, Raw>,
    /// Leaves with pins still pointing at raw nets.
    leaves: Vec<RawLeaf<'a>>,
    expansions: usize,
    stack: Vec<&'a str>,
}

impl<'a> Builder<'a> {
    fn new_net(&mut self, name: String) -> Raw {
        // More than u32::MAX nets is far beyond the instance limit.
        let id = Raw::try_from(self.parent.len()).unwrap_or(Raw::MAX);
        self.parent.push(id);
        self.names.push(name);
        id
    }

    fn find(&mut self, mut x: Raw) -> Raw {
        while self.parent[x as usize] != x {
            let grandparent = self.parent[self.parent[x as usize] as usize];
            self.parent[x as usize] = grandparent;
            x = grandparent;
        }
        x
    }

    fn union(&mut self, a: Raw, b: Raw) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            // Keep the older net as the root, so roots are created top-down.
            let (keep, merge) = if a < b { (a, b) } else { (b, a) };
            self.parent[merge as usize] = keep;
        }
    }

    fn is_shared(&self, name: &str) -> bool {
        name.starts_with("1'b") || self.globals.contains(name)
    }

    /// The design-wide net for a global or constant name.
    fn shared_net(&mut self, name: &'a str) -> Raw {
        if let Some(&id) = self.shared.get(name) {
            return id;
        }
        let id = self.new_net(name.to_owned());
        self.shared.insert(name, id);
        id
    }

    /// The raw net a module-local name refers to, creating it on first use.
    fn local_net(&mut self, local: &mut HashMap<&'a str, Raw>, prefix: &str, name: &'a str) -> Raw {
        if self.is_shared(name) {
            return self.shared_net(name);
        }
        if let Some(&id) = local.get(name) {
            return id;
        }
        let id = self.new_net(format!("{prefix}{name}"));
        local.insert(name, id);
        id
    }

    fn expand(
        &mut self,
        module: &'a Module,
        prefix: &str,
        mut local: HashMap<&'a str, Raw>,
        depth: usize,
    ) -> Result<(), GraphError> {
        self.expansions += 1;
        if self.expansions > self.limits.max_expansions {
            return Err(GraphError::LimitExceeded {
                limit: "module expansion",
                max: self.limits.max_expansions,
            });
        }
        if depth > self.limits.max_depth {
            return Err(GraphError::LimitExceeded {
                limit: "hierarchy depth",
                max: self.limits.max_depth,
            });
        }
        // A pin named like a global net (say VDD with `.global VDD`) still
        // joins whatever the parent connected to it with the global net.
        let bound_globals: Vec<(&'a str, Raw)> = local
            .iter()
            .filter(|(name, _)| self.is_shared(name))
            .map(|(name, id)| (*name, *id))
            .collect();
        for (name, id) in bound_globals {
            let global = self.shared_net(name);
            self.union(global, id);
        }
        for (a, b) in &module.aliases {
            let a = self.local_net(&mut local, prefix, a);
            let b = self.local_net(&mut local, prefix, b);
            self.union(a, b);
        }
        for instance in &module.instances {
            let path = format!("{prefix}{}", instance.name);
            let child = self.defs.get(instance.master.as_str()).copied();
            let pins = resolve_pins(instance, child);
            match child {
                Some(child) if !is_leaf(child) => {
                    if self.stack.contains(&child.name.as_str()) {
                        let mut cycle: Vec<String> =
                            self.stack.iter().map(|s| (*s).to_owned()).collect();
                        cycle.push(child.name.clone());
                        return Err(GraphError::Cycle(cycle));
                    }
                    // Each child pin gets its own net, named as seen from
                    // inside the child, joined to the parent's net. That way
                    // the inner name stays findable as an alias.
                    let mut bindings = HashMap::new();
                    for (pin, _, net) in pins {
                        if let Cow::Borrowed(pin) = pin {
                            let outer = self.local_net(&mut local, prefix, net);
                            let inner = self.new_net(format!("{path}/{pin}"));
                            self.union(outer, inner);
                            bindings.insert(pin, inner);
                        }
                    }
                    self.stack.push(&child.name);
                    self.expand(child, &format!("{path}/"), bindings, depth + 1)?;
                    self.stack.pop();
                }
                _ => {
                    if self.leaves.len() >= self.limits.max_instances {
                        return Err(GraphError::LimitExceeded {
                            limit: "instance",
                            max: self.limits.max_instances,
                        });
                    }
                    let pins = pins
                        .into_iter()
                        .map(|(pin, direction, net)| {
                            (
                                pin.into_owned(),
                                direction,
                                self.local_net(&mut local, prefix, net),
                            )
                        })
                        .collect();
                    let written = written(module, instance.line);
                    self.leaves.push((path, &instance.master, pins, written));
                }
            }
        }
        Ok(())
    }

    fn finish(mut self, top: &Module, ports: Vec<(String, Direction, Raw)>) -> Connectivity {
        // Number the merged nets in order of their oldest member.
        let mut net_of_root: HashMap<Raw, NetId> = HashMap::new();
        let mut net_of_raw = Vec::with_capacity(self.parent.len());
        let mut members: Vec<Vec<String>> = Vec::new();
        let names = std::mem::take(&mut self.names);
        for (raw, name) in (0..).zip(names) {
            let root = self.find(raw);
            let id = *net_of_root.entry(root).or_insert_with(|| {
                members.push(Vec::new());
                NetId(u32::try_from(members.len() - 1).unwrap_or(u32::MAX))
            });
            members[id.index()].push(name);
            net_of_raw.push(id);
        }

        let mut net_names = HashMap::new();
        let mut nets: Vec<Net> = members
            .into_iter()
            .zip(0..)
            .map(|(mut names, id)| {
                // The name nearest the top, then the shortest, wins.
                names.sort_by(|a, b| {
                    (a.matches('/').count(), a.len(), a).cmp(&(b.matches('/').count(), b.len(), b))
                });
                names.dedup();
                let mut names: Vec<Arc<str>> = names.into_iter().map(Arc::from).collect();
                for name in &names {
                    net_names.entry(Arc::clone(name)).or_insert(NetId(id));
                }
                let name = names.remove(0);
                Net {
                    name,
                    aliases: names,
                    pins: Vec::new(),
                }
            })
            .collect();

        // Cell and pin names repeat across hundreds of thousands of
        // instances: keep one shared copy of each.
        let mut shared: HashMap<String, Arc<str>> = HashMap::new();
        let mut intern = |text: &str| -> Arc<str> {
            if let Some(known) = shared.get(text) {
                return Arc::clone(known);
            }
            let new: Arc<str> = Arc::from(text);
            shared.insert(text.to_owned(), Arc::clone(&new));
            new
        };
        let mut instance_paths = HashMap::new();
        let instances: Vec<Leaf> = self
            .leaves
            .into_iter()
            .zip(0..)
            .map(|((path, master, pins, written), id)| {
                let id = InstId(id);
                let path: Arc<str> = Arc::from(path);
                instance_paths.entry(Arc::clone(&path)).or_insert(id);
                let pins = pins
                    .into_iter()
                    .zip(0..)
                    .map(|((pin, direction, raw), index)| {
                        let net = net_of_raw[raw as usize];
                        nets[net.index()].pins.push(PinRef {
                            instance: id,
                            pin: index,
                        });
                        PinNet {
                            pin: intern(&pin),
                            direction,
                            net,
                        }
                    })
                    .collect();
                Leaf {
                    path,
                    master: intern(master),
                    pins,
                    written,
                }
            })
            .collect();

        let ports = ports
            .into_iter()
            .map(|(name, direction, raw)| TopPort {
                name,
                direction,
                net: net_of_raw[raw as usize],
            })
            .collect();

        Connectivity {
            top: top.name.clone(),
            top_written: written(top, top.line),
            files: Vec::new(),
            instances,
            nets,
            ports,
            net_names,
            instance_paths,
        }
    }
}

/// Pairs each connected pin bit with its net. Pins of a defined child are
/// borrowed from its port list; pins of an unknown master are named from
/// the connection itself. Buses line up at their least significant bit, as
/// in Verilog: extra connection bits are dropped, and an input pin wider
/// than its connection has its upper bits tied to `1'b0`.
fn resolve_pins<'a>(
    instance: &'a Instance,
    child: Option<&'a Module>,
) -> Vec<(Cow<'a, str>, Direction, &'a str)> {
    let mut out = Vec::new();
    for connection in &instance.connections {
        let nets = &connection.nets;
        let port = child.and_then(|c| match &connection.pin {
            Pin::Named(name) => c.port(name),
            Pin::Position(i) => c.ports.get(*i),
        });
        if let Some(port) = port {
            let n = port.bits.len().min(nets.len());
            let (upper, lower) = port.bits.split_at(port.bits.len() - n);
            if port.direction == Direction::Input {
                for bit in upper {
                    out.push((Cow::Borrowed(bit.as_str()), port.direction, "1'b0"));
                }
            }
            for (bit, net) in lower.iter().zip(&nets[nets.len() - n..]) {
                out.push((Cow::Borrowed(bit.as_str()), port.direction, net.as_str()));
            }
            continue;
        }
        let base = match &connection.pin {
            Pin::Named(name) => name.clone(),
            Pin::Position(i) => i.to_string(),
        };
        if let [net] = nets.as_slice() {
            out.push((Cow::Owned(base), Direction::Unknown, net.as_str()));
        } else {
            for (k, net) in nets.iter().enumerate() {
                let bit = nets.len() - 1 - k;
                out.push((
                    Cow::Owned(format!("{base}[{bit}]")),
                    Direction::Unknown,
                    net.as_str(),
                ));
            }
        }
    }
    out
}
