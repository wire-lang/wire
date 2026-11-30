//! Generic parameters: binding a module instance's arguments, and the
//! comptime values they stand for.

use std::fmt::Write;

use num_bigint::Sign;

use crate::ast::{self, GenericArg, GenericParamKind, TypeKind};
use crate::ir::DomainId;
use crate::lexer::Symbol;
use crate::source::Span;

use super::Elaborator;
use super::comptime::{Budget, Comptime, Names, require_argument, require_value};
use super::domain::Domains;
use super::error::{ElabError, ElabErrorKind, ElabResult, GenericProblem, error, unsupported};

/// What a generic parameter is bound to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Bound {
    Value(Comptime),
    Domain(DomainId),
    /// A domain parameter to infer from the instance's connections.
    Inferred,
}

impl Bound {
    /// The bound value as text, with `minus` before a negative number's magnitude.
    fn text(&self, domains: &Domains, minus: &str) -> String {
        match self {
            Bound::Value(Comptime::Int(value)) if value.sign() == Sign::Minus => {
                format!("{minus}{}", value.magnitude())
            }
            Bound::Value(Comptime::Int(value)) => value.to_string(),
            Bound::Value(Comptime::Bool(value)) => value.to_string(),
            Bound::Domain(id) => domains.get(*id).name.to_string(),
            Bound::Inferred => "_".to_owned(),
        }
    }
}

/// The generic parameters of one module instance, in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Params(Vec<(Symbol, Bound)>);

/// The parameters of a scope outside any module.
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
            Bound::Domain(_) | Bound::Inferred => None,
        }
    }

    pub(super) fn domain(&self, name: &Symbol) -> Option<DomainId> {
        match self.get(name)? {
            Bound::Domain(id) => Some(*id),
            Bound::Value(_) | Bound::Inferred => None,
        }
    }

    /// Whether `name` is a domain parameter, bound or inferred.
    pub(super) fn is_domain(&self, name: &Symbol) -> bool {
        matches!(self.get(name), Some(Bound::Domain(_) | Bound::Inferred))
    }

    pub(super) fn contains(&self, name: &Symbol) -> bool {
        self.get(name).is_some()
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

    /// `Name::<8, Board>`, as the instance is written.
    pub(super) fn written(&self, name: &Symbol, domains: &Domains) -> Symbol {
        if self.0.is_empty() {
            return name.clone();
        }
        let arguments: Vec<String> = self
            .0
            .iter()
            .map(|(_, bound)| bound.text(domains, "-"))
            .collect();
        Symbol::from(format!("{name}::<{}>", arguments.join(", ")).as_str())
    }

    /// `Name__W_8__D_Board`, the instance's Verilog name.
    pub(super) fn mangled(&self, name: &Symbol, domains: &Domains) -> Symbol {
        let mut mangled = name.to_string();
        for (param, bound) in &self.0 {
            write!(mangled, "__{param}_{}", bound.text(domains, "n")).unwrap();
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

pub(super) fn argument_span(argument: &GenericArg) -> Span {
    match argument {
        GenericArg::Const(expr) => expr.span,
        GenericArg::Type(ty) => ty.span,
        GenericArg::Infer(span) => *span,
    }
}

impl Elaborator<'_> {
    /// Binds `item`'s generic parameters to `arguments`, evaluated with the
    /// caller's `names`. Missing trailing arguments take their defaults,
    /// which spend the instance's `budget`. A domain parameter left out or
    /// given as `_` is `Bound::Inferred`. `site` is where the instance is
    /// written, or `None` for the top module.
    pub(super) fn bind(
        &self,
        item: &ast::ModuleItem,
        arguments: &[GenericArg],
        caller: Names,
        site: Option<Span>,
        budget: &Budget,
    ) -> ElabResult<Params> {
        let module = &item.signature.name.value;
        let generics = &item.signature.generics;
        if let Some(extra) = arguments.get(generics.len()) {
            let problem = GenericProblem::TooMany {
                module: module.clone(),
                count: generics.len(),
            };
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(problem),
                argument_span(extra),
            ));
        }

        // Errors in the callee's signature are reported with the call site.
        let trace = |failure: ElabError| match site {
            Some(site) => failure.with_label(site, format!("in `{module}`, instantiated here")),
            None => failure,
        };

        let mut params = Params::default();
        for (index, generic) in generics.iter().enumerate() {
            let argument = arguments.get(index);
            let (name, bound) = match &generic.kind {
                GenericParamKind::Const { name, ty, default } => {
                    let ty = const_type(ty).map_err(trace)?;
                    let value = match (argument, default) {
                        (Some(GenericArg::Infer(span)), _) => {
                            return Err(uninferred(&name.value, *span));
                        }
                        (Some(argument), _) => {
                            let value = require_argument(argument, caller)?;
                            const_value(name, ty, value, argument_span(argument))?
                        }
                        (None, Some(default)) => {
                            // Running out of steps here names the instance as written so far.
                            let owner = params.written(module, &self.domains);
                            let names = self.signature_names(&params, budget, &owner);
                            let value = require_value(default, names).map_err(trace)?;
                            const_value(name, ty, value, default.span).map_err(trace)?
                        }
                        (None, None) => return Err(missing(name, site)),
                    };
                    (name, Bound::Value(value))
                }
                GenericParamKind::Domain { name } => match argument {
                    None if site.is_none() => return Err(missing(name, None)),
                    None | Some(GenericArg::Infer(_)) => (name, Bound::Inferred),
                    Some(argument) => {
                        let span = argument_span(argument);
                        let Some(domain) = argument_name(argument) else {
                            return Err(wrong_kind(&name.value, "a domain", span));
                        };
                        if caller.constant(domain)?.is_some() {
                            return Err(wrong_kind(&name.value, "a domain", span));
                        }
                        (
                            name,
                            Bound::Domain(self.domains.resolve(domain, caller.params)?),
                        )
                    }
                },
                GenericParamKind::Type { .. } => {
                    return Err(trace(unsupported("type parameters", generic.span)));
                }
            };
            params.0.push((name.value.clone(), bound));
        }
        Ok(params)
    }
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
    name: &ast::Ident,
    ty: ConstType,
    value: Option<Comptime>,
    span: Span,
) -> ElabResult<Comptime> {
    match value {
        Some(value) if ty.admits(&value) => Ok(value),
        _ => Err(wrong_kind(&name.value, ty.expected(), span)),
    }
}

fn missing(name: &ast::Ident, site: Option<Span>) -> ElabError {
    error(
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(name.value.clone())),
        site.unwrap_or(name.span),
    )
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
