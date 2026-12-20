//! `construkt netlist`: connectivity questions from the command line.

use std::collections::HashMap;
use std::fmt::Write as _;

use construkt_graph::{Connectivity, Direction, InstId, PinRef};

/// What the user asked about.
pub enum Question {
    /// Overview of the design.
    Summary,
    /// Every pin on one net.
    Net(String),
    /// The pins and nets of one instance.
    Instance(String),
    /// Nets and instances whose names contain some text.
    Find(String),
    /// The shortest chain of nets between two instances.
    Trace(String, String),
}

/// Answers `question` about `graph` as plain text.
pub fn answer(
    graph: &Connectivity,
    question: &Question,
    limit: usize,
    max_fanout: usize,
) -> Result<String, String> {
    match question {
        Question::Summary => Ok(summary(graph)),
        Question::Net(name) => net(graph, name, limit),
        Question::Instance(path) => instance(graph, path),
        Question::Find(text) => Ok(find(graph, text, limit)),
        Question::Trace(from, to) => trace(graph, from, to, max_fanout),
    }
}

fn summary(g: &Connectivity) -> String {
    let mut usage: HashMap<&str, usize> = HashMap::new();
    for leaf in g.instances() {
        *usage.entry(&leaf.master).or_default() += 1;
    }
    let mut usage: Vec<_> = usage.into_iter().collect();
    usage.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let mut out = String::new();
    let _ = writeln!(out, "top module: {}", g.top());
    let _ = writeln!(out, "instances:  {}", g.instances().len());
    let _ = writeln!(out, "nets:       {}", g.nets().len());
    let _ = writeln!(out, "top pins:   {}", g.ports().len());
    let _ = writeln!(out, "most used cells:");
    for (cell, count) in usage.iter().take(10) {
        let _ = writeln!(out, "  {count:>8}  {cell}");
    }
    out
}

fn net(g: &Connectivity, name: &str, limit: usize) -> Result<String, String> {
    let id = g
        .net_id(name)
        .ok_or_else(|| format!("no net named {name:?}; try --find"))?;
    let net = g.net(id);
    let mut out = String::new();
    let _ = writeln!(out, "net {} ({} pins)", net.name, net.pins.len());
    if !net.aliases.is_empty() {
        let shown: Vec<&str> = net.aliases.iter().take(10).map(String::as_str).collect();
        let more = net.aliases.len() - shown.len();
        let suffix = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        let _ = writeln!(out, "also called: {}{suffix}", shown.join(", "));
    }
    if let Some(port) = g.ports().iter().find(|p| p.net == id) {
        let _ = writeln!(out, "top-level {} pin", port.direction.as_str());
    }
    for pin in net.pins.iter().take(limit) {
        let _ = writeln!(out, "  {}", describe_pin(g, *pin));
    }
    if net.pins.len() > limit {
        let _ = writeln!(out, "  ... {} more (raise --limit)", net.pins.len() - limit);
    }
    Ok(out)
}

fn describe_pin(g: &Connectivity, pin: PinRef) -> String {
    let (leaf, pin) = g.pin(pin);
    let role = match pin.direction {
        Direction::Output => "  (drives)",
        _ => "",
    };
    format!("{}.{}  [{}]{role}", leaf.path, pin.pin, leaf.master)
}

fn find_instance(g: &Connectivity, path: &str) -> Result<InstId, String> {
    g.instance_id(path)
        .ok_or_else(|| format!("no instance named {path:?}; try --find"))
}

fn instance(g: &Connectivity, path: &str) -> Result<String, String> {
    let leaf = g.instance(find_instance(g, path)?);
    let mut out = String::new();
    let _ = writeln!(out, "{}  [{}]", leaf.path, leaf.master);
    for pin in &leaf.pins {
        let net = g.net(pin.net);
        let _ = writeln!(
            out,
            "  {:<10} {:<8} {}  ({} pins)",
            pin.pin,
            pin.direction.as_str(),
            net.name,
            net.pins.len()
        );
    }
    Ok(out)
}

fn find(g: &Connectivity, text: &str, limit: usize) -> String {
    let needle = text.to_lowercase();
    let nets: Vec<_> = g
        .nets()
        .iter()
        .filter(|n| n.name.to_lowercase().contains(&needle))
        .collect();
    let instances: Vec<_> = g
        .instances()
        .iter()
        .filter(|l| {
            l.path.to_lowercase().contains(&needle) || l.master.to_lowercase().contains(&needle)
        })
        .collect();
    let mut out = String::new();
    let _ = writeln!(out, "{} nets:", nets.len());
    for n in nets.iter().take(limit) {
        let _ = writeln!(out, "  {}  ({} pins)", n.name, n.pins.len());
    }
    let _ = writeln!(out, "{} instances:", instances.len());
    for l in instances.iter().take(limit) {
        let _ = writeln!(out, "  {}  [{}]", l.path, l.master);
    }
    out
}

fn trace(g: &Connectivity, from: &str, to: &str, max_fanout: usize) -> Result<String, String> {
    let (a, b) = (find_instance(g, from)?, find_instance(g, to)?);
    let Some(hops) = g.trace(a, b, max_fanout) else {
        return Ok(format!(
            "{from} and {to} are not connected through nets with at most {max_fanout} pins\n"
        ));
    };
    let mut out = format!("{from}\n");
    for hop in hops {
        let net = g.net(hop.net);
        let leaf = g.instance(hop.instance);
        let _ = writeln!(out, "  --{}--> {}  [{}]", net.name, leaf.path, leaf.master);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> Connectivity {
        let netlist = construkt_netlist::parse_verilog(
            "module inv(input A, output Y); endmodule
             module top(input a, output y); wire n;
               inv u1(.A(a), .Y(n)); inv u2(.A(n), .Y(y)); endmodule",
        )
        .unwrap();
        Connectivity::build(&netlist, None).unwrap()
    }

    #[test]
    fn answers_each_question() {
        let g = graph();
        let ask = |q: Question| answer(&g, &q, 50, 50).unwrap();
        assert!(ask(Question::Summary).contains("instances:  2"));
        let net = ask(Question::Net("n".into()));
        assert!(net.contains("u1.Y  [inv]  (drives)"), "{net}");
        assert!(ask(Question::Instance("u2".into())).contains("Y          output   y"));
        assert!(ask(Question::Find("u".into())).contains("2 instances:"));
        assert_eq!(
            ask(Question::Trace("u1".into(), "u2".into())),
            "u1\n  --n--> u2  [inv]\n"
        );
        assert!(answer(&g, &Question::Net("zz".into()), 50, 50).is_err());
    }
}
