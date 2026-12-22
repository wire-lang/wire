//! Generic parameters: binding an item's arguments, explicit, inferred
//! and default, and the comptime values and types they stand for.

use std::fmt::Write;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind, GenericArg, GenericParam, GenericParamKind, TypeKind};
use crate::ir::DomainId;
use crate::lexer::Symbol;
use crate::source::Span;

use super::aggregate::TypeItems;
use super::comptime::{BODY, Comptime, Names, require_argument, require_value};
use super::domain::{Domains, SYS};
use super::error::{ElabError, ElabErrorKind, ElabResult, GenericProblem, error};
use super::function::resolve_function;
use super::types::{Ty, lower_port_type, lower_type};
use super::value::{self, ConstType, Declared, Function, admit, declared_type, to_constant};
use crate::resolve::{Resolved, Resolver, Target};

/// Mangled arguments longer than this are hashed.
const MAX_MANGLED: usize = 64;

/// Mangled module names longer than this are hashed.
const MAX_MANGLED_NAME: usize = 120;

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
    pub(super) fn written(&self, domains: &Domains) -> String {
        match self {
            Bound::Type(ty) => ty.to_string(),
            Bound::Value(value) => value::written(value, domains),
            Bound::Domain(id) => domains.get(*id).name.to_string(),
            Bound::Inferred => "_".to_owned(),
        }
    }

    /// The bound value in a Verilog name. One longer than `MAX_MANGLED` is
    /// `h` and the hash of its mangled form.
    pub(super) fn mangled(&self, domains: &Domains) -> String {
        let mangled = match self {
            Bound::Value(value) => value::mangled(value, domains),
            Bound::Type(ty) => ty.mangled(),
            Bound::Domain(id) => domains.get(*id).name.to_string(),
            Bound::Inferred => "_".to_owned(),
        };
        match mangled.len() > MAX_MANGLED {
            true => format!("h{:016x}", name_hash(mangled.as_bytes())),
            false => mangled,
        }
    }
}

/// The generic parameters of one instance, in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Params {
    list: Vec<(Symbol, Bound)>,
    /// The default domain bound for an instance of a module whose
    /// signature gives none. `None` when the signature gives one, and when
    /// the bound domain is `Sys`, so such an instance is the one a module
    /// that writes `@Sys` has.
    default: Option<Bound>,
}

/// The parameters of a scope outside any generic item.
pub(super) static NO_PARAMS: Params = Params {
    list: Vec::new(),
    default: None,
};

/// A domain of an instance that its connections determine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Open {
    /// A domain parameter.
    Param(Symbol),
    /// The default domain of a module whose signature gives none.
    Default,
}

impl Params {
    fn get(&self, name: &Symbol) -> Option<&Bound> {
        self.list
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
        self.list.iter().map(|(_, bound)| bound)
    }

    /// The domains still to infer: the domain parameters in declaration
    /// order, then the default domain.
    pub(super) fn inferred(&self) -> impl Iterator<Item = Open> {
        let params = self
            .list
            .iter()
            .filter(|(_, bound)| *bound == Bound::Inferred)
            .map(|(param, _)| Open::Param(param.clone()));
        let default = (self.default == Some(Bound::Inferred)).then_some(Open::Default);
        params.chain(default)
    }

    /// Binds the inferred domain `open` to `domain`.
    pub(super) fn infer(&mut self, open: &Open, domain: DomainId) {
        let param = match open {
            Open::Param(param) => param,
            Open::Default => {
                debug_assert_eq!(self.default, Some(Bound::Inferred));
                self.default = (domain != SYS).then_some(Bound::Domain(domain));
                return;
            }
        };
        let bound = self
            .list
            .iter_mut()
            .find(|(name, _)| name == param)
            .map(|(_, bound)| bound)
            .expect("an inferred parameter is one of the module's");
        debug_assert_eq!(*bound, Bound::Inferred);
        *bound = Bound::Domain(domain);
    }

    /// Leaves the default domain to the instance's connections.
    pub(super) fn infer_default(&mut self) {
        self.default = Some(Bound::Inferred);
    }

    /// Binds the default domain to `domain`.
    pub(super) fn bind_default(&mut self, domain: DomainId) {
        self.default = (domain != SYS).then_some(Bound::Domain(domain));
    }

    /// Whether a default domain is bound or left to inference.
    pub(super) fn has_default(&self) -> bool {
        self.default.is_some()
    }

