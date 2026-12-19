//! SPICE and CDL reader.
//!
//! Understands the parts of SPICE that describe connectivity:
//! `.subckt`/`.ends` blocks, subcircuit calls (`X`), the common devices
//! (`M`, `R`, `C`, `L`, `D`, `Q`, `J`, `V`, `I`, `E`, `F`, `G`, `H`),
//! `+` continuation lines, comments, CDL's `*.PININFO` pin directions, and
//! global nets (ground node `0` and `.global` names, which are the same
//! wire in every subcircuit).
//! Parameters (`w=1u`) are ignored. `.include` and `.lib` are never
//! followed: CONSTRUKT only reads the files it is given.

use crate::error::{Error, Result};
use crate::model::{Connection, Direction, Instance, Module, Netlist, Pin, Port, Warning};

/// Name of the module that holds devices written outside any `.subckt`.
pub const TOP_LEVEL: &str = "(top)";

/// Parses SPICE or CDL text.
///
/// # Errors
///
/// Fails on a structural problem, such as `.ends` without `.subckt` or a
/// `.subckt` nested in another. Lines the reader does not understand become
/// [`Warning`]s instead.
pub fn parse_spice(text: &str) -> Result<Netlist> {
    // Node 0 is ground in every subcircuit.
    let mut netlist = Netlist {
        globals: vec!["0".to_owned()],
        ..Netlist::default()
    };
    let mut current: Option<Module> = None;
    let mut top: Option<Module> = None;

    for (line, tokens) in logical_lines(text) {
        let Some(first) = tokens.first() else {
            continue;
        };
        let keyword = first.to_ascii_lowercase();
        if keyword == "*.pininfo" {
            if let Some(module) = current.as_mut() {
                apply_pininfo(module, &tokens[1..]);
            }
        } else if keyword == ".subckt" {
            if let Some(open) = &current {
                return Err(Error::syntax(
                    line,
                    format!(
                        ".subckt inside .subckt {} (nested definitions are not supported)",
                        open.name
                    ),
                ));
            }
            current = Some(subckt_header(line, &tokens)?);
        } else if keyword == ".ends" {
            let Some(module) = current.take() else {
                return Err(Error::syntax(line, ".ends without a matching .subckt"));
            };
            netlist.modules.push(module);
        } else if keyword == ".end" {
            break;
        } else if matches!(keyword.as_str(), ".include" | ".inc" | ".lib") {
            netlist.warn(Warning {
                line,
                message: format!(
                    "{first} not followed: CONSTRUKT only reads the files it is given"
                ),
            });
        } else if keyword == ".global" {
            for name in &tokens[1..] {
                if !netlist.globals.contains(name) {
                    netlist.globals.push(name.clone());
                }
            }
        } else if keyword.starts_with('.') || keyword.starts_with('*') {
            // Other directives (.param, .model, ...) carry no connectivity.
        } else {
            match element(line, &tokens) {
                Ok(Some(instance)) => {
                    let module = match current.as_mut() {
                        Some(module) => module,
                        None => top.get_or_insert_with(|| Module::new(TOP_LEVEL, line)),
                    };
                    module.instances.push(instance);
                }
                Ok(None) => {}
                Err(message) => netlist.warn(Warning { line, message }),
            }
        }
    }
    if let Some(open) = current {
        return Err(Error::syntax(
            open.line,
            format!(".subckt {} has no .ends", open.name),
        ));
    }
    if let Some(top) = top {
        netlist.modules.push(top);
    }
    Ok(netlist)
}

/// Joins `+` continuation lines, strips comments and splits into tokens.
/// Yields the 1-based line where each logical line starts.
fn logical_lines(text: &str) -> Vec<(usize, Vec<String>)> {
    let mut out: Vec<(usize, Vec<String>)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed
            .get(..9)
            .is_some_and(|head| head.eq_ignore_ascii_case("*.pininfo"))
        {
            out.push((line, tokenize(trimmed)));
            continue;
        }
        if trimmed.starts_with('*') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('+') {
            if let Some((_, tokens)) = out.last_mut() {
                tokens.extend(tokenize(strip_inline_comment(rest)));
            }
            continue;
        }
        out.push((line, tokenize(strip_inline_comment(trimmed))));
    }
    out
}

/// Cuts a `$` or `;` comment that follows whitespace (or starts the line).
fn strip_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if (b == b'$' || b == b';') && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &line[..i];
        }
    }
    line
}

/// Splits on whitespace, glues `a = b` into `a=b`, and drops the bare `/`
/// and parentheses that CDL and some dialects put around node lists.
fn tokenize(line: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for raw in line.split_whitespace() {
        if matches!(raw, "/" | "(" | ")") {
            continue;
        }
        let glue = raw.starts_with('=') || tokens.last().is_some_and(|t| t.ends_with('='));
        match tokens.last_mut() {
            Some(last) if glue => last.push_str(raw),
            _ => tokens.push(raw.to_owned()),
        }
    }
    tokens
}

