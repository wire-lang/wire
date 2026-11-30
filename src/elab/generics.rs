//! Generic parameters: binding an item's arguments, explicit, inferred
//! and default, and the comptime values and types they stand for.

use std::fmt::Write;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind, GenericArg, GenericParam, GenericParamKind, TypeKind};
use crate::ir::DomainId;
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{BODY, Comptime, Names, require_argument, require_value};
use super::domain::Domains;
use super::error::{ElabError, ElabErrorKind, ElabResult, GenericProblem, error, unsupported};
use super::types::{Ty, lower_type};

/// What a generic parameter is bound to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Bound {
    Value(Comptime),
    Type(Ty),
    Domain(DomainId),
    /// A domain parameter to infer from the instance's connections.
    Inferred,
}

impl Bound {
    /// The bound value as messages write it.
    fn written(&self, domains: &Domains) -> String {
        match self {
            Bound::Type(ty) => ty.to_string(),
            _ => self.mangled(domains, "-"),
        }
    }

    /// The bound value in a Verilog name, with `minus` before a negative number's magnitude.
    fn mangled(&self, domains: &Domains, minus: &str) -> String {
        match self {
            Bound::Value(Comptime::Int(value)) if value.sign() == Sign::Minus => {
                format!("{minus}{}", value.magnitude())
            }
            Bound::Value(Comptime::Int(value)) => value.to_string(),
            Bound::Value(Comptime::Bool(value)) => value.to_string(),
            Bound::Type(ty) => ty.mangled(),
            Bound::Domain(id) => domains.get(*id).name.to_string(),
            Bound::Inferred => "_".to_owned(),
        }
    }
}

/// The generic parameters of one instance, in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Params(Vec<(Symbol, Bound)>);

/// The parameters of a scope outside any generic item.
pub(super) static NO_PARAMS: Params = Params(Vec::new());

impl Params {
    fn get(&self, name: &Symbol) -> Option<&Bound> {
        self.0
            .iter()
            .find(|(param, _)| param == name)
            .map(|(_, bound)| bound)
    }

    pub(super) fn value(&self, name: &Symbol) -> Option<&Comptime> {
        match self.get(name)? {
            Bound::Value(value) => Some(value),
            _ => None,
        }
    }

    /// The type that type parameter `name` stands for.
    pub(super) fn ty(&self, name: &Symbol) -> Option<Ty> {
        match self.get(name)? {
            Bound::Type(ty) => Some(*ty),
            _ => None,
        }
    }

    pub(super) fn domain(&self, name: &Symbol) -> Option<DomainId> {
        match self.get(name)? {
            Bound::Domain(id) => Some(*id),
            _ => None,
        }
    }

    /// Whether `name` is a domain parameter, bound or inferred.
    pub(super) fn is_domain(&self, name: &Symbol) -> bool {
        matches!(self.get(name), Some(Bound::Domain(_) | Bound::Inferred))
    }

    pub(super) fn contains(&self, name: &Symbol) -> bool {
        self.get(name).is_some()
    }

    /// The bound values in declaration order.
    pub(super) fn bounds(&self) -> impl Iterator<Item = &Bound> {
        self.0.iter().map(|(_, bound)| bound)
    }

    /// The domain parameters still to infer, in declaration order.
    pub(super) fn inferred(&self) -> impl Iterator<Item = &Symbol> {
        self.0
            .iter()
            .filter(|(_, bound)| *bound == Bound::Inferred)
            .map(|(param, _)| param)
    }

    /// Binds inferred domain parameter `param` to `domain`.
    pub(super) fn infer(&mut self, param: &Symbol, domain: DomainId) {
        let bound = self
            .0
            .iter_mut()
            .find(|(name, _)| name == param)
            .map(|(_, bound)| bound)
            .expect("an inferred parameter is one of the module's");
        debug_assert_eq!(*bound, Bound::Inferred);
        *bound = Bound::Domain(domain);
    }

    /// `Name::<8, u<4>, Board>`, a module or function as it is called.
    pub(super) fn written(&self, name: &Symbol, domains: &Domains) -> Symbol {
        self.listed(name, "::<", domains)
    }

    /// `Name<8, u<4>>`, a struct or enum as a type is written.
    pub(super) fn type_name(&self, name: &Symbol, domains: &Domains) -> Symbol {
        self.listed(name, "<", domains)
    }

