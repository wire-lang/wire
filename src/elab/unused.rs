use std::collections::{HashMap, HashSet};

use crate::ast;
use crate::ir::{Module, NodeId, NodeKind, ReadKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::error::ElabResult;
use super::extern_module::find;
use super::{attribute_word, invalid_attribute_arguments};

/// A problem that compiling reports but that fails nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub kind: WarningKind,
    pub message: String,
    pub span: Span,
    pub labels: Vec<(Span, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, strum::IntoStaticStr)]
pub enum WarningKind {
    UnusedSignal,
    UnusedAssignment,
    UnreachableArm,
    UnusedImport,
}

/// What an unused declaration is, as its warning names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SignalKind {
    Signal,
    Input,
    Parameter,
    Memory,
    /// An output port of an interface type, by the paths of its input fields.
    Fields(Vec<Symbol>),
}

/// The warning for `name`, declared at `span` as `kind`, that nothing
/// reads, and its message for when it has no effect.
pub(super) fn unused_signal(kind: SignalKind, name: &Symbol, span: Span) -> (Warning, String) {
    let (subject, plural) = match kind {
        SignalKind::Signal => (format!("`{name}`"), false),
        SignalKind::Input => (format!("input `{name}`"), false),
        SignalKind::Parameter => (format!("parameter `{name}`"), false),
        SignalKind::Memory => (format!("memory `{name}`"), false),
        SignalKind::Fields(fields) => {
            let plural = fields.len() > 1;
            let noun = if plural { "fields" } else { "field" };
            (format!("{noun} {} of `{name}`", listed(&fields)), plural)
        }
    };
    let (unread, ineffective) = match plural {
        true => ("are never read", "have no effect"),
        false => ("is never read", "has no effect"),
    };
    let warning = Warning {
        kind: WarningKind::UnusedSignal,
        message: format!("{subject} {unread}"),
        span,
        labels: Vec::new(),
    };
    (warning, format!("{subject} {ineffective}"))
}

/// `names` in backticks, joined with commas and a last `and`.
fn listed(names: &[Symbol]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.concat(),
    }
}

/// The warning for the assignment to `name` at `span`, which the one at
/// `replaced` replaces before anything reads it.
pub(super) fn unused_assignment(name: &Symbol, span: Span, replaced: Span) -> Warning {
    Warning {
        kind: WarningKind::UnusedAssignment,
        message: format!("value assigned to `{name}` is never read"),
        span,
        labels: vec![(replaced, "replaced here before it is read".to_string())],
    }
}

/// What keeps every value from an arm of a `match`, or from an alternative of its pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cover {
    /// The earlier arm or alternative written here matches all it matches.
    By(Span),
    /// The earlier ones match all it matches, but no single one does.
    Together,
    /// Its pattern matches no value.
    Empty,
}

/// The warning for the arm whose pattern is at `span`, or for the
/// `alternative` of a pattern there, which `cover` keeps every value from.
/// Without a cover a value reaches it, and the warning is never reported.
pub(super) fn unreachable_arm(alternative: bool, span: Span, cover: Option<Cover>) -> Warning {
    let message = match (cover, alternative) {
        (None, _) => "",
        (Some(Cover::By(_)), false) => "no value reaches this arm",
        (Some(Cover::By(_)), true) => "no value reaches this alternative",
        (Some(Cover::Together), false) => "earlier arms match every value of this arm",
        (Some(Cover::Together), true) => "earlier patterns match every value of this alternative",
        (Some(Cover::Empty), _) => "this pattern matches no value",
    };
    let labels = match cover {
        Some(Cover::By(at)) => vec![(at, "already matched here".to_string())],
        _ => Vec::new(),
    };
    Warning {
        kind: WarningKind::UnreachableArm,
        message: message.to_string(),
        span,
        labels,
    }
}

/// What tells whether a declaration of a module instance is read.
#[derive(Debug, Clone)]
pub(super) enum Reads {
    /// Read when one of the nodes is.
    Nodes(Vec<NodeId>),
    /// Read when the memory with this index is.
    Memory(usize),
    /// Found while lowering.
    Known(bool),
}

