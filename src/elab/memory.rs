use std::fs;

use num_bigint::{BigInt, BigUint};

use crate::ast::{self, ExprKind, GenericArg};
use crate::bits::Bits;
use crate::ir::{
    self, MemoryId, NodeId, NodeKind, ObservedKind, ReadDuringWrite, ReadKind, WritePort,
};
use crate::lexer::Symbol;
use crate::source::Span;

use super::array::Position;
use super::comptime::{Comptime, Eval, evaluate};
use super::error::{
    ElabError, ElabErrorKind, ElabResult, GenericProblem, InitFileProblem, Valueless, error,
};
use super::literal::constant;
use super::types::Ty;
use super::value::{describe, mismatch};
use super::{
    Binding, Lowerer, Value, attribute_argument, attribute_name, attribute_word, check_attributes,
    duplicate,
};

/// A memory of the module being lowered.
pub(super) struct MemorySlot {
    pub(super) memory: ir::Memory,
    /// Its name as written, which messages use.
    pub(super) name: Symbol,
    /// Its type, `[element; depth]`.
    pub(super) ty: Ty,
    pub(super) element: Ty,
    pub(super) kind: ReadKind,
}

/// The attributes a `mem` statement may have besides `#[name]`.
const MEMORY_ATTRIBUTES: [&str; 3] = ["read", "read_during_write", "init_file"];

/// A memory's attributes.
#[derive(Default)]
struct Settings<'s> {
    /// Whether reads are sync, and where that is set.
    sync: Option<(bool, Span)>,
    /// The read-during-write policy, and the attribute's name.
    policy: Option<(ReadDuringWrite, &'s ast::Ident)>,
    /// The `#[init_file]` attribute and its path.
    file: Option<(Symbol, Span)>,
    /// Where `#[name]` is.
    name: Option<Span>,
}