    fn listed(&self, name: &Symbol, open: &str, domains: &Domains) -> Symbol {
        if self.0.is_empty() {
            return name.clone();
        }
        let arguments: Vec<String> = self
            .0
            .iter()
            .map(|(_, bound)| bound.written(domains))
            .collect();
        Symbol::from(format!("{name}{open}{}>", arguments.join(", ")).as_str())
    }

    /// `Name__W_8__T_u4__D_Board`, a module instance's Verilog name.
    pub(super) fn mangled(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let mut mangled = name.to_string();
        for (param, bound) in &self.0 {
            write!(mangled, "__{param}_{}", bound.mangled(domains, "n")).unwrap();
        }
        Symbol::from(mangled.as_str())
    }

    /// `4Name_8_u4`, a struct or enum's name in a Verilog name.
    pub(super) fn type_mangled(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let mut mangled = format!("{}{name}", name.as_str().len());
        for (_, bound) in &self.0 {
            write!(mangled, "_{}", bound.mangled(domains, "n")).unwrap();
        }
        Symbol::from(mangled.as_str())
    }
}

/// The name a type-shaped argument consists of: `W` in `u<W>`.
pub(super) fn argument_name(argument: &GenericArg) -> Option<&ast::Ident> {
    let GenericArg::Type(ast::Type {
        kind: TypeKind::Path { path, arguments },
        ..
    }) = argument
    else {
        return None;
    };
    if !arguments.is_empty() {
        return None;
    }
    path.as_single()
}

/// The name an argument consists of, written as a type or as an expression.
fn bare_name(argument: &GenericArg) -> Option<&ast::Ident> {
    match argument {
        GenericArg::Const(expr) => expr_name(expr),
        _ => argument_name(argument),
    }
}

fn expr_name(expr: &ast::Expr) -> Option<&ast::Ident> {
    match &expr.kind {
        ExprKind::Path(path) => path.as_single(),
        _ => None,
    }
}

pub(super) fn argument_span(argument: &GenericArg) -> Span {
    match argument {
        GenericArg::Const(expr) => expr.span,
        GenericArg::Type(ty) => ty.span,
        GenericArg::Infer(span) => *span,
    }
}

/// What a parameter nothing determines is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unbound {
    /// `Missing`: a type written without arguments, or the top module.
    Missing,
    /// `Uninferred`: a call, giving arguments with `::<...>`.
    Call,
    /// `Uninferred`: a struct literal or enum value, given a type by its context.
    Value,
}

/// The generic arguments of one use of an item, while they are being
/// bound: explicit ones first, then inferred ones, then defaults.
pub(super) struct Partial<'g> {
    /// The item's name.
    item: Symbol,
    generics: &'g [GenericParam],
    slots: Vec<Option<Bound>>,
    /// Where `_` was written for each parameter.
    holes: Vec<Option<Span>>,
}

