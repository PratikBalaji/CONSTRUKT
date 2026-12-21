//! Structural (gate-level) Verilog reader.
//!
//! Reads what synthesis and place-and-route tools write: modules, port and
//! net declarations with bus ranges, cell and module instances with named
//! or positional connections, bit selects, concatenations, constants and
//! plain `assign a = b;` aliases. `` `ifdef `` blocks are honored using
//! `` `define``s from the same file. Behavioral code (`always`, `initial`,
//! `specify`, `generate`, functions) is skipped and reported as a warning.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::error::{Error, Result};
use crate::model::{Connection, Direction, Instance, Module, Netlist, Pin, Port, Warning};

/// The widest bus or constant the reader expands into bits. Wider ranges
/// are treated as a single wire and reported, so a hostile `[1e9:0]`
/// cannot exhaust memory.
pub const MAX_BUS_WIDTH: i64 = 1 << 16;

/// How deeply concatenations may nest.
const MAX_NESTING: usize = 64;

/// Parses Verilog text.
///
/// # Errors
///
/// Fails if a module has no `endmodule` or no name. Constructs the reader
/// does not understand become [`Warning`]s instead.
pub fn parse_verilog(text: &str) -> Result<Netlist> {
    let source = preprocess(&strip_comments(text));
    let tokens = lex(&source);
    let newlines = source
        .bytes()
        .enumerate()
        .filter_map(|(i, b)| (b == b'\n').then_some(i))
        .collect();
    Parser {
        tokens: &tokens,
        source: &source,
        newlines,
        pos: 0,
        netlist: Netlist::default(),
    }
    .run()
}

// ---------------------------------------------------------------------------
// Comments and preprocessor

/// Blanks out `//` and `/* */` comments, keeping newlines so line numbers
/// stay right. Strings and escaped identifiers are copied untouched.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                    }
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            '"' => {
                out.push(c);
                let mut escaped = false;
                for c in chars.by_ref() {
                    out.push(c);
                    if c == '"' && !escaped || c == '\n' {
                        break;
                    }
                    escaped = c == '\\' && !escaped;
                }
            }
            '\\' => {
                out.push(c);
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() {
                        break;
                    }
                    out.push(c);
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Applies `` `define``, `` `undef`` and `` `ifdef``/`` `ifndef``/
/// `` `elsif``/`` `else``/`` `endif``, blanking directive lines and inactive
/// branches. Macro bodies are not expanded; other directives are dropped.
fn preprocess(text: &str) -> String {
    struct Branch {
        parent_active: bool,
        taken: bool,
        active: bool,
    }
    let mut defines: HashSet<String> = HashSet::new();
    let mut stack: Vec<Branch> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut continuation = false;

    for line in text.split('\n') {
        let active = stack.last().is_none_or(|b| b.active);
        let trimmed = line.trim_start();
        if continuation {
            continuation = line.trim_end().ends_with('\\');
        } else if let Some(directive) = trimmed.strip_prefix('`') {
            let mut words = directive.split_whitespace();
            let keyword = words.next().unwrap_or("");
            let name = words.next().unwrap_or("").to_owned();
            match keyword {
                "define" if active => {
                    defines.insert(name);
                    continuation = line.trim_end().ends_with('\\');
                }
                "undef" if active => {
                    defines.remove(&name);
                }
                "ifdef" | "ifndef" => {
                    let cond = defines.contains(&name) == (keyword == "ifdef");
                    stack.push(Branch {
                        parent_active: active,
                        taken: cond,
                        active: active && cond,
                    });
                }
                "elsif" => {
                    if let Some(b) = stack.last_mut() {
                        let cond = !b.taken && defines.contains(&name);
                        b.taken |= cond;
                        b.active = b.parent_active && cond;
                    }
                }
                "else" => {
                    if let Some(b) = stack.last_mut() {
                        b.active = b.parent_active && !b.taken;
                        b.taken = true;
                    }
                }
                "endif" => {
                    stack.pop();
                }
                _ => {
                    // Lines that merely start with a macro use keep their text.
                    if active && !is_directive(keyword) {
                        out.push_str(line);
                    }
                }
            }
        } else if active {
            out.push_str(line);
        }
        out.push('\n');
    }
    out.pop();
    out
}

fn is_directive(word: &str) -> bool {
    matches!(
        word,
        "timescale"
            | "include"
            | "celldefine"
            | "endcelldefine"
            | "default_nettype"
            | "resetall"
            | "unconnected_drive"
            | "nounconnected_drive"
            | "line"
            | "pragma"
            | "begin_keywords"
            | "end_keywords"
            | "define"
            | "undef"
    )
}

// ---------------------------------------------------------------------------
// Lexer

/// A token borrows its text from the source, so lexing allocates nothing
/// per token: a large netlist has tens of millions of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'s> {
    Ident(&'s str),
    Num(&'s str),
    Sym(char),
}

/// One token: just its text, borrowed from the source (16 bytes). What
/// kind of token it is follows from its first character, and its line is
/// worked out from its position only when a warning needs it.
#[derive(Debug, Clone, Copy)]
struct Token<'s> {
    /// The token's text; an escaped identifier keeps its leading `\`.
    text: &'s str,
}

impl<'s> Token<'s> {
    fn tok(self) -> Tok<'s> {
        let first = self.text.as_bytes().first().copied().unwrap_or(b' ');
        if first == b'\\' {
            Tok::Ident(&self.text[1..])
        } else if first.is_ascii_alphabetic() || first == b'_' {
            Tok::Ident(self.text)
        } else if first.is_ascii_digit() || first == b'\'' {
            Tok::Num(self.text)
        } else {
            Tok::Sym(self.text.chars().next().unwrap_or(' '))
        }
    }
}

