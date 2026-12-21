//! Short plain-text descriptions of cells and modules, for text models.
//!
//! A text model understands words, not geometry, so each design object is
//! turned into a sentence or two built from facts CONSTRUKT already knows:
//! its name split into words, its pins and what it is made of. Nothing is
//! guessed.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use construkt_gds::{Element, Library};
use construkt_netlist::{Direction, Module};

use crate::function_name;

/// Splits an identifier into lower-case words: at separators, between
/// letters and digits, and before an upper-case letter that follows a
/// lower-case one.
///
/// ```
/// use construkt_embed::split_words;
/// assert_eq!(split_words("clkGate_en2"), "clk gate en 2");
/// assert_eq!(split_words("sky130_fd_sc_hd__dfrtp_1"), "sky 130 fd sc hd dfrtp 1");
/// ```
#[must_use]
pub fn split_words(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            prev = None;
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        if let Some(p) = prev {
            let boundary = (p.is_alphabetic() && c.is_ascii_digit())
                || (p.is_ascii_digit() && c.is_alphabetic())
                || (p.is_lowercase() && c.is_uppercase());
            if boundary {
                out.push(' ');
            }
        }
        out.extend(c.to_lowercase());
        prev = Some(c);
    }
    out.trim_end().to_owned()
}

/// Describes one layout cell: its name, the text labels it carries
/// (usually pin names) and the cells placed inside it. An unknown cell
/// gives an empty string.
#[must_use]
pub fn describe_cell(library: &Library, name: &str) -> String {
    let Some(cell) = library.cell(name) else {
        return String::new();
    };
    let mut labels: Vec<&str> = Vec::new();
    let mut children: BTreeMap<&str, usize> = BTreeMap::new();
    for element in &cell.elements {
        match element {
            Element::Text(t) if !labels.contains(&t.text.as_str()) => labels.push(&t.text),
            Element::Ref(r) => *children.entry(function_name(&r.cell)).or_default() += 1,
            Element::Array(a) => {
                let copies = usize::from(a.columns) * usize::from(a.rows);
                *children.entry(function_name(&a.cell)).or_default() += copies;
            }
            _ => {}
        }
    }
    let mut out = format!(
        "layout cell {}: {}.",
        function_name(name),
        split_words(function_name(name))
    );
    if !labels.is_empty() {
        let _ = write!(out, " Labels: {}.", labels.join(" "));
    }
    if !children.is_empty() {
        let _ = write!(out, " Contains {}.", counted(&children));
    }
    out
}

/// Describes one netlist module or subcircuit: its name, its pins by
/// direction and what it is built from.
#[must_use]
pub fn describe_module(module: &Module) -> String {
    let short = function_name(&module.name);
    let mut out = format!("netlist module {short}: {}.", split_words(short));
    let mut by_direction: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for port in &module.ports {
        let direction = match port.direction {
            Direction::Input => "inputs",
            Direction::Output => "outputs",
            Direction::Inout => "inouts",
            Direction::Unknown => "pins",
        };
        by_direction.entry(direction).or_default().push(&port.name);
    }
    for (direction, names) in &by_direction {
        let _ = write!(out, " {}: {}.", capitalize(direction), names.join(" "));
    }
    let mut parts: BTreeMap<&str, usize> = BTreeMap::new();
    for instance in &module.instances {
        *parts.entry(function_name(&instance.master)).or_default() += 1;
    }
    if !parts.is_empty() {
        let _ = write!(out, " Built from {}.", counted(&parts));
    }
    out
}

/// "2 nand2, 1 inv" in name order, at most 12 kinds.
fn counted(counts: &BTreeMap<&str, usize>) -> String {
    let mut shown: Vec<String> = counts
        .iter()
        .take(12)
        .map(|(name, n)| format!("{n} {}", split_words(name)))
        .collect();
    if counts.len() > 12 {
        shown.push(format!("and {} more kinds", counts.len() - 12));
    }
    shown.join(", ")
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().chain(chars).collect::<String>()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_a_spice_cell() {
        let netlist = construkt_netlist::parse_spice(
            ".subckt sky130_fd_sc_hd__inv_2 A Y VPWR VGND\n\
             *.PININFO A:I Y:O VPWR:I VGND:I\n\
             M1 Y A VGND VGND sky130_fd_pr__nfet_01v8\n\
             M2 Y A VPWR VPWR sky130_fd_pr__pfet_01v8_hvt\n.ends\n",
        )
        .unwrap();
        let text = describe_module(&netlist.modules[0]);
        assert_eq!(
            text,
            "netlist module inv: inv. Inputs: A VPWR VGND. Outputs: Y. \
             Built from 1 nfet 01 v 8, 1 pfet 01 v 8 hvt."
        );
    }
}
