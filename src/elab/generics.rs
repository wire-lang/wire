//! Generic parameters: binding a module instance's arguments, and the
//! comptime values they stand for.

use std::fmt::Write;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind, GenericArg, GenericParamKind, TypeKind, UnaryOperator};
use crate::ir::DomainId;
use crate::lexer::Symbol;
use crate::source::Span;

use super::Elaborator;
use super::domain::Domains;
use super::error::{ElabError, ElabErrorKind, ElabResult, GenericProblem, error, unsupported};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Comptime {
    Int(BigInt),
    Bool(bool),
}

/// What a generic parameter is bound to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Bound {
    Value(Comptime),
    Domain(DomainId),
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
        }
    }
}

/// The generic parameters of one module instance, in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Params(Vec<(Symbol, Bound)>);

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
            Bound::Domain(_) => None,
        }
    }

    pub(super) fn domain(&self, name: &Symbol) -> Option<DomainId> {
        match self.get(name)? {
            Bound::Domain(id) => Some(*id),
            Bound::Value(_) => None,
        }
    }

    pub(super) fn contains(&self, name: &Symbol) -> bool {
        self.get(name).is_some()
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

/// The comptime value of `expr`: an integer or bool literal, a const
/// parameter, or the negation of an integer. `None` for anything else.
pub(super) fn comptime(expr: &ast::Expr, params: &Params) -> Option<Comptime> {
    match &expr.kind {
        ExprKind::Int(literal) => Some(Comptime::Int(BigInt::from(literal.value.clone()))),
        ExprKind::Bool(value) => Some(Comptime::Bool(*value)),
        ExprKind::Parenthesized(inner) => comptime(inner, params),
        ExprKind::Unary {
            operator: UnaryOperator::Negate,
            operand,
        } => match comptime(operand, params)? {
            Comptime::Int(value) => Some(Comptime::Int(-value)),
            Comptime::Bool(_) => None,
        },
        ExprKind::Path(path) => params.value(&path.as_single()?.value).cloned(),
        _ => None,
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

/// The names a position that can't be hardware sees.
#[derive(Clone, Copy)]
pub(super) struct Names<'n> {
    pub(super) params: &'n Params,
    pub(super) domains: &'n Domains,
}

impl Names<'_> {
    pub(super) fn is_domain(&self, name: &Symbol) -> bool {
        self.params.domain(name).is_some() || self.domains.find(name).is_some()
    }
}

/// What a position that can't be hardware holds.
pub(super) enum Constant {
    Value(Comptime),
    Domain,
    /// Anything else, such as comptime arithmetic.
    Other,
}

/// `expr` where it can't be hardware, so a bare name is a const parameter or a domain.
pub(super) fn constant_expr(expr: &ast::Expr, names: Names) -> ElabResult<Constant> {
    match &expr.kind {
        ExprKind::Path(path) => match path.as_single() {
            Some(name) => constant_name(name, names),
            None => Ok(Constant::Other),
        },
        ExprKind::Parenthesized(inner) => constant_expr(inner, names),
        ExprKind::Unary {
            operator: UnaryOperator::Negate,
            operand,
        } => match constant_expr(operand, names)? {
            Constant::Value(Comptime::Int(value)) => Ok(Constant::Value(Comptime::Int(-value))),
            _ => Ok(Constant::Other),
        },
        _ => Ok(comptime(expr, names.params).map_or(Constant::Other, Constant::Value)),
    }
}

/// A generic argument, which can't be hardware.
pub(super) fn constant_argument(argument: &GenericArg, names: Names) -> ElabResult<Constant> {
    match argument {
        GenericArg::Const(expr) => constant_expr(expr, names),
        GenericArg::Type(_) => match argument_name(argument) {
            Some(name) => constant_name(name, names),
            None => Ok(Constant::Other),
        },
    }
}

fn constant_name(name: &ast::Ident, names: Names) -> ElabResult<Constant> {
    if let Some(value) = names.params.value(&name.value) {
        return Ok(Constant::Value(value.clone()));
    }

    if names.is_domain(&name.value) {
        return Ok(Constant::Domain);
    }

    Err(error(
        ElabErrorKind::UnknownName(name.value.clone()),
        name.span,
    ))
}

/// The `uint` built-in position `parameter` needs, or `None` for comptime arithmetic.
pub(super) fn uint_value(
    constant: Constant,
    parameter: &str,
    span: Span,
) -> ElabResult<Option<BigInt>> {
    match constant {
        Constant::Value(Comptime::Int(value)) if value.sign() != Sign::Minus => Ok(Some(value)),
        Constant::Other => Ok(None),
        _ => Err(wrong_kind(&Symbol::from(parameter), "a `uint`", span)),
    }
}

pub(super) fn argument_span(argument: &GenericArg) -> Span {
    match argument {
        GenericArg::Const(expr) => expr.span,
        GenericArg::Type(ty) => ty.span,
    }
}

impl Elaborator<'_> {
    /// Binds `item`'s generic parameters to `arguments`, evaluated with the
    /// caller's `params`. Missing trailing arguments take their defaults.
    /// `site` is where the instance is written, or `None` for the top module.
    pub(super) fn bind(
        &self,
        item: &ast::ModuleItem,
        arguments: &[GenericArg],
        caller: &Params,
        site: Option<Span>,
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
                    let (constant, span) = match (argument, default) {
                        (Some(argument), _) => {
                            let names = Names {
                                params: caller,
                                domains: &self.domains,
                            };
                            (constant_argument(argument, names)?, argument_span(argument))
                        }
                        (None, Some(default)) => {
                            let names = Names {
                                params: &params,
                                domains: &self.domains,
                            };
                            (constant_expr(default, names).map_err(trace)?, default.span)
                        }
                        (None, None) => return Err(missing(name, site)),
                    };
                    let value = match constant {
                        Constant::Value(value) => Some(value),
                        Constant::Domain | Constant::Other => None,
                    };
                    let checked = const_value(name, ty, value, span);
                    let value = match argument {
                        Some(_) => checked?,
                        None => checked.map_err(trace)?,
                    };
                    (name, Bound::Value(value))
                }
                GenericParamKind::Domain { name } => {
                    let Some(argument) = argument else {
                        return Err(match site {
                            Some(site) => unsupported("inferring domain parameters", site),
                            None => missing(name, None),
                        });
                    };
                    let span = argument_span(argument);
                    let Some(domain) = argument_name(argument) else {
                        return Err(wrong_kind(&name.value, "a domain", span));
                    };
                    if caller.value(&domain.value).is_some() {
                        return Err(wrong_kind(&name.value, "a domain", span));
                    }
                    (name, Bound::Domain(self.domains.resolve(domain, caller)?))
                }
                GenericParamKind::Type { .. } => {
                    return Err(trace(unsupported("type parameters", generic.span)));
                }
            };
            params.0.push((name.value.clone(), bound));
        }
        Ok(params)
    }
}