impl<'g> Partial<'g> {
    /// `item`'s `generics`, bound to the explicit `arguments`, which are
    /// evaluated with the caller's `names`. A `_` leaves its parameter
    /// unbound. `trace` labels errors in the item's own signature.
    pub(super) fn explicit(
        item: &Symbol,
        generics: &'g [GenericParam],
        arguments: &[GenericArg],
        caller: Names,
        trace: &dyn Fn(ElabError) -> ElabError,
    ) -> ElabResult<Self> {
        if let Some(extra) = arguments.get(generics.len()) {
            let problem = GenericProblem::TooMany {
                module: item.clone(),
                count: generics.len(),
            };
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(problem),
                argument_span(extra),
            ));
        }

        let mut partial = Self {
            item: item.clone(),
            generics,
            slots: vec![None; generics.len()],
            holes: vec![None; generics.len()],
        };
        for (index, (generic, argument)) in generics.iter().zip(arguments).enumerate() {
            if let GenericArg::Infer(span) = argument {
                partial.holes[index] = Some(*span);
                continue;
            }
            let span = argument_span(argument);
            let bound = match &generic.kind {
                GenericParamKind::Const { name, ty, .. } => {
                    let ty = const_type(ty).map_err(trace)?;
                    let value = require_argument(argument, caller)?;
                    Bound::Value(const_value(&name.value, ty, value, span)?)
                }
                GenericParamKind::Type { name, .. } => {
                    Bound::Type(type_argument(&name.value, argument, caller)?)
                }
                GenericParamKind::Domain { name } => {
                    let Some(domain) = argument_name(argument) else {
                        return Err(wrong_kind(&name.value, "a domain", span));
                    };
                    if caller.constant(domain)?.is_some() {
                        return Err(wrong_kind(&name.value, "a domain", span));
                    }
                    Bound::Domain(caller.domains.resolve(domain, caller.params)?)
                }
            };
            partial.slots[index] = Some(bound);
        }
        Ok(partial)
    }

    /// Whether a type or const parameter is still unbound.
    pub(super) fn is_open(&self) -> bool {
        self.generics
            .iter()
            .zip(&self.slots)
            .any(|(generic, slot)| slot.is_none() && !is_domain(generic))
    }

    /// The first type or const parameter still unbound.
    pub(super) fn first_open(&self) -> Option<Symbol> {
        self.generics
            .iter()
            .zip(&self.slots)
            .find(|(generic, slot)| slot.is_none() && !is_domain(generic))
            .map(|(generic, _)| generic.name().value.clone())
    }

    /// The unbound type or const parameter `name`, by index.
    fn open(&self, name: &Symbol) -> Option<usize> {
        self.generics
            .iter()
            .position(|generic| generic.name().value == *name && !is_domain(generic))
            .filter(|&index| self.slots[index].is_none())
    }

    /// Whether an unbound parameter stands alone somewhere in `declared`,
    /// so that the type of a value of `declared` can bind it.
    pub(super) fn binds(&self, declared: &ast::Type) -> bool {
        match &declared.kind {
            TypeKind::Domain { ty, .. } => self.binds(ty),
            TypeKind::Array { element, length } => {
                self.binds(element)
                    || expr_name(length).is_some_and(|name| self.is_open_const(name))
            }
            TypeKind::Tuple(elements) => elements.iter().any(|element| self.binds(element)),
            TypeKind::Path { path, arguments } => {
                let Some(name) = path.as_single() else {
                    return false;
                };
                if arguments.is_empty() {
                    return self.is_open_type(name);
                }
                arguments.iter().any(|argument| {
                    bare_name(argument).is_some_and(|name| self.is_open_const(name))
                        || matches!(argument, GenericArg::Type(ty) if self.binds(ty))
                })
            }
            _ => false,
        }
    }

    fn is_open_type(&self, name: &ast::Ident) -> bool {
        self.open(&name.value)
            .is_some_and(|index| matches!(self.generics[index].kind, GenericParamKind::Type { .. }))
    }

    fn is_open_const(&self, name: &ast::Ident) -> bool {
        self.open(&name.value).is_some_and(|index| {
            matches!(self.generics[index].kind, GenericParamKind::Const { .. })
        })
    }

    /// Binds the unbound parameters standing alone in `declared` from
    /// `actual`, the type of a value written at `span`. Where the shapes
    /// differ, nothing is bound: checking the value reports it.
    pub(super) fn infer(&mut self, declared: &ast::Type, actual: Ty, span: Span) -> ElabResult<()> {
        match &declared.kind {
            TypeKind::Domain { ty, .. } => self.infer(ty, actual, span),
            TypeKind::Array { element, length } => {
                let Some(array) = actual.as_array() else {
                    return Ok(());
                };
                self.infer(element, array.element, span)?;
                match expr_name(length) {
                    Some(name) => self.infer_value(name, BigInt::from(array.length), span),
                    None => Ok(()),
                }
            }
            TypeKind::Tuple(elements) => {
                let Some(parts) = actual
                    .parts()
                    .filter(|_| matches!(actual, Ty::Tuple { .. }))
                else {
                    return Ok(());
                };
                if parts.len() == elements.len() {
                    for (element, part) in elements.iter().zip(parts) {
                        self.infer(element, part.ty, span)?;
                    }
                }
                Ok(())
            }
            TypeKind::Path { path, arguments } => {
                let Some(name) = path.as_single() else {
                    return Ok(());
                };
                if arguments.is_empty() {
                    if self.is_open_type(name) {
                        let index = self.open(&name.value).expect("an open parameter");
                        self.slots[index] = Some(Bound::Type(actual));
                    }
                    return Ok(());
                }
                match (name.value.as_str(), arguments.as_slice(), actual) {
                    ("u", [argument], Ty::U(width))
                    | ("s", [argument], Ty::S(width))
                    | ("Index", [argument], Ty::Index(width)) => match bare_name(argument) {
                        Some(name) => self.infer_value(name, BigInt::from(width), span),
                        None => Ok(()),
                    },
                    _ => {
                        let Some((item, origin)) = actual.origin() else {
                            return Ok(());
                        };
                        if item != name.value {
                            return Ok(());
                        }
                        for (argument, bound) in arguments.iter().zip(origin.bounds()) {
                            match (argument, bound) {
                                (_, Bound::Value(Comptime::Int(value))) => {
                                    if let Some(name) = bare_name(argument) {
                                        self.infer_value(name, value.clone(), span)?;
                                    }
                                }
                                (_, Bound::Value(Comptime::Bool(value))) => {
                                    if let Some(name) = bare_name(argument) {
                                        self.infer_bool(name, *value, span)?;
                                    }
                                }
                                (GenericArg::Type(ty), Bound::Type(bound)) => {
                                    self.infer(ty, *bound, span)?;
                                }
                                _ => {}
                            }
                        }
                        Ok(())
                    }
                }
            }
            _ => Ok(()),
        }
    }

    /// Binds the length of an array type declared with `length` to the
    /// length of an array literal at `span`, if it is an unbound const parameter.
    pub(super) fn infer_length(
        &mut self,
        length: &ast::Expr,
        actual: usize,
        span: Span,
    ) -> ElabResult<()> {
        match expr_name(length) {
            Some(name) => self.infer_value(name, BigInt::from(actual), span),
            None => Ok(()),
        }
    }

    /// Binds const parameter `name` to `value`, if it is unbound.
    fn infer_value(&mut self, name: &ast::Ident, value: BigInt, span: Span) -> ElabResult<()> {
        self.infer_const(name, Comptime::Int(value), span)
    }

    fn infer_bool(&mut self, name: &ast::Ident, value: bool, span: Span) -> ElabResult<()> {
        self.infer_const(name, Comptime::Bool(value), span)
    }

    fn infer_const(&mut self, name: &ast::Ident, value: Comptime, span: Span) -> ElabResult<()> {
        if !self.is_open_const(name) {
            return Ok(());
        }
        let index = self.open(&name.value).expect("an open parameter");
        let GenericParamKind::Const { ty, .. } = &self.generics[index].kind else {
            unreachable!("a const parameter");
        };
        let kind = const_type(ty)?;
        self.slots[index] = Some(Bound::Value(const_value(
            &name.value,
            kind,
            Some(value),
            span,
        )?));
        Ok(())
    }

    /// Binds each unbound parameter to its argument in `params`, those of
    /// another instance of the same item.
    pub(super) fn infer_all(&mut self, params: &Params) {
        for ((slot, generic), bound) in self
            .slots
            .iter_mut()
            .zip(self.generics)
            .zip(params.bounds())
        {
            if slot.is_none() && !is_domain(generic) {
                *slot = Some(bound.clone());
            }
        }
    }

    /// The bound parameters. Each unbound one takes its default, evaluated
    /// with the parameters before it and the file's items in `base`. A
    /// domain parameter stays to be inferred, except for the top module,
    /// which `site` is `None` for. Errors in defaults are labelled by
    /// `trace`, and when `instance` is set, their steps count for the
    /// instance as written so far.
    pub(super) fn finish(
        self,
        site: Option<Span>,
        unbound: Unbound,
        instance: bool,
        base: Names,
        trace: &dyn Fn(ElabError) -> ElabError,
    ) -> ElabResult<Params> {
        let mut params = Params::default();
        for (index, (generic, slot)) in self.generics.iter().zip(self.slots).enumerate() {
            let name = generic.name();
            if let Some(bound) = slot {
                params.0.push((name.value.clone(), bound));
                continue;
            }

            let owner = match instance {
                true => params.written(&self.item, base.domains),
                false => base.owner.clone(),
            };
            let names = Names {
                params: &params,
                module: None,
                comb: None,
                scope: BODY,
                locals: &[],
                block: None,
                owner: &owner,
                ..base
            };
            let missing = || match (self.holes[index], unbound) {
                (Some(hole), _) => uninferred(&name.value, hole),
                (None, Unbound::Missing) => error(
                    ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(
                        name.value.clone(),
                    )),
                    site.unwrap_or(name.span),
                ),
                (None, Unbound::Call) => uninferred(&name.value, site.expect("a call has a site")),
                (None, Unbound::Value) => error(
                    ElabErrorKind::InvalidGenericArgument(GenericProblem::UninferredType {
                        parameter: name.value.clone(),
                        item: self.item.clone(),
                    }),
                    site.expect("a value has a site"),
                ),
            };
            let bound = match &generic.kind {
                GenericParamKind::Domain { .. } if site.is_none() => return Err(missing()),
                GenericParamKind::Domain { .. } => Bound::Inferred,
                GenericParamKind::Const { default: None, .. }
                | GenericParamKind::Type { default: None, .. } => return Err(missing()),
                GenericParamKind::Const {
                    ty,
                    default: Some(default),
                    ..
                } => {
                    let kind = const_type(ty).map_err(trace)?;
                    let value = require_value(default, names).map_err(trace)?;
                    Bound::Value(
                        const_value(&name.value, kind, value, default.span).map_err(trace)?,
                    )
                }
                GenericParamKind::Type {
                    default: Some(default),
                    ..
                } => Bound::Type(lower_type(default, names).map_err(trace)?),
            };
            params.0.push((name.value.clone(), bound));
        }
        Ok(params)
    }
}

