//! Built-in methods in compile-time positions, run on constants with the
//! results the hardware gives.

use num_bigint::BigInt;

use crate::ast::{self, ExprKind};
use crate::bits::Bits;
use crate::lexer::Symbol;
use crate::source::Span;

use super::aggregate::enum_path;
use super::comptime::{Comptime, Names, typed_argument};
use super::error::{ElabErrorKind, ElabResult, error};
use super::expr::{
    check_method_arguments, from_bits_argument, from_bits_path, from_bits_type, method_width,
    no_generic_arguments, reinterpret_type, value_method_arity,
};
use super::function::split_callee;
use super::types::{Ty, integer};
use super::value::{Invalid, natural_type, to_bits, valid_bits};

/// A constant: its type and bits.
type Typed = (Ty, Bits);

/// The constant built-in method call `expr` gives, or `None` if `expr`
/// calls no built-in method on a value. `expected` is the hardware type of
/// the position, which a left-out generic argument is inferred from.
pub(super) fn evaluate(
    expr: &ast::Expr,
    names: Names,
    expected: Option<Ty>,
) -> ElabResult<Option<Typed>> {
    let ExprKind::Call { callee, arguments } = &expr.kind else {
        return Ok(None);
    };
    let (target, generic_arguments) = split_callee(callee);
    let span = expr.span;

    if let ExprKind::Path(path) = &target.kind {
        if let Some((named, variant)) = enum_path(path, names.types, names)?
            && named.variant_index(&variant.value).is_some()
        {
            return Ok(None);
        }
        let Some(ty) = from_bits_path(target, names)? else {
            return Ok(None);
        };
        let ty = from_bits_type(ty, names)?;
        let argument = from_bits_argument(generic_arguments, arguments, span)?;
        return reinterpret(ty, argument, span, names).map(Some);
    }

    let ExprKind::Field {
        value: receiver,
        field,
    } = &target.kind
    else {
        return Ok(None);
    };
    let ast::FieldName::Named(method) = &field.value else {
        return Ok(None);
    };
    if value_method_arity(method.as_str()).is_none() {
        return Ok(None);
    }
    check_method_arguments(method, arguments, span)?;

    let result = match method.as_str() {
        "trunc" => {
            let width = method_width(method, generic_arguments, expected, names, span)?;
            let (ty, bits) = operand(receiver, None, names)?;
            let invalid = || error(ElabErrorKind::InvalidTruncation { from: ty, width }, span);
            let (signed, from) = integer_parts(ty, span).map_err(|_| invalid())?;
            if !(1..=from).contains(&width) {
                return Err(invalid());
            }
            (integer(signed, width, span)?, bits.slice(0, width))
        }
        "sign_extend" => {
            let width = method_width(method, generic_arguments, expected, names, span)?;
            let (ty, bits) = operand(receiver, None, names)?;
            let from = unsigned_width(ty, span)?;
            if width < from {
                let kind = ElabErrorKind::InvalidExtension { from: ty, width };
                return Err(error(kind, span));
            }
            (integer(false, width, span)?, bits.extend(width, true))
        }
        "reinterpret" => {
            let ty = reinterpret_type(generic_arguments, expected, names, span)?;
            reinterpret(ty, receiver, span, names)?
        }
        "to_index" => {
            let bound = method_width(method, generic_arguments, expected, names, span)?;
            if bound < 2 {
                return Err(error(ElabErrorKind::InvalidIndexBound(bound), span));
            }
            let ty = Ty::Index(bound);
            let (from, bits) = operand(receiver, None, names)?;
            unsigned_width(from, span)?;
            let value = bits.to_bigint(false);
            if value >= BigInt::from(bound) {
                return Err(error(ElabErrorKind::ValueOutOfRange { ty }, span)
                    .with_label(receiver.span, format!("this is {value}")));
            }
            (ty, Bits::from_bigint(&value, ty.width()))
        }
        _ if !generic_arguments.is_empty() => return Err(no_generic_arguments(method, span)),
        "bits" => {
            let (ty, bits) = operand(receiver, None, names)?;
            (Ty::U(ty.width()), bits)
        }
        "signed" => {
            let (ty, bits) = operand(receiver, None, names)?;
            (Ty::S(unsigned_width(ty, span)?), bits)
        }
        "any" | "all" | "parity" => {
            let (ty, bits) = operand(receiver, None, names)?;
            let (_, width) = integer_parts(ty, span)?;
            let ones = bits.count_ones();
            let value = match method.as_str() {
                "any" => ones > 0,
                "all" => ones == width,
                _ => ones % 2 == 1,
            };
            (Ty::Bool, Bits::from_bool(value))
        }
        "reverse" => {
            let (ty, bits) = operand(receiver, None, names)?;
            integer_parts(ty, span)?;
            (ty, bits.reverse())
        }
        _ => saturating(method, receiver, &arguments[0].value, span, names)?,
    };
    Ok(Some(result))
}