fn is_param(token: &str) -> bool {
    token.contains('=') || token.eq_ignore_ascii_case("params:")
}

/// Tokens before the first parameter.
fn positional(tokens: &[String]) -> &[String] {
    let end = tokens
        .iter()
        .position(|t| is_param(t))
        .unwrap_or(tokens.len());
    &tokens[..end]
}

fn subckt_header(line: usize, tokens: &[String]) -> Result<Module> {
    let words = positional(&tokens[1..]);
    let Some((name, pins)) = words.split_first() else {
        return Err(Error::syntax(line, ".subckt without a name"));
    };
    let mut module = Module::new(name.clone(), line);
    module.ports = pins
        .iter()
        .map(|p| Port::scalar(p.clone(), Direction::Unknown))
        .collect();
    Ok(module)
}

/// Applies CDL pin directions such as `A:I Y:O VDD:B`.
fn apply_pininfo(module: &mut Module, entries: &[String]) {
    for entry in entries {
        let Some((name, dir)) = entry.rsplit_once(':') else {
            continue;
        };
        let direction = match dir.to_ascii_uppercase().as_str() {
            "I" => Direction::Input,
            "O" => Direction::Output,
            "B" => Direction::Inout,
            _ => continue,
        };
        if let Some(port) = module.ports.iter_mut().find(|p| p.name == name) {
            port.direction = direction;
        }
    }
}

/// Does a token look like a number (a value rather than a model name)?
fn is_numeric(token: &str) -> bool {
    token
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | '{' | '\''))
}

/// Parses one device or subcircuit call. `Ok(None)` means the line carries
/// no connectivity (for example a `K` coupling).
fn element(line: usize, tokens: &[String]) -> std::result::Result<Option<Instance>, String> {
    let name = &tokens[0];
    let words = positional(&tokens[1..]);
    let kind = name.chars().next().map_or(' ', |c| c.to_ascii_uppercase());

    let named = |pins: &[&str], master: String| {
        Some(Instance {
            name: name.clone(),
            master,
            connections: pins
                .iter()
                .zip(words)
                .map(|(pin, net)| Connection {
                    pin: Pin::Named((*pin).to_owned()),
                    nets: vec![net.clone()],
                })
                .collect(),
            line,
        })
    };
    let need = |n: usize| {
        if words.len() < n {
            Err(format!(
                "{name}: expected at least {n} fields, found {}",
                words.len()
            ))
        } else {
            Ok(())
        }
    };
    let letter = || kind.to_string();

    Ok(match kind {
        'X' => {
            let Some((master, nodes)) = words.split_last() else {
                return Err(format!("{name}: missing subcircuit name"));
            };
            Some(Instance {
                name: name.clone(),
                master: master.clone(),
                connections: nodes
                    .iter()
                    .enumerate()
                    .map(|(i, net)| Connection {
                        pin: Pin::Position(i),
                        nets: vec![net.clone()],
                    })
                    .collect(),
                line,
            })
        }
        'M' => {
            need(5)?;
            named(&["d", "g", "s", "b"], words[4].clone())
        }
        'Q' => {
            need(4)?;
            if words.len() >= 5 && !is_numeric(&words[4]) {
                named(&["c", "b", "e", "s"], words[4].clone())
            } else {
                named(&["c", "b", "e"], words[3].clone())
            }
        }
        'J' => {
            need(4)?;
            named(&["d", "g", "s"], words[3].clone())
        }
        'D' => {
            need(3)?;
            named(&["a", "c"], words[2].clone())
        }
        'R' | 'C' | 'L' => {
            need(2)?;
            let master = match words.get(2) {
                Some(model) if !is_numeric(model) => model.clone(),
                _ => letter(),
            };
            named(&["p", "n"], master)
        }
        'V' | 'I' | 'F' | 'H' => {
            need(2)?;
            named(&["p", "n"], letter())
        }
        'E' | 'G' => {
            need(4)?;
            named(&["p", "n", "cp", "cn"], letter())
        }
        'K' => None,
        _ => return Err(format!("{name}: unknown element type")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_glues_parameters_and_drops_cdl_slash() {
        assert_eq!(
            tokenize("XI0 a y / inv w = 1u"),
            ["XI0", "a", "y", "inv", "w=1u"]
        );
    }

    #[test]
    fn inline_comments() {
        assert_eq!(strip_inline_comment("R1 a b 1k $ load"), "R1 a b 1k ");
        assert_eq!(strip_inline_comment("R1 a$b c 1k"), "R1 a$b c 1k");
    }
}
