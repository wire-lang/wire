use std::fs;

use num_bigint::{BigInt, BigUint, Sign};

use crate::ast::{self, ExprKind, GenericArg, TypeKind};
use crate::bits::Bits;
use crate::ir::{
    self, BinaryOp, Contents, MemoryId, NodeId, NodeKind, ReadDuringWrite, ReadKind, WritePort,
};
use crate::lexer::Symbol;
use crate::source::Span;

use super::array::{Position, length_value};
use super::comptime::{Comptime, Eval, boolean, evaluate, require};
use super::error::{
    ElabError, ElabErrorKind, ElabResult, GenericProblem, InitFileProblem, Limit, MemorySize,
    Unemitted, Valueless, error,
};
use super::literal::memory_words;
use super::types::{Ty, lower_type};
use super::unused::{Reads, SignalKind, allows_unused};
use super::value::{describe, mismatch};
use super::verilog_attribute;
use super::{
    Binding, Lowerer, Value, attribute_argument, attribute_name, attribute_word, check_attributes,
    duplicate,
};

/// A memory of the module being lowered.
pub(super) struct MemorySlot {
    pub(super) memory: ir::Memory,
    /// Its name as written, which messages use.
    pub(super) name: Symbol,
    /// Its type, `[element; depth]`, and where that is written.
    pub(super) ty: Ty,
    pub(super) ty_span: Span,
    pub(super) element: Ty,
    pub(super) kind: ReadKind,
    /// Where `#[verilog]` is, if the memory has attributes, and its name.
    pub(super) verilog: Option<(Span, Span)>,
}

/// The most words a memory holds.
pub(super) const MAX_WORDS: u32 = 1 << 24;

/// The most bits a memory holds, its words times their width.
pub(super) const MAX_BITS: u64 = 1 << 30;

/// The attributes a `mem` statement may have besides `#[name]`.
const MEMORY_ATTRIBUTES: [&str; 4] = ["read", "read_during_write", "init_file", "trace"];

/// The most words of a memory that traces hold without `#[trace]`.
const TRACED_WORDS: u32 = 32;