/// `x.sat_add(y)`, `x.sat_sub(y)` or `x.sat_mul(y)`: the exact result,
/// clamped to the bounds of the type.
fn saturating(
    method: &Symbol,
    receiver: &ast::Expr,
    argument: &ast::Expr,
    span: Span,
    names: Names,
) -> ElabResult<Typed> {
    // A comptime integer takes the type of the other operand.
    let left = typed(receiver, names)?;
    let ((ty, left), (right_ty, right)) = match left.1 {
        None => {
            let right = operand(argument, None, names)?;
            (settle(receiver, left, Some(right.0))?, right)
        }
        Some(ty) => {
            let left = settle(receiver, left, None)?;
            (left, operand(argument, Some(ty), names)?)
        }
    };
    let (signed, width) = integer_parts(ty, span)?;
    if right_ty != ty {
        let kind = ElabErrorKind::TypeMismatch {
            expected: ty,
            actual: right_ty,
        };
        return Err(error(kind, span));
    }

    let (a, b) = (left.to_bigint(signed), right.to_bigint(signed));
    let exact = match method.as_str() {
        "sat_add" => a + b,
        "sat_sub" => a - b,
        _ => a * b,
    };
    let (min, max) = if signed {
        let half = BigInt::from(1) << (width - 1);
        (-half.clone(), half - 1)
    } else {
        (BigInt::ZERO, (BigInt::from(1) << width) - 1)
    };
    let clamped = exact.clamp(min, max);
    Ok((ty, Bits::from_bigint(&clamped, width)))
}

/// `bits` as a `ty`. A result that would hold poison is `ValueOutOfRange`.
fn reinterpret(ty: Ty, bits: &ast::Expr, span: Span, names: Names) -> ElabResult<Typed> {
    let layout = Ty::U(ty.width());
    let (actual, value) = operand(bits, Some(layout), names)?;
    if let Ty::U(width) = actual
        && width != ty.width()
    {
        let kind = ElabErrorKind::WidthMismatch {
            expected: ty.width(),
            actual: width,
            ty: Some(ty),
        };
        return Err(error(kind, span));
    }
    if actual != layout {
        let kind = ElabErrorKind::TypeMismatch {
            expected: layout,
            actual,
        };
        return Err(error(kind, bits.span));
    }
    match valid_bits(ty, &value) {
        Ok(valid) => Ok((ty, valid)),
        Err(invalid) => {
            let label = match invalid {
                Invalid::Tag(part) => format!("this is no variant's tag of `{part}`"),
                Invalid::Index { bound, value } => {
                    format!("this holds {value} in an `Index<{bound}>`")
                }
            };
            Err(error(ElabErrorKind::ValueOutOfRange { ty }, span).with_label(bits.span, label))
        }
    }
}

/// `expr`, a receiver or argument, as a constant, settled as `settle` does.
fn operand(expr: &ast::Expr, expected: Option<Ty>, names: Names) -> ElabResult<Typed> {
    settle(expr, typed(expr, names)?, expected)
}

/// `expr`, whose value and own type `typed` gives, as a constant: without
/// a type of its own, of type `expected`, else of the written width of a
/// binary, octal or hex literal.
fn settle(
    expr: &ast::Expr,
    (value, own): (Comptime, Option<Ty>),
    expected: Option<Ty>,
) -> ElabResult<Typed> {
    if let ExprKind::Parenthesized(inner) = &expr.kind {
        return settle(inner, (value, own), expected);
    }
    let written = match &expr.kind {
        ExprKind::Int(literal) => literal.written_width().map(Ty::U),
        _ => None,
    };
    let ty = own
        .or(expected)
        .or(written)
        .ok_or_else(|| error(ElabErrorKind::UnsizedValue, expr.span))?;
    Ok((ty, to_bits(&value, ty, expr.span)?))
}

/// `expr`'s value and its type, if it has one of its own: a constant of a
/// hardware type or a part of one, a `bool`, or the result of a built-in
/// method.
fn typed(expr: &ast::Expr, names: Names) -> ElabResult<(Comptime, Option<Ty>)> {
    if let ExprKind::Parenthesized(inner) = &expr.kind {
        return typed(inner, names);
    }
    if let Some((ty, bits)) = evaluate(expr, names, None)? {
        return Ok((Comptime::Constant { ty, bits }, Some(ty)));
    }
    let (value, ty) = typed_argument(expr, names)?;
    let ty = match ty {
        Some(ty) => Some(ty),
        None => natural_type(&value, expr.span)?,
    };
    Ok((value, ty))
}

/// An integer's signedness and width.
fn integer_parts(ty: Ty, span: Span) -> ElabResult<(bool, u32)> {
    match ty {
        Ty::U(width) => Ok((false, width)),
        Ty::S(width) => Ok((true, width)),
        other => Err(error(ElabErrorKind::NotInteger(other), span)),
    }
}

/// The width of `ty`, which must be a `u`.
fn unsigned_width(ty: Ty, span: Span) -> ElabResult<u32> {
    match ty {
        Ty::U(width) => Ok(width),
        Ty::S(width) => Err(error(
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(width),
                actual: ty,
            },
            span,
        )),
        other => Err(error(ElabErrorKind::NotInteger(other), span)),
    }
}