/// What tells whether the candidates of a module instance, or of a
/// function checked without a call, are read.
pub(super) enum Settled<'m> {
    /// It has an error, so they count as read.
    Failed,
    /// The instance lowered to this module, whose `if`s and `match`es
    /// decide on these nodes.
    Module(&'m Module, &'m [(NodeId, Span)]),
    /// The function has no error. Its candidates are all `Reads::Known`.
    Function,
}

#[derive(Debug, Clone)]
struct Candidate {
    warning: Warning,
    /// The message for a signal that only conditions which change nothing read.
    ineffective: Option<String>,
    reads: Reads,
}

/// A warning about something that may be unread, over the instances checked so far.
#[derive(Debug)]
struct Checked {
    warning: Warning,
    ineffective: Option<String>,
    /// Whether some instance reads it.
    read: bool,
    /// The first condition found that would read it, in an `if` or a
    /// `match` whose every path does the same.
    condition: Option<Span>,
}

/// Whether anything reads each declaration and assignment checked, over
/// every module instance and elaboration that checks it.
#[derive(Debug, Default)]
pub struct Usage {
    /// Each warning, in the order first checked.
    checked: Vec<Checked>,
    /// The index in `checked` of each warning, by its kind and span.
    at: HashMap<(WarningKind, Span), usize>,
    /// The candidates of the module instances being lowered, innermost last.
    pending: Vec<Candidate>,
}

impl Usage {
    /// Where the candidates of a module instance about to be lowered start.
    pub(super) fn mark(&self) -> usize {
        self.pending.len()
    }

    /// Checks `warning`'s declaration or assignment in the instance being
    /// lowered. `ineffective` is the message for a signal that only
    /// conditions which change nothing read. One in `std` is not checked.
    pub(super) fn add(&mut self, warning: Warning, ineffective: Option<String>, reads: Reads) {
        if warning.span.source.std_index().is_some() {
            return;
        }
        let candidate = Candidate {
            warning,
            ineffective,
            reads,
        };
        self.pending.push(candidate);
    }

    /// Settles the candidates from `mark` on as `settled` tells.
    pub(super) fn settle(&mut self, mark: usize, settled: Settled) {
        if self.pending.len() <= mark {
            return;
        }
        let failed = matches!(settled, Settled::Failed);
        let walked = match settled {
            Settled::Module(module, decisions) => {
                Some((read_values(module), dead_conditions(module, decisions)))
            }
            Settled::Failed | Settled::Function => None,
        };
        for candidate in self.pending.split_off(mark) {
            let (read, condition) = match (&walked, candidate.reads) {
                _ if failed => (true, None),
                (_, Reads::Known(known)) => (known, None),
                (None, _) => unreachable!("a function has no signals to check"),
                (Some((read, conditions)), Reads::Nodes(ids)) => (
                    ids.iter().any(|id| read.node(*id).is_some()),
                    ids.iter().find_map(|id| conditions.node(*id)),
                ),
                (Some((read, conditions)), Reads::Memory(index)) => {
                    (read.memories[index].is_some(), conditions.memories[index])
                }
            };
            let key = (candidate.warning.kind, candidate.warning.span);
            match self.at.get(&key) {
                Some(&index) => {
                    let checked = &mut self.checked[index];
                    checked.read |= read;
                    checked.condition = checked.condition.or(condition);
                }
                None => {
                    self.at.insert(key, self.checked.len());
                    self.checked.push(Checked {
                        warning: candidate.warning,
                        ineffective: candidate.ineffective,
                        read,
                        condition,
                    });
                }
            }
        }
    }

    /// The warnings about what nothing reads, in the order first checked.
    pub fn warnings(self) -> Vec<Warning> {
        let unread = self.checked.into_iter().filter(|checked| !checked.read);
        unread
            .map(|checked| match (checked.condition, checked.ineffective) {
                (Some(condition), Some(message)) => {
                    let label = "read here, where every path does the same".to_string();
                    Warning {
                        message,
                        labels: vec![(condition, label)],
                        ..checked.warning
                    }
                }
                _ => checked.warning,
            })
            .collect()
    }
}