impl<'a> Lowerer<'a, '_> {
    pub(super) fn declare_memory(
        &mut self,
        statement: &ast::Stmt,
        name: &ast::Ident,
        ty: &ast::Type,
        init: Option<&ast::Expr>,
    ) -> ElabResult<()> {
        let settings = self.memory_settings(&statement.attributes)?;
        let (array_ty, domain) = self.domain_type(ty)?;
        let Some(array) = array_ty.as_array() else {
            return Err(error(ElabErrorKind::InvalidMemoryType(array_ty), ty.span));
        };
        let (element, depth) = (array.element, array.length);

        let kind = match (settings.sync, settings.policy) {
            (Some((false, _)), Some((_, policy))) => {
                return Err(error(
                    ElabErrorKind::UnknownName(policy.value.clone()),
                    policy.span,
                ));
            }
            (Some((false, _)), None) => ReadKind::Async,
            (_, policy) => {
                ReadKind::Sync(policy.map_or(ReadDuringWrite::Old, |(policy, _)| policy))
            }
        };

        let width = element.width();
        let words = match (init, settings.file) {
            (Some(_), Some((_, at))) => {
                return Err(error(
                    ElabErrorKind::InvalidInitFile(Box::new(InitFileProblem::Twice)),
                    at,
                ));
            }
            (Some(init), None) => {
                let bits = constant(init, array_ty, self.names())?;
                (0..depth)
                    .map(|word| bits.slice(word * width, width))
                    .collect()
            }
            (None, Some((path, at))) => self.read_init_file(&path, element, depth, at)?,
            (None, None) => Vec::new(),
        };

        let index = self.memories.len();
        self.define(name, Binding::Memory(index))?;
        self.request_pin(&statement.attributes, name)?;
        let pinned = self.take_pin(&name.value, None);
        self.memories.push(MemorySlot {
            memory: ir::Memory {
                pinned: pinned.is_some(),
                name: pinned.unwrap_or_else(|| name.value.clone()),
                domain,
                width,
                depth,
                init: words,
                writes: Vec::new(),
                span: statement.span,
                iteration: self.module.iteration(self.current),
            },
            name: name.value.clone(),
            ty: array_ty,
            element,
            kind,
        });
        Ok(())
    }

    /// Reads `#[read]`, `#[read_during_write]` and `#[init_file]`, and
    /// checks the other attributes. `#[name]` is read when the memory is declared.
    fn memory_settings<'s>(&self, attributes: &'s [ast::Attribute]) -> ElabResult<Settings<'s>> {
        let mut settings = Settings::default();
        for attribute in attributes {
            let name = attribute_name(attribute)?;
            if name.value.as_str() == "name" {
                if let Some(first) = settings.name {
                    return Err(duplicate(&name.value, first, attribute.span));
                }
                settings.name = Some(attribute.span);
                continue;
            }
            if !MEMORY_ATTRIBUTES.contains(&name.value.as_str()) {
                check_attributes(std::slice::from_ref(attribute), &[], &[])?;
                continue;
            }

            let first = match name.value.as_str() {
                "read" => settings.sync.map(|(_, at)| at),
                "read_during_write" => settings.policy.map(|(_, policy)| policy.span),
                _ => settings.file.as_ref().map(|&(_, at)| at),
            };
            if let Some(first) = first {
                return Err(duplicate(&name.value, first, attribute.span));
            }

            match name.value.as_str() {
                "read" => {
                    let kind = attribute_word(attribute, "`sync` or `async`")?;
                    let sync = match kind.value.as_str() {
                        "sync" => true,
                        "async" => false,
                        _ => return Err(unknown(kind)),
                    };
                    settings.sync = Some((sync, attribute.span));
                }
                "read_during_write" => {
                    let policy = attribute_word(attribute, "`old` or `new`")?;
                    let policy_kind = match policy.value.as_str() {
                        "old" => ReadDuringWrite::Old,
                        "new" => ReadDuringWrite::New,
                        _ => return Err(unknown(policy)),
                    };
                    settings.policy = Some((policy_kind, name));
                }
                _ => {
                    let path = self.init_file_path(attribute)?;
                    settings.file = Some((path, attribute.span));
                }
            }
        }
        Ok(settings)
    }

    /// The path `#[init_file]` gives, a comptime string.
    fn init_file_path(&self, attribute: &ast::Attribute) -> ElabResult<Symbol> {
        let expr = attribute_argument(attribute, "one path, a `str`")?;
        let found = match evaluate(expr, self.names())? {
            Eval::Value(Comptime::Str(path)) => return Ok(path),
            Eval::Value(value) => describe(&value),
            Eval::Runtime { .. } => Symbol::from("a hardware value"),
        };
        Err(mismatch(None, Symbol::from("a `str`"), found, expr.span))
    }

    /// The words of `path`, relative to the source's directory, as `element`s.
    fn read_init_file(
        &self,
        path: &Symbol,
        element: Ty,
        depth: u32,
        at: Span,
    ) -> ElabResult<Vec<Bits>> {
        let problem = |problem| error(ElabErrorKind::InvalidInitFile(Box::new(problem)), at);
        let shown = path.to_string();
        let text = fs::read_to_string(
            self.elaborator.program.files[self.file.0 as usize]
                .directory
                .join(path.as_str()),
        )
        .map_err(|failure| {
            problem(InitFileProblem::Unreadable {
                path: shown.clone(),
                reason: failure.to_string(),
            })
        })?;

        let width = element.width();
        let mut words = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.split("//").next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let digits: String = line.chars().filter(|&c| c != '_').collect();
            let value = (line.chars().all(|c| c == '_' || c.is_ascii_hexdigit()))
                .then(|| BigUint::parse_bytes(digits.as_bytes(), 16))
                .flatten()
                .ok_or_else(|| {
                    problem(InitFileProblem::Malformed {
                        path: shown.clone(),
                        line: index + 1,
                    })
                })?;
            if words.len() == depth as usize {
                return Err(problem(InitFileProblem::TooManyWords {
                    path: shown,
                    depth,
                }));
            }
            if value.bits() > u64::from(width) {
                return Err(error(ElabErrorKind::ValueOutOfRange { ty: element }, at)
                    .with_label(at, format!("line {} of `{shown}`", index + 1)));
            }
            words.push(Bits::from_bigint(&BigInt::from(value), width));
        }
        Ok(words)
    }

    /// The memory `expr` names, if it names one.
    pub(super) fn memory_of(&self, expr: &ast::Expr) -> Option<usize> {
        let ExprKind::Path(path) = &expr.kind else {
            return None;
        };
        match self.binding(&path.as_single()?.value) {
            Some(Binding::Memory(index)) => Some(index),
            _ => None,
        }
    }

    /// `NotAValue` for memory `index` read as a value at `span`.
    pub(super) fn memory_value(&self, index: usize, span: Span) -> ElabError {
        error(
            ElabErrorKind::NotAValue {
                name: self.memories[index].name.clone(),
                what: Valueless::Memory,
            },
            span,
        )
    }

    /// `receiver.read(address)` as a value. `write` has none.
    pub(super) fn lower_memory_method(
        &mut self,
        receiver: &ast::Expr,
        (method, method_span): (&Symbol, Span),
        generic_arguments: &[GenericArg],
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<Value> {
        let memory = self.check_memory_call(
            receiver,
            (method, method_span),
            generic_arguments,
            arguments,
            span,
        )?;
        if method.as_str() == "write" {
            return Err(error(
                ElabErrorKind::NotAValue {
                    name: self.memories[memory].name.clone(),
                    what: Valueless::Write,
                },
                span,
            ));
        }

        let address = self.memory_address(memory, &arguments[0].value)?;
        let slot = &self.memories[memory];
        let (element, kind) = (slot.element, slot.kind);
        let read = NodeKind::MemRead {
            memory: MemoryId(memory as u32),
            address,
            kind,
        };
        self.observe(address, ObservedKind::ReadAddress, span);
        Ok(self.push_value(read, element, span))
    }

    /// The memory of `receiver.method(arguments)`, a `read` or `write` call,
    /// after checking its arguments.
    fn check_memory_call(
        &mut self,
        receiver: &ast::Expr,
        (method, method_span): (&Symbol, Span),
        generic_arguments: &[GenericArg],
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<usize> {
        let Some(memory) = self.memory_of(receiver) else {
            // Only memories have these methods.
            self.lower_expr(receiver, None)?;
            return Err(error(
                ElabErrorKind::UnknownName(method.clone()),
                method_span,
            ));
        };

        if let Some(name) = arguments.iter().find_map(|argument| argument.name.as_ref()) {
            return Err(unknown(name));
        }
        if !generic_arguments.is_empty() {
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(GenericProblem::TooMany {
                    module: method.clone(),
                    count: 0,
                }),
                span,
            ));
        }
        let expected = if method.as_str() == "read" { 1 } else { 2 };
        if arguments.len() != expected {
            return Err(error(
                ElabErrorKind::ArgumentCount {
                    callee: method.clone(),
                    expected,
                    found: arguments.len(),
                },
                span,
            ));
        }
        Ok(memory)
    }

    /// Whether `expr` is a call to a memory's `write`.
    pub(super) fn is_memory_write(&self, expr: &ast::Expr) -> bool {
        self.is_memory_call(expr, "write")
    }

    /// Whether `expr` is a `read` call on a memory.
    pub(super) fn is_memory_read(&self, expr: &ast::Expr) -> bool {
        self.is_memory_call(expr, "read")
    }

    fn is_memory_call(&self, expr: &ast::Expr, name: &str) -> bool {
        memory_call(expr).is_some_and(|(receiver, (method, _), _, _)| {
            method.as_str() == name && self.memory_of(receiver).is_some()
        })
    }

    /// A `write` statement: a write port that writes every cycle at module
    /// level, or on the paths that run it in a `comb` block.
    pub(super) fn lower_memory_write(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        let (receiver, method, generic_arguments, arguments) =
            memory_call(expr).expect("checked by `is_memory_write`");
        let memory =
            self.check_memory_call(receiver, method, generic_arguments, arguments, expr.span)?;

        let address = self.memory_address(memory, &arguments[0].value)?;
        let element = self.memories[memory].element;
        let data = &arguments[1].value;
        let lowered = self.lower_expr(data, Some(element))?;
        self.expect_type(lowered, element, data.span)?;

        if self.comb.is_some() {
            self.comb_write(memory, address, lowered.node, expr.span);
        } else {
            let enable = self.push_const(Bits::from_bool(true), expr.span);
            self.add_write(memory, address, lowered.node, enable, expr.span);
        }
        Ok(())
    }

    /// Adds a write port to `memory`, written at `span`.
    pub(super) fn add_write(
        &mut self,
        memory: usize,
        address: NodeId,
        data: NodeId,
        enable: NodeId,
        span: Span,
    ) {
        let port = WritePort {
            address,
            data,
            enable,
            span,
        };
        self.memories[memory].memory.writes.push(port);
    }

    /// The address of memory `memory` that `address` gives, at the memory's address width.
    fn memory_address(&mut self, memory: usize, address: &ast::Expr) -> ElabResult<NodeId> {
        let slot = &self.memories[memory];
        let (depth, ty, width) = (slot.memory.depth, slot.ty, slot.memory.address_width());
        Ok(match self.position(depth, ty, address)? {
            Position::Fixed(index) => {
                self.push_const(Bits::from_u64(u64::from(index), width), address.span)
            }
            Position::Dynamic(value) if value.ty.width() < width => {
                self.extend(value, width, address.span)
            }
            Position::Dynamic(value) => value.node,
        })
    }
}

/// The receiver, method, generic arguments and arguments of `receiver.method(arguments)`.
type MethodCall<'e> = (
    &'e ast::Expr,
    (&'e Symbol, Span),
    &'e [GenericArg],
    &'e [ast::Argument],
);

fn memory_call(expr: &ast::Expr) -> Option<MethodCall<'_>> {
    let ExprKind::Call { callee, arguments } = &expr.kind else {
        return None;
    };
    let (target, generic_arguments): (&ast::Expr, &[GenericArg]) = match &callee.kind {
        ExprKind::Generic { target, arguments } => (target, arguments),
        _ => (callee, &[]),
    };
    let ExprKind::Field {
        value: receiver,
        field,
    } = &target.kind
    else {
        return None;
    };
    let ast::FieldName::Named(method) = &field.value else {
        return None;
    };
    Some((receiver, (method, field.span), generic_arguments, arguments))
}

fn unknown(name: &ast::Ident) -> ElabError {
    error(ElabErrorKind::UnknownName(name.value.clone()), name.span)
}
