//! The netlist model shared by the Verilog and SPICE readers.

/// A set of module (Verilog) or subcircuit (SPICE) definitions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Netlist {
    /// Definitions in file order.
    pub modules: Vec<Module>,
    /// Constructs the reader understood but skipped, such as behavioral
    /// code or expressions in connections. Capped at [`MAX_WARNINGS`].
    pub warnings: Vec<Warning>,
    /// Net names that mean the same wire everywhere in the design, such as
    /// SPICE ground `0` and nets named by `.global`.
    pub globals: Vec<String>,
    /// The files the definitions came from: their names, with as many
    /// folders as it takes to tell them apart. Filled in by
    /// [`read_design`](crate::read_design), and empty for parsed text.
    pub files: Vec<String>,
}

/// The most warnings kept per netlist; later ones are only counted.
pub const MAX_WARNINGS: usize = 100;

impl Netlist {
    /// Looks up a definition by name.
    #[must_use]
    pub fn module(&self, name: &str) -> Option<&Module> {
        self.modules.iter().find(|m| m.name == name)
    }

    /// Adds the definitions and warnings of `other`, for designs split
    /// across files (for example a Verilog top level plus SPICE cells).
    pub fn extend(&mut self, other: Netlist) {
        let before = self.files.len();
        self.files.extend(other.files);
        self.modules.extend(other.modules.into_iter().map(|mut m| {
            m.file = m.file.map(|file| file + before);
            m
        }));
        for g in other.globals {
            if !self.globals.contains(&g) {
                self.globals.push(g);
            }
        }
        for w in other.warnings {
            self.warn(w);
        }
    }

    /// Empties every definition, keeping only its pins. Use this to load a
    /// transistor-level cell library (SPICE/CDL) as plain cell definitions
    /// for a gate-level design: the cells then stay single instances with
    /// known pin names and directions instead of expanding into transistors.
    #[must_use]
    pub fn into_black_boxes(mut self) -> Self {
        for module in &mut self.modules {
            module.instances.clear();
            module.aliases.clear();
        }
        self
    }

    pub(crate) fn warn(&mut self, warning: Warning) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(warning);
        }
    }
}

/// Something the reader skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// 1-based line.
    pub line: usize,
    /// What was skipped and why.
    pub message: String,
}

/// One module or subcircuit: its pins and what is inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// Name, as written.
    pub name: String,
    /// Pins in the order they are declared in the header.
    pub ports: Vec<Port>,
    /// Instances of other modules, cells or devices.
    pub instances: Vec<Instance>,
    /// Pairs of nets joined by a plain `assign a = b;`.
    pub aliases: Vec<(String, String)>,
    /// 1-based line of the definition.
    pub line: usize,
    /// Which of [`Netlist::files`] it is in, if it was read from a file.
    pub file: Option<usize>,
}

impl Module {
    /// Creates an empty module.
    #[must_use]
    pub fn new(name: impl Into<String>, line: usize) -> Self {
        Self {
            name: name.into(),
            ports: Vec::new(),
            instances: Vec::new(),
            aliases: Vec::new(),
            line,
            file: None,
        }
    }

    /// Looks up a pin by name.
    #[must_use]
    pub fn port(&self, name: &str) -> Option<&Port> {
        self.ports.iter().find(|p| p.name == name)
    }
}

/// A module pin. A bus pin has one bit per wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    /// Name, without any bus range.
    pub name: String,
    /// Signal direction, if the file says.
    pub direction: Direction,
    /// Bit names, most significant first: `["a"]` for a single wire,
    /// `["a[3]", "a[2]", "a[1]", "a[0]"]` for `[3:0] a`.
    pub bits: Vec<String>,
}

impl Port {
    /// A single-wire pin.
    #[must_use]
    pub fn scalar(name: impl Into<String>, direction: Direction) -> Self {
        let name = name.into();
        Self {
            bits: vec![name.clone()],
            name,
            direction,
        }
    }
}

/// Which way a signal flows through a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Direction {
    /// Into the module.
    Input,
    /// Out of the module (a driver).
    Output,
    /// Both ways.
    Inout,
    /// Not stated (always the case for plain SPICE).
    #[default]
    Unknown,
}

impl Direction {
    /// Lower-case name, for display.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Inout => "inout",
            Self::Unknown => "unknown",
        }
    }
}

/// One use of a module, cell or device inside a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    /// Instance name, as written.
    pub name: String,
    /// What is instantiated: a module, cell, or device model name.
    pub master: String,
    /// Which nets connect to which pins.
    pub connections: Vec<Connection>,
    /// 1-based line of the instance.
    pub line: usize,
}

/// The nets attached to one pin of an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// Which pin.
    pub pin: Pin,
    /// Net names, one per bit, most significant first. Constants appear as
    /// `1'b0`, `1'b1`, `1'bx` or `1'bz`.
    pub nets: Vec<String>,
}

/// How a connection names its pin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Pin {
    /// By name, as in Verilog `.A(net)` or a SPICE device terminal.
    Named(String),
    /// By position, counting from 0, as in SPICE `X1 a b cell`.
    Position(usize),
}