/// For each node and memory of a module, the first root found that reads it.
struct Marks<T> {
    nodes: Vec<Option<T>>,
    memories: Vec<Option<T>>,
}

impl<T: Copy> Marks<T> {
    fn new(module: &Module) -> Self {
        Self {
            nodes: vec![None; module.nodes.len()],
            memories: vec![None; module.memories.len()],
        }
    }

    fn node(&self, id: NodeId) -> Option<T> {
        self.nodes.get(id.0 as usize).copied().flatten()
    }

    /// Marks with `mark` what `roots` read that nothing has marked yet. A
    /// register that is read also reads its `.next`, a sync read its
    /// address, and a memory the address, data and enable of its write ports.
    fn walk(&mut self, module: &Module, roots: impl IntoIterator<Item = NodeId>, mark: T) {
        let mut stack: Vec<NodeId> = roots.into_iter().collect();
        while let Some(id) = stack.pop() {
            let node = &mut self.nodes[id.0 as usize];
            if node.is_some() {
                continue;
            }
            *node = Some(mark);
            let kind = module.node(id).kind;
            stack.extend(kind.operands());
            match kind {
                NodeKind::Reg { next, .. } => stack.push(next),
                NodeKind::MemRead {
                    memory,
                    address,
                    kind,
                } => {
                    if matches!(kind, ReadKind::Sync(_)) {
                        stack.push(address);
                    }
                    let read = &mut self.memories[memory.0 as usize];
                    if read.is_none() {
                        *read = Some(mark);
                        let ports = &module.memory(memory).writes;
                        stack.extend(
                            ports
                                .iter()
                                .flat_map(|port| [port.address, port.data, port.enable]),
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

/// Which nodes and memories of `module` are read: what an output, an
/// instance input or an assertion reads, and what those read in turn.
fn read_values(module: &Module) -> Marks<()> {
    let mut marks = Marks::new(module);
    let outputs = module.outputs.iter().filter_map(|output| output.driver);
    let inputs = module
        .instances
        .iter()
        .flat_map(|instance| instance.inputs.iter().copied());
    let assertions = module.assertions.iter().flat_map(|assertion| {
        let path = assertion.path.iter().map(|&(node, _)| node);
        std::iter::once(assertion.condition).chain(path)
    });
    marks.walk(module, outputs.chain(inputs).chain(assertions), ());
    marks
}

/// What the conditions, tests and guards in `decisions` read that select
/// nothing in `module`, each marked with the first such condition that
/// reads it. They are those of an `if` or a `match` whose every path does
/// the same.
fn dead_conditions(module: &Module, decisions: &[(NodeId, Span)]) -> Marks<Span> {
    let selects: HashSet<NodeId> = module
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            NodeKind::Mux { select, .. } => Some(select),
            _ => None,
        })
        .collect();
    let mut marks = Marks::new(module);
    let conditions = decisions.iter().filter(|(node, _)| !selects.contains(node));
    for &(node, span) in conditions {
        marks.walk(module, [node], span);
    }
    marks
}

/// Whether `attributes` hold `#[allow(unused)]`, whose argument must be `unused`.
pub(super) fn allows_unused(attributes: &[ast::Attribute]) -> ElabResult<bool> {
    let Some(attribute) = find(attributes, "allow") else {
        return Ok(false);
    };
    let expected = "`unused`";
    let word = attribute_word(attribute, expected)?;
    match word.value.as_str() {
        "unused" => Ok(true),
        _ => Err(invalid_attribute_arguments(attribute, expected)),
    }
}

/// Whether a declaration named `name` is checked: a name that starts with `_` is not.
pub(super) fn checked_name(name: &Symbol) -> bool {
    !name.as_str().starts_with('_')
}
