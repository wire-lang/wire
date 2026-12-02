//! What elaboration learns for the language server: the type, width and
//! domain of each name a module declares and of each field it reads, in
//! each instance. Recording is off unless `collect` turns it on.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::lexer::Symbol;
use crate::source::Span;

use super::types::Ty;

/// A declared name's or a field read's value in one instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// The instance as messages name it: `Delay::<8>`.
    pub instance: Symbol,
    /// The type as messages write it, or the module of an instance.
    pub ty: String,
    /// `None` for an interface, a memory or an instance.
    pub width: Option<u32>,
    pub domain: Option<Symbol>,
    /// Where the struct, enum, interface or module whose fields or ports
    /// the value has is named.
    pub item: Option<Span>,
    /// The built-in methods the value takes, `next` and memory ports included.
    pub methods: &'static [&'static str],
    /// A constant's value, as messages write it.
    pub value: Option<String>,
}

/// The facts of every instance elaborated while recording.
#[derive(Debug, Default)]
pub struct Facts {
    /// By the span of a declared name, or of the field name of a read.
    pub values: HashMap<Span, Vec<Fact>>,
}

thread_local! {
    static FACTS: RefCell<Option<Facts>> = const { RefCell::new(None) };
}

/// Runs `run` with recording on, and returns its result and the facts.
pub fn collect<T>(run: impl FnOnce() -> T) -> (T, Facts) {
    let previous = FACTS.replace(Some(Facts::default()));
    let result = run();
    let facts = FACTS.replace(previous).unwrap_or_default();
    (result, facts)
}

pub(super) fn recording() -> bool {
    FACTS.with_borrow(Option::is_some)
}

/// Adds `fact` at `span`, unless the same fact is there.
pub(super) fn record(span: Span, fact: Fact) {
    FACTS.with_borrow_mut(|facts| {
        if let Some(facts) = facts {
            let at = facts.values.entry(span).or_default();
            if !at.contains(&fact) {
                at.push(fact);
            }
        }
    });
}

pub const INTEGER: [&str; 10] = [
    "trunc", "bits", "to_index", "sat_add", "sat_sub", "sat_mul", "any", "all", "parity", "reverse",
];
pub const SIGNED: [&str; 9] = [
    "trunc", "bits", "sat_add", "sat_sub", "sat_mul", "any", "all", "parity", "reverse",
];
pub const UNSIGNED_REGISTER: [&str; 11] = [
    "trunc", "bits", "to_index", "sat_add", "sat_sub", "sat_mul", "any", "all", "parity",
    "reverse", "next",
];
pub const SIGNED_REGISTER: [&str; 10] = [
    "trunc", "bits", "sat_add", "sat_sub", "sat_mul", "any", "all", "parity", "reverse", "next",
];
pub const MEMORY: [&str; 2] = ["read", "write"];

/// The built-in methods a value of type `ty` takes, with `next` for a register.
pub(super) fn methods(ty: Ty, register: bool) -> &'static [&'static str] {
    match (ty, register) {
        (Ty::U(_), false) => &INTEGER,
        (Ty::U(_), true) => &UNSIGNED_REGISTER,
        (Ty::S(_), false) => &SIGNED,
        (Ty::S(_), true) => &SIGNED_REGISTER,
        (Ty::Interface { .. }, _) => &[],
        (_, false) => &["bits"],
        (_, true) => &["bits", "next"],
    }
}
