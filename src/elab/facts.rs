//! What elaboration learns for the language server: the type, width and
//! domain of each name a module declares, of each field it reads and of
//! each built-in method call, the built-in types it lowers, the encoding
//! of each enum variant and the type of each hardware `match`'s scrutinee,
//! in each instance. Recording is off unless `collect` turns it on.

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
    /// For an array, where the struct, enum or interface of its innermost
    /// element is named.
    pub element: Option<Span>,
    /// The built-in methods the value takes, `next` and memory ports included.
    pub methods: &'static [&'static str],
    /// A constant's value, as messages write it.
    pub value: Option<String>,
}

/// A built-in hardware type as one instance lowers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeFact {
    pub instance: Symbol,
    /// `u<8>`
    pub ty: String,
    pub width: u32,
    /// The values from least to greatest, as hover writes them.
    pub range: String,
}

/// A variant of one enum instance and its encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantFact {
    /// The variant as written with its enum and payload types:
    /// `Maybe<u<8>>::Some(u<8>)`.
    pub variant: String,
    /// `1 (0b1)`
    pub tag: String,
    /// `u<1>`
    pub tag_ty: String,
    /// The enum's width.
    pub width: u32,
}

/// The facts of every instance elaborated while recording.
#[derive(Debug, Default)]
pub struct Facts {
    /// By the span of a declared name, of the field name of a read, or of
    /// the name of a built-in method called.
    pub values: HashMap<Span, Vec<Fact>>,
    /// By the span of a built-in type's name.
    pub types: HashMap<Span, Vec<TypeFact>>,
    /// By the span of a variant's name in its declaration.
    pub variants: HashMap<Span, Vec<VariantFact>>,
    /// Where the struct, enum or interface of a hardware `match`'s
    /// scrutinee is named, by the scrutinee's span.
    pub scrutinees: HashMap<Span, Vec<Span>>,
}

thread_local! {
    static FACTS: RefCell<Option<Facts>> = const { RefCell::new(None) };
    /// The struct, enum, alias or interface instance being lowered, which
    /// labels the built-in types recorded in it.
    static ITEM: RefCell<Option<Symbol>> = const { RefCell::new(None) };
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

/// Runs `run`, which lowers the type item instance `name`, with `name`
/// labelling the built-in types recorded.
pub(super) fn in_item<T>(name: &Symbol, run: impl FnOnce() -> T) -> T {
    if !recording() {
        return run();
    }
    let previous = ITEM.replace(Some(name.clone()));
    let result = run();
    ITEM.replace(previous);
    result
}

/// What labels a fact recorded for the code of instance `owner`: the type
/// item instance being lowered, else `owner`.
pub(super) fn label(owner: &Symbol) -> Symbol {
    ITEM.with_borrow(Option::clone)
        .unwrap_or_else(|| owner.clone())
}

/// Adds `fact` at `span`, unless the same fact is there.
pub(super) fn record(span: Span, fact: Fact) {
    add(|facts| &mut facts.values, span, fact);
}

pub(super) fn record_type(span: Span, fact: TypeFact) {
    add(|facts| &mut facts.types, span, fact);
}

pub(super) fn record_variant(span: Span, fact: VariantFact) {
    add(|facts| &mut facts.variants, span, fact);
}

pub(super) fn record_scrutinee(span: Span, item: Span) {
    add(|facts| &mut facts.scrutinees, span, item);
}

fn add<T: PartialEq>(
    map: impl FnOnce(&mut Facts) -> &mut HashMap<Span, Vec<T>>,
    span: Span,
    fact: T,
) {
    FACTS.with_borrow_mut(|facts| {
        if let Some(facts) = facts {
            let at = map(facts).entry(span).or_default();
            if !at.contains(&fact) {
                at.push(fact);
            }
        }
    });
}

/// The values of `ty`, a `bool`, `u`, `s` or `Index`, from least to
/// greatest. Bounds of a type wider than 64 bits are written as powers of two.
pub(super) fn range(ty: Ty) -> String {
    match ty {
        Ty::Bool => "false … true".to_owned(),
        Ty::U(width) if width <= 64 => format!("0 … {}", u64::MAX >> (64 - width)),
        Ty::U(width) => format!("0 … 2^{width} - 1"),
        Ty::S(width) if width <= 64 => {
            let max = i64::MAX >> (64 - width);
            format!("{} … {max}", -max - 1)
        }
        Ty::S(width) => format!("-2^{0} … 2^{0} - 1", width - 1),
        Ty::Index(bound) => format!("0 … {}", bound - 1),
        _ => String::new(),
    }
}

pub const INTEGER: [&str; 13] = [
    "trunc",
    "sign_extend",
    "bits",
    "signed",
    "reinterpret",
    "to_index",
    "sat_add",
    "sat_sub",
    "sat_mul",
    "any",
    "all",
    "parity",
    "reverse",
];
pub const SIGNED: [&str; 9] = [
    "trunc", "bits", "sat_add", "sat_sub", "sat_mul", "any", "all", "parity", "reverse",
];
pub const UNSIGNED_REGISTER: [&str; 14] = [
    "trunc",
    "sign_extend",
    "bits",
    "signed",
    "reinterpret",
    "to_index",
    "sat_add",
    "sat_sub",
    "sat_mul",
    "any",
    "all",
    "parity",
    "reverse",
    "next",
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