fn lex(text: &str) -> Vec<Token<'_>> {
    // Works on bytes: everything with meaning in Verilog is ASCII, and every
    // slice below starts and ends at an ASCII byte, so it is valid UTF-8.
    let bytes = text.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let start = i;
        let tok = if b.is_ascii_whitespace() {
            i += 1;
            continue;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            while word(at(i)) {
                i += 1;
            }
            &text[start..i]
        } else if b == b'\\' {
            i += 1;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &text[start..i]
        } else if b.is_ascii_digit() || b == b'\'' {
            i += 1;
            while word(at(i)) || at(i) == b'\'' || at(i) == b'?' {
                i += 1;
            }
            &text[start..i]
        } else if b == b'`' {
            // A macro use such as `UNIT_DELAY: macros are not expanded.
            i += 1;
            while word(at(i)) {
                i += 1;
            }
            continue;
        } else if b == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\n' {
                i += if bytes[i] == b'\\' && at(i + 1) != b'\n' {
                    2
                } else {
                    1
                };
            }
            i += 1;
            continue;
        } else if b == b'(' && at(i + 1) == b'*' && at(i + 2) != b')' {
            // An attribute such as (* keep *): skip it.
            i += 2;
            while i < bytes.len() && !(bytes[i] == b'*' && at(i + 1) == b')') {
                i += 1;
            }
            i += 2;
            continue;
        } else {
            // Any other character, ASCII or not, is a one-character symbol.
            let c = text[i..].chars().next().unwrap_or(' ');
            i += c.len_utf8();
            &text[start..i]
        };
        tokens.push(Token { text: tok });
    }
    tokens
}

// ---------------------------------------------------------------------------
// Parser

/// A declared bus range, `[msb:lsb]`.
type Range = (i64, i64);

/// Per-module state while parsing.
#[derive(Default)]
struct Scope {
    header: Vec<String>,
    directions: HashMap<String, Direction>,
    ranges: HashMap<String, Range>,
}

impl Scope {
    fn bits(&self, name: &str) -> Vec<String> {
        match self.ranges.get(name) {
            Some(&range) => range_bits(name, range),
            None => vec![name.to_owned()],
        }
    }
}

/// Is `[msb:lsb]` narrow enough to expand? (Overflow-free for any bounds.)
fn within_width(msb: i64, lsb: i64) -> bool {
    msb.abs_diff(lsb) < MAX_BUS_WIDTH.unsigned_abs()
}