fn is_domain(generic: &GenericParam) -> bool {
    matches!(generic.kind, GenericParamKind::Domain { .. })
}

/// The hardware type `argument` names for type parameter `param`.
fn type_argument(param: &Symbol, argument: &GenericArg, caller: Names) -> ElabResult<Ty> {
    let span = argument_span(argument);
    let GenericArg::Type(ty) = argument else {
        return Err(wrong_kind(param, "a type", span));
    };
    if let Some(name) = argument_name(argument)
        && (caller.constant(name)?.is_some() || caller.is_domain(&name.value))
    {
        return Err(wrong_kind(param, "a type", span));
    }
    lower_type(ty, caller)
}

/// A const parameter's or `const` item's comptime type.
#[derive(Clone, Copy)]
pub(super) enum ConstType {
    Uint,
    Int,
    Bool,
}

impl ConstType {
    /// The comptime type `ty` names, if it names one.
    pub(super) fn of(ty: &ast::Type) -> Option<Self> {
        let TypeKind::Path { path, arguments } = &ty.kind else {
            return None;
        };
        if !arguments.is_empty() {
            return None;
        }
        match path.as_single()?.value.as_str() {
            "uint" => Some(Self::Uint),
            "int" => Some(Self::Int),
            "bool" => Some(Self::Bool),
            _ => None,
        }
    }