/// A memory's attributes.
#[derive(Default)]
struct Settings<'s> {
    /// Whether reads are sync, and where that is set.
    sync: Option<(bool, Span)>,
    /// The read-during-write policy, and the attribute's name.
    policy: Option<(ReadDuringWrite, &'s ast::Ident)>,
    /// The `#[init_file]` attribute and its path.
    file: Option<(Symbol, Span)>,
    /// Whether `#[trace]` traces the memory, and where it is.
    trace: Option<(bool, Span)>,
    /// Where `#[name]` is.
    name: Option<Span>,
    /// Where `#[allow(unused)]` is.
    allow: Option<Span>,
    /// Where `#[verilog]` is.
    verilog: Option<Span>,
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
        let (array_ty, domain) = self.domain_type_with(ty, |ty| self.memory_array(name, ty))?;
        let array = array_ty.as_array().expect("a memory's type is an array");
        let (element, depth) = (array.element, array.length);

        let kind = match (settings.sync, settings.policy) {
            (Some((false, _)), Some((_, policy))) => {
                return Err(super::unknown_attribute(policy, policy.span));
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
            (Some(init), None) => memory_words(init, array_ty, self.names())?,
            (None, Some((path, at))) => self.read_init_file(&path, element, depth, at)?,
            (None, None) => Contents::zeros(width, 0),
        };

        let index = self.memories.len();
        self.define(name, Binding::Memory(index))?;
        let reads = Reads::Memory(index);
        self.check_unused(SignalKind::Memory, name, settings.allow.is_some(), reads);
        self.request_pin(&statement.attributes, name)?;
        let pinned = self.take_pin(&name.value, None);
        let attributes = verilog_attribute::read(&statement.attributes, self.names())?;
        let verilog = settings
            .verilog
            .filter(|_| !attributes.is_empty())
            .map(|at| (at, name.span));
        self.memories.push(MemorySlot {
            memory: ir::Memory {
                pinned: pinned.is_some(),
                traced: settings
                    .trace
                    .map_or(depth <= TRACED_WORDS, |(traced, _)| traced),
                name: pinned.unwrap_or_else(|| name.value.clone()),
                domain,
                width,
                depth,
                init: words,
                writes: Vec::new(),
                attributes,
                span: statement.span,
                iteration: self.module.iteration(self.current),
            },
            name: name.value.clone(),
            ty: array_ty,
            ty_span: ty.span,
            element,
            kind,
            verilog,
        });
        Ok(())
    }

    /// `UnemittedAttribute` for each memory with Verilog attributes and
    /// neither write ports nor contents, which the Verilog output does not
    /// declare.
    pub(super) fn unemitted_attributes(&self) -> Vec<ElabError> {
        self.memories
            .iter()
            .filter(|slot| slot.memory.writes.is_empty() && slot.memory.init.is_empty())
            .filter_map(|slot| {
                let (at, name) = slot.verilog?;
                let kind = ElabErrorKind::UnemittedAttribute(Unemitted::Memory(slot.name.clone()));
                Some(error(kind, at).with_label(name, "this memory is never written"))
            })
            .collect()
    }

    /// The array type of memory `name`. Written `[T; N]`, it is bound by
    /// the memory limits rather than the width limit of a type.
    fn memory_array(&self, name: &ast::Ident, ty: &ast::Type) -> ElabResult<Ty> {
        let TypeKind::Array { element, length } = &ty.kind else {
            let lowered = lower_type(ty, self.names())?;
            if lowered.as_array().is_none() {
                return Err(error(
                    ElabErrorKind::InvalidMemoryType {
                        ty: lowered,
                        masked: false,
                    },
                    ty.span,
                ));
            }
            return Ok(lowered);
        };

        let element = lower_type(element, self.names())?;
        let words = length_value(length, self.names())?;
        if words.sign() == Sign::NoSign {
            return Err(error(ElabErrorKind::EmptyArray, ty.span));
        }
        let bits = &words * element.width();
        match u32::try_from(&words) {
            Ok(depth) if depth <= MAX_WORDS && bits <= BigInt::from(MAX_BITS) => {
                Ok(Ty::array(element, depth))
            }
            _ => {
                let limit = Limit::Memory(Box::new(MemorySize {
                    memory: name.value.clone(),
                    words,
                    width: element.width(),
                }));
                Err(error(ElabErrorKind::ElaborationLimit(limit), ty.span))
            }
        }
    }

    /// Reads `#[read]`, `#[read_during_write]`, `#[init_file]`, `#[trace]` and
    /// `#[allow]`, and checks the other attributes. `#[name]` is read when the
    /// memory is declared.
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
            if name.value.as_str() == "allow" {
                if let Some(first) = settings.allow {
                    return Err(duplicate(&name.value, first, attribute.span));
                }
                allows_unused(std::slice::from_ref(attribute))?;
                settings.allow = Some(attribute.span);
                continue;
            }
            if name.value.as_str() == "verilog" {
                if let Some(first) = settings.verilog {
                    return Err(duplicate(&name.value, first, attribute.span));
                }
                settings.verilog = Some(attribute.span);
                continue;
            }
            if !MEMORY_ATTRIBUTES.contains(&name.value.as_str()) {
                check_attributes(std::slice::from_ref(attribute), &[], &[])?;
                continue;
            }

            let first = match name.value.as_str() {
                "read" => settings.sync.map(|(_, at)| at),
                "read_during_write" => settings.policy.map(|(_, policy)| policy.span),
                "trace" => settings.trace.map(|(_, at)| at),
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
                "trace" => {
                    let traced = match attribute.arguments {
                        None => true,
                        Some(_) => {
                            let expr = attribute_argument(attribute, "one `bool`")?;
                            boolean(require(expr, self.names())?, expr)?
                        }
                    };
                    settings.trace = Some((traced, attribute.span));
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
    ) -> ElabResult<Contents> {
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
        let mut words = Contents::zeros(width, depth);
        let mut count = 0;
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
            if count == depth {
                return Err(problem(InitFileProblem::TooManyWords {
                    path: shown,
                    depth,
                }));
            }
            if value.bits() > u64::from(width) {
                return Err(error(ElabErrorKind::ValueOutOfRange { ty: element }, at)
                    .with_label(at, format!("line {} of `{shown}`", index + 1)));
            }
            words.set(count, &Bits::from_bigint(&BigInt::from(value), width));
            count += 1;
        }
        words.truncate(count);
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
        let expected = match (method.as_str(), arguments.len()) {
            ("read", _) => 1,
            (_, found) if found >= 3 => 3,
            _ => 2,
        };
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
    /// level, or on the paths that run it in a `comb` block. A masked write
    /// is one port per element of the word.
    pub(super) fn lower_memory_write(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        let (receiver, method, generic_arguments, arguments) =
            memory_call(expr).expect("checked by `is_memory_write`");
        let memory =
            self.check_memory_call(receiver, method, generic_arguments, arguments, expr.span)?;
        let mask_ty = match arguments.get(2) {
            Some(mask) => Some(self.mask_type(memory, mask.value.span)?),
            None => None,
        };

        let address = self.memory_address(memory, &arguments[0].value)?;
        let element = self.memories[memory].element;
        let data = &arguments[1].value;
        let lowered = self.lower_expr(data, Some(element))?;
        self.expect_type(lowered, element, data.span)?;

        let mask = match mask_ty {
            Some(ty) => {
                let mask = &arguments[2].value;
                let value = self.lower_expr(mask, Some(ty))?;
                self.expect_type(value, ty, mask.span)?;
                Some(value.node)
            }
            None => None,
        };

        if self.comb.is_some() {
            self.comb_write(memory, address, lowered.node, mask, expr.span);
        } else {
            let enable = self.push_const(Bits::from_bool(true), expr.span);
            self.add_write(memory, address, lowered.node, enable, mask, expr.span);
        }
        Ok(())
    }

    /// The type of a mask of `memory`, one `bool` per element of its words,
    /// or `InvalidMemoryType` at `span` if its words are not arrays.
    fn mask_type(&self, memory: usize, span: Span) -> ElabResult<Ty> {
        let slot = &self.memories[memory];
        match slot.element.as_array() {
            Some(array) => Ok(Ty::array(Ty::Bool, array.length)),
            None => Err(error(
                ElabErrorKind::InvalidMemoryType {
                    ty: slot.element,
                    masked: true,
                },
                span,
            )
            .with_label(slot.ty_span, format!("the words of `{}`", slot.name))),
        }
    }

    /// Adds the write ports of a write to `memory`, written at `span`: one
    /// for the whole word, or with `mask` one per element of the word, each
    /// enabled where `enable` and the element's bit of `mask` are 1.
    pub(super) fn add_write(
        &mut self,
        memory: usize,
        address: NodeId,
        data: NodeId,
        enable: NodeId,
        mask: Option<NodeId>,
        span: Span,
    ) {
        let Some(mask) = mask else {
            let port = WritePort {
                address,
                data,
                enable,
                lo: 0,
                span,
            };
            self.memories[memory].memory.writes.push(port);
            return;
        };

        let elements = self.nodes[mask.0 as usize].width;
        let width = self.memories[memory].memory.width / elements;
        let always = self.is_true(enable);
        for index in 0..elements {
            let bit = self.bits_of(mask, index, 1, span);
            let enable = match always {
                true => bit,
                false => self.push(NodeKind::Binary(BinaryOp::And, enable, bit), 1, span),
            };
            let lo = index * width;
            let data = self.bits_of(data, lo, width, span);
            let port = WritePort {
                address,
                data,
                enable,
                lo,
                span,
            };
            self.memories[memory].memory.writes.push(port);
        }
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