    /// These parameters without a default domain.
    pub(super) fn without_default(&self) -> Self {
        Self {
            list: self.list.clone(),
            default: None,
        }
    }

    /// The default domain of a module whose signature gives none, once it is bound.
    pub(super) fn default_domain(&self) -> DomainId {
        match self.default {
            Some(Bound::Domain(domain)) => domain,
            _ => SYS,
        }
    }

    /// `Name::<8, u<4>, Board>`, a module or function as it is called. A
    /// bound default domain follows: `Name::<8> @Pixel`.
    pub(super) fn written(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let listed = self.listed(name, "::<", domains);
        match &self.default {
            Some(Bound::Domain(domain)) => {
                Symbol::from(format!("{listed} @{}", domains.get(*domain).name).as_str())
            }
            _ => listed,
        }
    }

    /// `Name<8, u<4>>`, a struct or enum as a type is written.
    pub(super) fn type_name(&self, name: &Symbol, domains: &Domains) -> Symbol {
        self.listed(name, "<", domains)
    }

    /// `Name<8, u<4>>`, an interface as messages name it: without its domain arguments.
    pub(super) fn interface_name(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let arguments: Vec<String> = self
            .list
            .iter()
            .filter(|(_, bound)| !matches!(bound, Bound::Domain(_) | Bound::Inferred))
            .map(|(_, bound)| bound.written(domains))
            .collect();
        match arguments.is_empty() {
            true => name.clone(),
            false => Symbol::from(format!("{name}<{}>", arguments.join(", ")).as_str()),
        }
    }

    /// Domain arguments still to infer are left out at the end and `_` elsewhere.
    fn listed(&self, name: &Symbol, open: &str, domains: &Domains) -> Symbol {
        let known = self
            .list
            .iter()
            .rposition(|(_, bound)| *bound != Bound::Inferred)
            .map_or(0, |last| last + 1);
        if known == 0 {
            return name.clone();
        }
        let arguments: Vec<String> = self.list[..known]
            .iter()
            .map(|(_, bound)| bound.written(domains))
            .collect();
        Symbol::from(format!("{name}{open}{}>", arguments.join(", ")).as_str())
    }

    /// `Name__W_8__T_u4__D_Board`, a module instance's Verilog name. A
    /// bound default domain comes last, as `__domain_Pixel`. One longer
    /// than `MAX_MANGLED_NAME` is `Name__h` and the hash of that name.
    pub(super) fn mangled(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let mut mangled = name.to_string();
        for (param, bound) in &self.list {
            write!(mangled, "__{param}_{}", bound.mangled(domains)).unwrap();
        }
        if let Some(bound) = &self.default {
            write!(mangled, "__domain_{}", bound.mangled(domains)).unwrap();
        }
        if mangled.len() > MAX_MANGLED_NAME {
            mangled = format!("{name}__h{:016x}", name_hash(mangled.as_bytes()));
        }
        Symbol::from(mangled.as_str())
    }

    /// `4Name_8_u4`, a struct or enum's name in a Verilog name.
    pub(super) fn type_mangled(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let mut mangled = format!("{}{name}", name.as_str().len());
        for (_, bound) in &self.list {
            write!(mangled, "_{}", bound.mangled(domains)).unwrap();
        }
        Symbol::from(mangled.as_str())
    }
}