    pub(super) fn admits(self, value: &Comptime) -> bool {
        match (self, value) {
            (Self::Uint, Comptime::Int(value)) => value.sign() != Sign::Minus,
            (Self::Int, Comptime::Int(_)) | (Self::Bool, Comptime::Bool(_)) => true,
            _ => false,
        }
    }

    pub(super) fn expected(self) -> &'static str {
        match self {
            Self::Uint => "a `uint`",
            Self::Int => "an `int`",
            Self::Bool => "a `bool`",
        }
    }
}

fn const_type(ty: &ast::Type) -> ElabResult<ConstType> {
    ConstType::of(ty)
        .ok_or_else(|| unsupported("const parameters other than uint, int and bool", ty.span))
}

/// `value` checked against a const parameter's type.
fn const_value(
    name: &Symbol,
    ty: ConstType,
    value: Option<Comptime>,
    span: Span,
) -> ElabResult<Comptime> {
    match value {
        Some(value) if ty.admits(&value) => Ok(value),
        _ => Err(wrong_kind(name, ty.expected(), span)),
    }
}

/// `InvalidDomainParameter` for a `domain` parameter among `generics` of
/// an item other than a module.
pub(super) fn check_no_domains(generics: &[GenericParam]) -> ElabResult<()> {
    match generics.iter().find(|generic| is_domain(generic)) {
        Some(generic) => Err(error(ElabErrorKind::InvalidDomainParameter, generic.span)),
        None => Ok(()),
    }
}

pub(super) fn uninferred(parameter: &Symbol, span: Span) -> ElabError {
    let problem = GenericProblem::Uninferred(parameter.clone());
    error(ElabErrorKind::InvalidGenericArgument(problem), span)
}

pub(super) fn wrong_kind(parameter: &Symbol, expected: &'static str, span: Span) -> ElabError {
    let problem = GenericProblem::WrongKind {
        parameter: parameter.clone(),
        expected,
    };
    error(ElabErrorKind::InvalidGenericArgument(problem), span)
}