fn range_bits(name: &str, (msb, lsb): Range) -> Vec<String> {
    let step = if msb >= lsb { -1 } else { 1 };
    let mut bits = Vec::new();
    let mut i = msb;
    loop {
        bits.push(format!("{name}[{i}]"));
        if i == lsb {
            break;
        }
        i += step;
    }
    bits
}

struct Parser<'a> {
    tokens: &'a [Token<'a>],
    /// Where the source starts in memory, and the offset of every line
    /// break, to turn a token's position into a line number.
    source: &'a str,
    newlines: Vec<usize>,
    pos: usize,
    netlist: Netlist,
}

const NET_KINDS: &[&str] = &[
    "wire", "tri", "tri0", "tri1", "wand", "wor", "triand", "trior", "trireg", "supply0",
    "supply1", "reg", "logic", "uwire",
];
const MODIFIERS: &[&str] = &[
    "wire", "tri", "reg", "logic", "signed", "unsigned", "var", "scalared", "vectored", "supply0",
    "supply1", "tri0", "tri1", "wand", "wor", "uwire",
];
const SKIP_STATEMENTS: &[&str] = &[
    "parameter",
    "localparam",
    "defparam",
    "genvar",
    "integer",
    "real",
    "realtime",
    "time",
    "event",
    "specparam",
    "timeunit",
    "timeprecision",
    "import",
];
const BLOCKS: &[(&str, &str)] = &[
    ("specify", "endspecify"),
    ("function", "endfunction"),
    ("task", "endtask"),
    ("generate", "endgenerate"),
    ("table", "endtable"),
];
const BEHAVIORAL: &[&str] = &[
    "always",
    "always_ff",
    "always_comb",
    "always_latch",
    "initial",
    "final",
];

impl<'a> Parser<'a> {
    fn run(mut self) -> Result<Netlist> {
        while let Some(token) = self.peek() {
            match &token.tok() {
                Tok::Ident(w) if *w == "module" || *w == "macromodule" => {
                    self.pos += 1;
                    let module = self.module(self.line_of(token))?;
                    self.netlist.modules.push(module);
                }
                Tok::Ident(w) if *w == "primitive" => self.skip_past_word("endprimitive"),
                _ => self.pos += 1,
            }
        }
        Ok(self.netlist)
    }

    // -- token helpers ------------------------------------------------------

    fn peek(&self) -> Option<&'a Token<'a>> {
        self.tokens.get(self.pos)
    }