/// The 64-bit FNV-1a hash of `bytes`, passed through MurmurHash3's 64-bit
/// finalizer, so that texts that differ in one byte get unrelated digits.
fn name_hash(bytes: &[u8]) -> u64 {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let hash = (hash ^ (hash >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    let hash = (hash ^ (hash >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    hash ^ (hash >> 33)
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

/// The path of a type-shaped argument that is a qualified path without
/// arguments: `pkg::Board`.
fn qualified_argument(argument: &GenericArg) -> Option<&ast::Path> {
    let GenericArg::Type(ast::Type {
        kind: TypeKind::Path { path, arguments },
        ..
    }) = argument
    else {
        return None;
    };
    (arguments.is_empty() && path.segments.len() > 1).then_some(path)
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
    /// The item's key, which says which file its declared types are written in.
    key: Symbol,
    generics: &'g [GenericParam],
    slots: Vec<Option<Bound>>,
    /// Where `_` was written for each parameter.
    holes: Vec<Option<Span>>,
    /// Where the value of each const parameter bound before `finish` was
    /// written. It is converted to the parameter's type there, once the
    /// parameters before it are bound.
    unchecked: Vec<Option<Span>>,
    /// Whether type arguments, defaults included, may be interfaces.
    interfaces: bool,
}

impl<'g> Partial<'g> {
    /// `item`'s `generics`, bound to the explicit `arguments`, which are
    /// evaluated with the caller's `names`. A `_` leaves its parameter
    /// unbound. A const argument is converted to its parameter's type in `finish`.
    pub(super) fn explicit(
        item: &Symbol,
        key: &Symbol,
        generics: &'g [GenericParam],
        arguments: &[GenericArg],
        caller: Names,
    ) -> ElabResult<Self> {
        Self::explicit_with(item, key, generics, arguments, caller, false)
    }

    /// `explicit` for an interface, whose type arguments may be interfaces.
    /// Its domain parameters stay unbound: their arguments are read where the type is a port's.
    pub(super) fn explicit_interface(
        item: &Symbol,
        key: &Symbol,
        generics: &'g [GenericParam],
        arguments: &[GenericArg],
        caller: Names,
    ) -> ElabResult<Self> {
        let arguments: Vec<GenericArg> = generics
            .iter()
            .zip(arguments)
            .map(|(generic, argument)| match is_domain(generic) {
                true => GenericArg::Infer(argument_span(argument)),
                false => argument.clone(),
            })
            .chain(arguments.iter().skip(generics.len()).cloned())
            .collect();
        Self::explicit_with(item, key, generics, &arguments, caller, true)
    }

    fn explicit_with(
        item: &Symbol,
        key: &Symbol,
        generics: &'g [GenericParam],
        arguments: &[GenericArg],
        caller: Names,
        interfaces: bool,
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
            key: key.clone(),
            generics,
            slots: vec![None; generics.len()],
            holes: vec![None; generics.len()],
            unchecked: vec![None; generics.len()],
            interfaces,
        };
        for (index, (generic, argument)) in generics.iter().zip(arguments).enumerate() {
            if let GenericArg::Infer(span) = argument {
                partial.holes[index] = Some(*span);
                continue;
            }
            let span = argument_span(argument);
            let bound = match &generic.kind {
                GenericParamKind::Const { name, ty, .. } => {
                    let Some(value) = require_argument(argument, caller)? else {
                        return Err(wrong_kind(&name.value, expected_kind(ty), span));
                    };
                    partial.unchecked[index] = Some(span);
                    Bound::Value(value)
                }
                GenericParamKind::Type { name, .. } => {
                    Bound::Type(type_argument(&name.value, argument, caller, interfaces)?)
                }
                GenericParamKind::Domain { name } => {
                    if let Some(path) = qualified_argument(argument) {
                        let domain = match caller.path_item(path)? {
                            Some(item) if item.rest.is_empty() => caller.domains.find(&item.key),
                            _ => None,
                        };
                        let Some(domain) = domain else {
                            return Err(wrong_kind(&name.value, "a domain", span));
                        };
                        partial.slots[index] = Some(Bound::Domain(domain));
                        continue;
                    }
                    let Some(domain) = argument_name(argument) else {
                        return Err(wrong_kind(&name.value, "a domain", span));
                    };
                    if caller.constant(domain)?.is_some() {
                        return Err(wrong_kind(&name.value, "a domain", span));
                    }
                    Bound::Domain(caller.domain(domain)?)
                }
            };
            partial.slots[index] = Some(bound);
        }
        partial.infer_from_explicit(caller)?;
        Ok(partial)
    }

    /// Binds the unbound parameters in the declared types of the const
    /// parameters given explicitly, from the types of their values. A
    /// generic function value with unbound arguments binds nothing.
    fn infer_from_explicit(&mut self, caller: Names) -> ElabResult<()> {
        for index in 0..self.generics.len() {
            let GenericParamKind::Const { ty, .. } = &self.generics[index].kind else {
                continue;
            };
            let (Some(Bound::Value(value)), Some(span)) =
                (&self.slots[index], self.unchecked[index])
            else {
                continue;
            };
            let value = value.clone();
            match &value {
                Comptime::Function(function) => {
                    if function.arguments.iter().any(Option::is_none) {
                        continue;
                    }
                    let (_, signature) = resolve_function(function, None, span, caller)?;
                    let actual = Declared::Comptime(ConstType::Function(signature));
                    self.infer_declared(ty, &actual, span, caller.resolver)?;
                }
                _ => self.infer_comptime(ty, &value, None, span, caller.resolver)?,
            }
        }
        Ok(())
    }

    /// The generic arguments of function value `function`. Generic arguments
    /// written at a call through it are `InvalidGenericArgument`.
    pub(super) fn bound(
        item: &Symbol,
        key: &Symbol,
        generics: &'g [GenericParam],
        function: &Function,
        arguments: &[GenericArg],
    ) -> ElabResult<Self> {
        if let Some(extra) = arguments.first() {
            let problem = GenericProblem::TooMany {
                module: Symbol::from(function.name()),
                count: 0,
            };
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(problem),
                argument_span(extra),
            ));
        }
        Ok(Self {
            item: item.clone(),
            key: key.clone(),
            generics,
            slots: function.arguments.clone(),
            holes: vec![None; generics.len()],
            unchecked: vec![None; generics.len()],
            interfaces: false,
        })
    }

    /// The item's key.
    pub(super) fn key(&self) -> &Symbol {
        &self.key
    }

    /// The arguments bound so far, in parameter order.
    pub(super) fn slots(&self) -> Vec<Option<Bound>> {
        self.slots.clone()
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
    /// so that the type of a value of `declared` can bind it. The arguments
    /// of a type alias bind nothing. `resolver` and `types` say which paths
    /// in `declared` name an alias.
    pub(super) fn binds(
        &self,
        declared: &ast::Type,
        resolver: &Resolver,
        types: &TypeItems,
    ) -> bool {
        match &declared.kind {
            TypeKind::Domain { ty, .. } | TypeKind::Flip(ty) => self.binds(ty, resolver, types),
            TypeKind::Array { element, length } => {
                self.binds(element, resolver, types)
                    || expr_name(length).is_some_and(|name| self.is_open_const(name))
            }
            TypeKind::Tuple(elements) => elements
                .iter()
                .any(|element| self.binds(element, resolver, types)),
            TypeKind::Path { path, arguments } => {
                if arguments.is_empty() {
                    return path.as_single().is_some_and(|name| self.is_open_type(name));
                }
                if self.names_alias(path, resolver, types) {
                    return false;
                }
                arguments.iter().any(|argument| {
                    bare_name(argument).is_some_and(|name| self.is_open_const(name))
                        || matches!(argument, GenericArg::Type(ty) if self.binds(ty, resolver, types))
                })
            }
            _ => false,
        }
    }

    /// Whether `path`, written in the item's file, names a type alias.
    fn names_alias(&self, path: &ast::Path, resolver: &Resolver, types: &TypeItems) -> bool {
        let Some(file) = resolver.file_of_key(&self.key) else {
            return false;
        };
        match resolver.resolve(file, &path.segments) {
            Ok(Some(Resolved {
                target: Target::Item(item),
                rest: [],
            })) => types.is_alias(&resolver.item(item).key),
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
    /// differ, nothing is bound: checking the value reports it. `resolver`
    /// says which items the paths in `declared` name.
    pub(super) fn infer(
        &mut self,
        declared: &ast::Type,
        actual: Ty,
        span: Span,
        resolver: &Resolver,
    ) -> ElabResult<()> {
        match &declared.kind {
            TypeKind::Domain { ty, .. } => self.infer(ty, actual, span, resolver),
            TypeKind::Flip(ty) => self.infer(ty, actual.flip(), span, resolver),
            TypeKind::Array { element, length } => {
                let Some(array) = actual.as_array() else {
                    return Ok(());
                };
                self.infer(element, array.element, span, resolver)?;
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
                        self.infer(element, part.ty, span, resolver)?;
                    }
                }
                Ok(())
            }
            TypeKind::Path { path, arguments } => {
                let name = path.segments.last().expect("a path has a segment");
                if arguments.is_empty() {
                    if path.as_single().is_some() && self.is_open_type(name) {
                        if actual.is_interface() {
                            let kind = ElabErrorKind::NotPackable(Symbol::from(
                                actual.to_string().as_str(),
                            ));
                            return Err(error(kind, span));
                        }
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
                        if !self.names_item(path, &item, resolver) {
                            return Ok(());
                        }
                        for (argument, bound) in arguments.iter().zip(origin.bounds()) {
                            match (argument, bound) {
                                (_, Bound::Value(value)) => {
                                    if let Some(name) = bare_name(argument) {
                                        self.infer_const(name, value.clone(), span)?;
                                    }
                                }
                                (GenericArg::Type(ty), Bound::Type(bound)) => {
                                    self.infer(ty, *bound, span, resolver)?;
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

    /// Whether `path`, written in the item's file, names the item `key`.
    fn names_item(&self, path: &ast::Path, key: &Symbol, resolver: &Resolver) -> bool {
        let Some(file) = resolver.file_of_key(&self.key) else {
            return false;
        };
        match resolver.resolve(file, &path.segments) {
            Ok(Some(Resolved {
                target: Target::Item(item),
                rest: [],
            })) => resolver.item(item).key == *key,
            _ => false,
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

    fn infer_const(&mut self, name: &ast::Ident, value: Comptime, span: Span) -> ElabResult<()> {
        if !self.is_open_const(name) {
            return Ok(());
        }
        let index = self.open(&name.value).expect("an open parameter");
        self.slots[index] = Some(Bound::Value(value));
        self.unchecked[index] = Some(span);
        Ok(())
    }

    /// Binds the unbound parameters in `declared` from `expected`, the type
    /// a function type expects there.
    pub(super) fn infer_declared(
        &mut self,
        declared: &ast::Type,
        expected: &Declared,
        span: Span,
        resolver: &Resolver,
    ) -> ElabResult<()> {
        if let Declared::Comptime(comptime) = expected
            && let Some(ty) = comptime.as_hardware()
        {
            return self.infer(declared, ty, span, resolver);
        }
        match (&declared.kind, expected) {
            (_, Declared::Hardware(ty)) => self.infer(declared, *ty, span, resolver),
            (
                TypeKind::Function { params, returns },
                Declared::Comptime(ConstType::Function(signature)),
            ) if params.len() == signature.params.len() => {
                for (param, actual) in params.iter().zip(&signature.params) {
                    self.infer_declared(param, actual, span, resolver)?;
                }
                if let (Some(returns), Some(actual)) = (returns, &signature.returns) {
                    self.infer_declared(returns, actual, span, resolver)?;
                }
                Ok(())
            }
            (
                TypeKind::Array { element, length },
                Declared::Comptime(ConstType::Array(inner, n)),
            ) => {
                self.infer_length(length, *n as usize, span)?;
                self.infer_declared(
                    element,
                    &Declared::Comptime((**inner).clone()),
                    span,
                    resolver,
                )
            }
            (TypeKind::Tuple(types), Declared::Comptime(ConstType::Tuple(inner)))
                if types.len() == inner.len() =>
            {
                for (element, inner) in types.iter().zip(inner) {
                    self.infer_declared(
                        element,
                        &Declared::Comptime(inner.clone()),
                        span,
                        resolver,
                    )?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Binds the unbound parameters in `declared` from compile-time `value`
    /// at `span`, whose hardware type is `ty` if it names a constant with one.
    /// A comptime array binds an array's length and its elements, a comptime
    /// tuple its elements, a constant of a hardware type its type, and a
    /// comptime `bool` the type `bool`.
    pub(super) fn infer_comptime(
        &mut self,
        declared: &ast::Type,
        value: &Comptime,
        ty: Option<Ty>,
        span: Span,
        resolver: &Resolver,
    ) -> ElabResult<()> {
        if let Some(ty) = ty {
            return self.infer(declared, ty, span, resolver);
        }
        match (&declared.kind, value) {
            (_, Comptime::Constant { ty, .. }) => self.infer(declared, *ty, span, resolver),
            (_, Comptime::Bool(_)) => self.infer(declared, Ty::Bool, span, resolver),
            (TypeKind::Domain { ty, .. }, _) => {
                self.infer_comptime(ty, value, None, span, resolver)
            }
            (TypeKind::Array { element, length }, Comptime::Array(elements)) => {
                self.infer_length(length, elements.len(), span)?;
                for element_value in elements {
                    self.infer_comptime(element, element_value, None, span, resolver)?;
                }
                Ok(())
            }
            (TypeKind::Tuple(types), Comptime::Tuple(elements))
                if types.len() == elements.len() =>
            {
                for (element, element_value) in types.iter().zip(elements) {
                    self.infer_comptime(element, element_value, None, span, resolver)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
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
            if let Some(bound) = slot {
                let bound = match (&generic.kind, bound, self.unchecked[index]) {
                    (GenericParamKind::Const { ty, .. }, Bound::Value(value), Some(span)) => {
                        let declared = declared_type(ty, names).map_err(trace)?;
                        Bound::Value(const_value(&name.value, &declared, value, span, names)?)
                    }
                    (_, bound, _) => bound,
                };
                params.list.push((name.value.clone(), bound));
                continue;
            }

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
                    let declared = declared_type(ty, names).map_err(trace)?;
                    let Some(value) = require_value(default, names).map_err(trace)? else {
                        let expected = expected_kind(ty);
                        return Err(trace(wrong_kind(&name.value, expected, default.span)));
                    };
                    let value = const_value(&name.value, &declared, value, default.span, names);
                    Bound::Value(value.map_err(trace)?)
                }
                GenericParamKind::Type {
                    default: Some(default),
                    ..
                } => {
                    let ty = match self.interfaces {
                        true => lower_port_type(default, names)
                            .and_then(|ty| no_domain_parameters(&name.value, ty, default.span)),
                        false => lower_type(default, names),
                    };
                    Bound::Type(ty.map_err(trace)?)
                }
            };
            params.list.push((name.value.clone(), bound));
        }
        Ok(params)
    }
}

fn is_domain(generic: &GenericParam) -> bool {
    matches!(generic.kind, GenericParamKind::Domain { .. })
}

/// The hardware type `argument` names for type parameter `param`.
/// An interface only if `interfaces` allows one.
pub(super) fn type_argument(
    param: &Symbol,
    argument: &GenericArg,
    caller: Names,
    interfaces: bool,
) -> ElabResult<Ty> {
    let span = argument_span(argument);
    let GenericArg::Type(ty) = argument else {
        return Err(wrong_kind(param, "a type", span));
    };
    if let Some(name) = argument_name(argument)
        && (caller.constant(name)?.is_some() || caller.is_domain(&name.value))
    {
        return Err(wrong_kind(param, "a type", span));
    }
    match interfaces {
        true => no_domain_parameters(param, lower_port_type(ty, caller)?, span),
        false => lower_type(ty, caller),
    }
}

/// `ty`, unless it is an interface with domain parameters: a type argument
/// can't carry domain arguments, as they are not part of the type.
fn no_domain_parameters(param: &Symbol, ty: Ty, span: Span) -> ElabResult<Ty> {
    match ty.as_interface() {
        Some((definition, _)) if definition.domain_params > 0 => Err(wrong_kind(
            param,
            "an interface without domain parameters",
            span,
        )),
        _ => Ok(ty),
    }
}

/// What a const parameter declared with `ty` expects, as `WrongKind` names it.
fn expected_kind(ty: &ast::Type) -> &'static str {
    let TypeKind::Path { path, arguments } = &ty.kind else {
        return "a compile-time value";
    };
    match (
        path.as_single().map(|name| name.value.as_str()),
        arguments.is_empty(),
    ) {
        (Some("uint"), true) => "a `uint`",
        (Some("int"), true) => "an `int`",
        (Some("bool"), true) => "a `bool`",
        _ => "a compile-time value",
    }
}

/// `value`, written at `span`, converted to the type `declared` of const
/// parameter `name`. A constant of a hardware type keeps its type.
fn const_value(
    name: &Symbol,
    declared: &Declared,
    value: Comptime,
    span: Span,
    names: Names,
) -> ElabResult<Comptime> {
    let value = match declared {
        Declared::Comptime(_) => value::normalized(value),
        Declared::Hardware(_) => value,
    };
    match declared {
        Declared::Comptime(kind @ (ConstType::Uint | ConstType::Int | ConstType::Bool)) => {
            let admitted = match (kind, &value) {
                (ConstType::Uint, Comptime::Int(int)) => int.sign() != Sign::Minus,
                (ConstType::Int, Comptime::Int(_)) | (ConstType::Bool, Comptime::Bool(_)) => true,
                _ => false,
            };
            let expected = match kind {
                ConstType::Uint => "a `uint`",
                ConstType::Int => "an `int`",
                _ => "a `bool`",
            };
            match admitted {
                true => Ok(value),
                false => Err(wrong_kind(name, expected, span)),
            }
        }
        Declared::Comptime(kind) => admit(value, kind, Some(name), span, names),
        Declared::Hardware(ty) => to_constant(&value, *ty, span),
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