#[derive(Clone, Copy)]
enum ConstType {
    Uint,
    Int,
    Bool,
}

fn const_type(ty: &ast::Type) -> ElabResult<ConstType> {
    let name = match &ty.kind {
        TypeKind::Path { path, arguments } if arguments.is_empty() => {
            path.as_single().map(|name| name.value.as_str())
        }
        _ => None,
    };
    match name {
        Some("uint") => Ok(ConstType::Uint),
        Some("int") => Ok(ConstType::Int),
        Some("bool") => Ok(ConstType::Bool),
        _ => Err(unsupported(
            "const parameters other than uint, int and bool",
            ty.span,
        )),
    }
}

/// `value` checked against a const parameter's type.
fn const_value(
    name: &ast::Ident,
    ty: ConstType,
    value: Option<Comptime>,
    span: Span,
) -> ElabResult<Comptime> {
    let (valid, expected) = match ty {
        ConstType::Uint => (
            matches!(&value, Some(Comptime::Int(value)) if value.sign() != Sign::Minus),
            "a `uint`",
        ),
        ConstType::Int => (matches!(value, Some(Comptime::Int(_))), "an `int`"),
        ConstType::Bool => (matches!(value, Some(Comptime::Bool(_))), "a `bool`"),
    };
    match value {
        Some(value) if valid => Ok(value),
        _ => Err(wrong_kind(&name.value, expected, span)),
    }
}

fn missing(name: &ast::Ident, site: Option<Span>) -> ElabError {
    error(
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(name.value.clone())),
        site.unwrap_or(name.span),
    )
}

fn wrong_kind(parameter: &Symbol, expected: &'static str, span: Span) -> ElabError {
    let problem = GenericProblem::WrongKind {
        parameter: parameter.clone(),
        expected,
    };
    error(ElabErrorKind::InvalidGenericArgument(problem), span)
}