    fn peek_tok(&self) -> Option<Tok<'a>> {
        self.peek().map(|t| t.tok())
    }

    fn line(&self) -> usize {
        self.peek()
            .or_else(|| self.tokens.last())
            .map_or(1, |t| self.line_of(t))
    }

    /// The 1-based line a token is on.
    fn line_of(&self, token: &Token<'_>) -> usize {
        let offset = (token.text.as_ptr() as usize).saturating_sub(self.source.as_ptr() as usize);
        1 + self.newlines.partition_point(|&n| n < offset)
    }

    fn is_sym(&self, c: char) -> bool {
        self.peek_tok() == Some(Tok::Sym(c))
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek_tok(), Some(Tok::Ident(x)) if x == w)
    }

    fn eat_sym(&mut self, c: char) -> bool {
        let found = self.is_sym(c);
        if found {
            self.pos += 1;
        }
        found
    }

    fn ident(&mut self) -> Option<String> {
        match self.peek_tok() {
            Some(Tok::Ident(w)) => {
                self.pos += 1;
                Some((*w).to_owned())
            }
            _ => None,
        }
    }

    fn warn(&mut self, line: usize, message: impl Into<String>) {
        self.netlist.warn(Warning {
            line,
            message: message.into(),
        });
    }

    /// Skips a balanced `( ... )`, `[ ... ]` or `{ ... }` starting at the
    /// current opening bracket and returns the tokens inside.
    fn balanced(&mut self) -> &'a [Token<'a>] {
        let start = self.pos + 1;
        let mut depth = 0usize;
        while let Some(t) = self.peek() {
            self.pos += 1;
            match t.tok() {
                Tok::Sym('(' | '[' | '{') => depth += 1,
                Tok::Sym(')' | ']' | '}') => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return &self.tokens[start..self.pos - 1];
                    }
                }
                _ => {}
            }
        }
        &self.tokens[start.min(self.tokens.len())..]
    }

    /// Skips to just past the next `;` at bracket depth 0, stopping before
    /// `endmodule` so a broken statement cannot swallow the module end.
    fn skip_statement(&mut self) {
        while let Some(t) = self.peek() {
            match &t.tok() {
                Tok::Sym(';') => {
                    self.pos += 1;
                    return;
                }
                Tok::Sym('(' | '[' | '{') => {
                    self.balanced();
                }
                Tok::Ident(w) if *w == "endmodule" => return,
                _ => self.pos += 1,
            }
        }
    }

    fn skip_past_word(&mut self, end: &str) {
        while let Some(t) = self.peek() {
            self.pos += 1;
            if matches!(&t.tok(), Tok::Ident(w) if *w == end) {
                return;
            }
        }
    }

    /// Skips one behavioral statement, including nested begin/end blocks.
    fn skip_behavioral(&mut self) {
        let mut depth = 0usize;
        while let Some(t) = self.peek() {
            match &t.tok() {
                Tok::Ident(w) if *w == "endmodule" => return,
                Tok::Ident(w) if matches!(*w, "begin" | "case" | "casex" | "casez" | "fork") => {
                    depth += 1;
                    self.pos += 1;
                }
                Tok::Ident(w)
                    if matches!(*w, "end" | "endcase" | "join" | "join_any" | "join_none") =>
                {
                    depth = depth.saturating_sub(1);
                    self.pos += 1;
                    if depth == 0 && !self.is_word("else") {
                        return;
                    }
                }
                Tok::Sym(';') => {
                    self.pos += 1;
                    if depth == 0 && !self.is_word("else") {
                        return;
                    }
                }
                Tok::Sym('(' | '[' | '{') => {
                    self.balanced();
                }
                _ => self.pos += 1,
            }
        }
    }

    // -- modules ------------------------------------------------------------

    fn module(&mut self, line: usize) -> Result<Module> {
        let Some(name) = self.ident() else {
            return Err(Error::syntax(line, "module without a name"));
        };
        let mut module = Module::new(name, line);
        let mut scope = Scope::default();

        if self.eat_sym('#') && self.is_sym('(') {
            self.balanced();
        }
        if self.is_sym('(') {
            let header = self.balanced();
            self.header(header, &mut scope);
        }
        self.skip_statement();

        loop {
            let Some(token) = self.peek() else {
                return Err(Error::syntax(
                    line,
                    format!("module {} has no endmodule", module.name),
                ));
            };
            let Tok::Ident(word) = &token.tok() else {
                if token.tok() != Tok::Sym(';') {
                    self.warn(
                        self.line_of(token),
                        "unexpected symbol in module body; skipped",
                    );
                }
                self.skip_statement();
                continue;
            };
            let word: &str = word;
            if word == "endmodule" {
                self.pos += 1;
                break;
            }
            if let Some(direction) = direction(word) {
                self.pos += 1;
                self.declaration(Some(direction), &mut scope, &mut module);
            } else if NET_KINDS.contains(&word) {
                self.pos += 1;
                self.declaration(None, &mut scope, &mut module);
            } else if word == "assign" {
                self.pos += 1;
                self.assign(&scope, &mut module);
            } else if SKIP_STATEMENTS.contains(&word) {
                self.skip_statement();
            } else if let Some((_, end)) = BLOCKS.iter().find(|(start, _)| *start == word) {
                if word == "generate" {
                    self.warn(self.line_of(token), "generate block skipped");
                }
                self.skip_past_word(end);
            } else if BEHAVIORAL.contains(&word) {
                self.warn(
                    self.line_of(token),
                    format!("{word} block skipped (behavioral code)"),
                );
                self.pos += 1;
                self.skip_behavioral();
            } else {
                self.instantiation(&scope, &mut module);
            }
        }

        module.ports = scope
            .header
            .iter()
            .map(|name| Port {
                name: name.clone(),
                direction: scope.directions.get(name).copied().unwrap_or_default(),
                bits: scope.bits(name),
            })
            .collect();
        Ok(module)
    }

    /// Reads the `( ... )` port list after the module name, ANSI or not.
    fn header(&mut self, tokens: &'a [Token<'a>], scope: &mut Scope) {
        let mut direction = None;
        let mut range = None;
        for item in split_top_level(tokens, ',') {
            let mut name = None;
            let mut i = 0;
            while i < item.len() {
                match &item[i].tok() {
                    Tok::Ident(w) => {
                        if let Some(d) = self::direction(w) {
                            direction = Some(d);
                            range = None;
                        } else if !MODIFIERS.contains(w) {
                            name = Some((*w).to_owned());
                        }
                    }
                    Tok::Sym('[') => {
                        let end = matching(item, i).unwrap_or(item.len());
                        range = self.range(&item[i + 1..end], self.line_of(&item[i]));
                        i = end;
                    }
                    _ => {}
                }
                i += 1;
            }
            let Some(name) = name else { continue };
            if let Some(d) = direction {
                scope.directions.insert(name.clone(), d);
                if let Some(r) = range {
                    scope.ranges.insert(name.clone(), r);
                }
            }
            scope.header.push(name);
        }
    }

    /// Parses `[msb:lsb]` with plain integer bounds.
    fn range(&mut self, inner: &[Token<'_>], line: usize) -> Option<Range> {
        let parts = split_top_level(inner, ':');
        let bound = |part: &[Token<'_>]| -> Option<i64> {
            match part {
                [t] => number(t),
                [minus, t] if is_sym(Some(minus), '-') => number(t).map(|v| -v),
                _ => None,
            }
        };
        let range = match parts.as_slice() {
            [msb, lsb] => bound(msb).zip(bound(lsb)),
            _ => None,
        };
        match range {
            Some((msb, lsb)) if within_width(msb, lsb) => Some((msb, lsb)),
            Some(_) => {
                self.warn(
                    line,
                    "bus wider than the supported maximum; treated as one wire",
                );
                None
            }
            None => {
                self.warn(line, "bus range is not a plain number; treated as one wire");
                None
            }
        }
    }

    /// `input [3:0] a, b;` or `wire [7:0] x = y;`.
    fn declaration(
        &mut self,
        direction: Option<Direction>,
        scope: &mut Scope,
        module: &mut Module,
    ) {
        let line = self.line();
        let mut range = None;
        loop {
            match self.peek_tok() {
                Some(Tok::Ident(w)) if MODIFIERS.contains(&w) => self.pos += 1,
                Some(Tok::Sym('#')) => {
                    self.pos += 1;
                    if self.is_sym('(') {
                        self.balanced();
                    } else {
                        self.pos += 1;
                    }
                }
                Some(Tok::Sym('(')) => {
                    self.balanced();
                }
                Some(Tok::Sym('[')) => {
                    let inner = self.balanced();
                    range = self.range(inner, line);
                }
                _ => break,
            }
        }
        let start = self.pos;
        self.skip_statement();
        let end = self.pos.saturating_sub(1).max(start);
        for item in split_top_level(&self.tokens[start..end], ',') {
            let Some(Tok::Ident(name)) = item.first().map(|t| t.tok()) else {
                continue;
            };
            if let Some(d) = direction {
                scope.directions.insert((*name).to_owned(), d);
            }
            if let Some(r) = range {
                scope.ranges.insert((*name).to_owned(), r);
            }
            if let Some(eq) = item.iter().position(|t| t.tok() == Tok::Sym('=')) {
                self.alias(scope, module, &item[..eq], &item[eq + 1..]);
            }
        }
    }

    /// `assign a = b, c = d;`
    fn assign(&mut self, scope: &Scope, module: &mut Module) {
        let start = self.pos;
        self.skip_statement();
        let end = self.pos.saturating_sub(1).max(start);
        let mut body = &self.tokens[start..end];
        // Drop a delay or drive strength before the first target.
        while let Some(t) = body.first() {
            match t.tok() {
                Tok::Sym('#') => body = body.get(2..).unwrap_or_default(),
                Tok::Sym('(') => body = matching(body, 0).map_or(&[], |end| &body[end + 1..]),
                _ => break,
            }
        }
        for item in split_top_level(body, ',') {
            match item.iter().position(|t| t.tok() == Tok::Sym('=')) {
                Some(eq) => self.alias(scope, module, &item[..eq], &item[eq + 1..]),
                None => self.warn(
                    self.line_of(&self.tokens[start.min(end)]),
                    "assign without '='; skipped",
                ),
            }
        }
    }

    fn alias(&mut self, scope: &Scope, module: &mut Module, lhs: &[Token<'_>], rhs: &[Token<'_>]) {
        let line = lhs.first().map_or(self.line(), |t| self.line_of(t));
        match (expr_bits(lhs, scope), expr_bits(rhs, scope)) {
            (Some(a), Some(b)) if a.len() == b.len() => {
                module.aliases.extend(a.into_iter().zip(b));
            }
            _ => self.warn(line, "assign with logic or mismatched widths skipped"),
        }
    }

    /// `CELL #(params) u1 (.A(x), .Y(y)), u2 (...);` or `and (y, a, b);`.
    fn instantiation(&mut self, scope: &Scope, module: &mut Module) {
        let line = self.line();
        let Some(master) = self.ident() else {
            self.skip_statement();
            return;
        };
        if self.eat_sym('#') {
            if self.is_sym('(') {
                self.balanced();
            } else {
                self.pos += 1;
            }
        }
        loop {
            let name = self
                .ident()
                .unwrap_or_else(|| format!("{master}_{}_{}", line, module.instances.len()));
            if self.is_sym('[') {
                self.warn(line, format!("instance array {name} read as one instance"));
                self.balanced();
            }
            if !self.is_sym('(') {
                self.warn(
                    line,
                    format!("could not read statement starting with {master:?}"),
                );
                self.skip_statement();
                return;
            }
            let list = self.balanced();
            let connections = self.connections(list, scope, &name);
            module.instances.push(Instance {
                name,
                master: master.clone(),
                connections,
                line,
            });
            if self.eat_sym(',') {
                continue;
            }
            if !self.eat_sym(';') {
                self.warn(line, format!("missing ';' after instance of {master}"));
                self.skip_statement();
            }
            return;
        }
    }

    fn connections(
        &mut self,
        list: &[Token<'_>],
        scope: &Scope,
        instance: &str,
    ) -> Vec<Connection> {
        let mut out = Vec::new();
        for (position, item) in split_top_level(list, ',').into_iter().enumerate() {
            let line = item.first().map_or(self.line(), |t| self.line_of(t));
            if item.is_empty() {
                continue;
            }
            let (pin, expr) = if is_sym(item.first(), '.') {
                let Some(Tok::Ident(pin)) = item.get(1).map(|t| t.tok()) else {
                    self.warn(
                        line,
                        format!("{instance}: unsupported connection (such as .*)"),
                    );
                    continue;
                };
                let Some(inner) = parenthesized(&item[2..]) else {
                    self.warn(line, format!("{instance}.{pin}: could not read connection"));
                    continue;
                };
                if inner.is_empty() {
                    continue; // An explicitly unconnected pin: .A()
                }
                (Pin::Named((*pin).to_owned()), inner)
            } else {
                (Pin::Position(position), item)
            };
            match expr_bits(expr, scope) {
                Some(nets) => out.push(Connection { pin, nets }),
                None => self.warn(
                    line,
                    format!("{instance}: connection is an expression, not a net; skipped"),
                ),
            }
        }
        out
    }
}

fn direction(word: &str) -> Option<Direction> {
    match word {
        "input" => Some(Direction::Input),
        "output" => Some(Direction::Output),
        "inout" => Some(Direction::Inout),
        _ => None,
    }
}

fn is_sym(token: Option<&Token<'_>>, c: char) -> bool {
    token.is_some_and(|t| t.tok() == Tok::Sym(c))
}

/// A plain integer token's value.
fn number(token: &Token<'_>) -> Option<i64> {
    match &token.tok() {
        Tok::Num(n) => n.parse().ok(),
        _ => None,
    }
}

/// The tokens inside `( ... )` when `tokens` is exactly that.
fn parenthesized<'t>(tokens: &'t [Token<'t>]) -> Option<&'t [Token<'t>]> {
    match tokens {
        [open, inner @ .., close] if is_sym(Some(open), '(') && is_sym(Some(close), ')') => {
            Some(inner)
        }
        _ => None,
    }
}

/// Index of the bracket that closes the one at `open`, if it is closed.
fn matching(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        match t.tok() {
            Tok::Sym('(' | '[' | '{') => depth += 1,
            Tok::Sym(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits on `sep` outside any brackets.
fn split_top_level<'t>(tokens: &'t [Token<'t>], sep: char) -> Vec<&'t [Token<'t>]> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, t) in tokens.iter().enumerate() {
        match t.tok() {
            Tok::Sym('(' | '[' | '{') => depth += 1,
            Tok::Sym(')' | ']' | '}') => depth = depth.saturating_sub(1),
            Tok::Sym(c) if c == sep && depth == 0 => {
                parts.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < tokens.len() || !parts.is_empty() {
        parts.push(&tokens[start..]);
    }
    parts
}

// ---------------------------------------------------------------------------
// Expressions

/// The nets an expression names, one per bit, or `None` if it is not a
/// plain net, bit select, part select, constant or concatenation of those.
fn expr_bits(tokens: &[Token<'_>], scope: &Scope) -> Option<Vec<String>> {
    let mut pos = 0;
    let bits = primary(tokens, &mut pos, scope, 0)?;
    (pos == tokens.len()).then_some(bits)
}

fn primary(
    tokens: &[Token<'_>],
    pos: &mut usize,
    scope: &Scope,
    depth: usize,
) -> Option<Vec<String>> {
    if depth > MAX_NESTING {
        return None;
    }
    match &tokens.get(*pos)?.tok() {
        Tok::Ident(name) => {
            *pos += 1;
            if tokens.get(*pos).map(|t| t.tok()) != Some(Tok::Sym('[')) {
                return Some(scope.bits(name));
            }
            let end = matching(tokens, *pos)?;
            let inner = &tokens[*pos + 1..end];
            *pos = end + 1;
            match split_top_level(inner, ':').as_slice() {
                [[index]] => Some(vec![format!("{name}[{}]", number(index)?)]),
                [[msb], [lsb]] => {
                    let (msb, lsb) = (number(msb)?, number(lsb)?);
                    within_width(msb, lsb).then(|| range_bits(name, (msb, lsb)))
                }
                _ => None,
            }
        }
        Tok::Num(text) => {
            *pos += 1;
            constant_bits(text)
        }
        Tok::Sym('{') => {
            *pos += 1;
            // Replication: {N{...}}
            if let (Some(Tok::Num(n)), Some(Tok::Sym('{'))) = (
                tokens.get(*pos).map(|t| t.tok()),
                tokens.get(*pos + 1).map(|t| t.tok()),
            ) {
                let count: usize = n.parse().ok()?;
                *pos += 1;
                let inner = primary(tokens, pos, scope, depth + 1)?;
                if tokens.get(*pos)?.tok() != Tok::Sym('}') {
                    return None;
                }
                *pos += 1;
                let total = inner.len().checked_mul(count)?;
                return (i64::try_from(total).ok()? <= MAX_BUS_WIDTH)
                    .then(|| (0..count).flat_map(|_| inner.iter().cloned()).collect());
            }
            let mut bits = Vec::new();
            loop {
                bits.extend(primary(tokens, pos, scope, depth + 1)?);
                if i64::try_from(bits.len()).ok()? > MAX_BUS_WIDTH {
                    return None;
                }
                match tokens.get(*pos)?.tok() {
                    Tok::Sym(',') => *pos += 1,
                    Tok::Sym('}') => {
                        *pos += 1;
                        return Some(bits);
                    }
                    _ => return None,
                }
            }
        }
        Tok::Sym(_) => None,
    }
}

/// Expands a Verilog number into constant bits, most significant first.
fn constant_bits(text: &str) -> Option<Vec<String>> {
    let text = text.replace('_', "");
    let Some((size, rest)) = text.split_once('\'') else {
        // A plain decimal: as many bits as its value needs.
        let value: u128 = text.parse().ok()?;
        let width = (128 - value.leading_zeros()).max(1) as usize;
        return Some(to_bits(&format!("{value:0width$b}")));
    };
    let mut rest = rest.chars();
    let mut base = rest.next()?.to_ascii_lowercase();
    if base == 's' {
        base = rest.next()?.to_ascii_lowercase();
    }
    let digits: String = rest.collect::<String>().to_ascii_lowercase();
    let binary: String = match base {
        'd' => format!("{:b}", digits.parse::<u128>().ok()?),
        'b' | 'o' | 'h' => {
            let per = match base {
                'b' => 1,
                'o' => 3,
                _ => 4,
            };
            let mut s = String::new();
            for c in digits.chars() {
                match c {
                    'x' | 'z' | '?' => {
                        let c = if c == 'x' { 'x' } else { 'z' };
                        s.extend(std::iter::repeat_n(c, per));
                    }
                    _ => {
                        let v = c.to_digit(1 << per)?;
                        let _ = write!(s, "{v:0per$b}");
                    }
                }
            }
            s
        }
        _ => return None,
    };
    if binary.is_empty() {
        return None;
    }
    let width = if size.is_empty() {
        binary.len()
    } else {
        size.parse::<usize>().ok()?
    };
    if width == 0 || i64::try_from(width).ok()? > MAX_BUS_WIDTH {
        return None;
    }
    let fitted = if binary.len() >= width {
        binary[binary.len() - width..].to_owned()
    } else {
        let top = binary.chars().next().unwrap_or('0');
        let pad = if matches!(top, 'x' | 'z') { top } else { '0' };
        std::iter::repeat_n(pad, width - binary.len())
            .chain(binary.chars())
            .collect()
    };
    Some(to_bits(&fitted))
}

fn to_bits(binary: &str) -> Vec<String> {
    binary.chars().map(|c| format!("1'b{c}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_expand_to_bits() {
        assert_eq!(constant_bits("1'b0").unwrap(), ["1'b0"]);
        assert_eq!(
            constant_bits("4'hA").unwrap(),
            ["1'b1", "1'b0", "1'b1", "1'b0"]
        );
        assert_eq!(constant_bits("3'd5").unwrap(), ["1'b1", "1'b0", "1'b1"]);
        assert_eq!(constant_bits("2'bx").unwrap(), ["1'bx", "1'bx"]);
        assert_eq!(constant_bits("0").unwrap(), ["1'b0"]);
        assert_eq!(constant_bits("6").unwrap(), ["1'b1", "1'b1", "1'b0"]);
        assert!(constant_bits("99999999'b1").is_none());
    }

    #[test]
    fn comments_are_blanked_but_lines_kept() {
        let s = strip_comments("a // x\nb /* y\nz */ c \\esc//aped d");
        assert_eq!(s.lines().count(), 3);
        assert!(s.contains("\\esc//aped"));
        assert!(!s.contains('x') && !s.contains('y'));
    }

    #[test]
    fn ifdef_branches() {
        let s = preprocess("`define A\n`ifdef A\nyes\n`else\nno\n`endif\n`ifdef B\nno2\n`endif");
        assert!(s.contains("yes"));
        assert!(!s.contains("no"));
        assert_eq!(s.matches('\n').count(), 8, "line numbers are kept");
    }
}
