use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind, UnaryOperator};
use crate::bits::Bits;
use crate::lexer::IntLiteral;
use crate::source::Span;

use super::array::array_constant;
use super::error::{ElabErrorKind, ElabResult, error, unsupported};
use super::types::{Ty, integer};
use super::{Lowerer, Value};

pub(super) fn constant(expr: &ast::Expr, ty: Ty) -> ElabResult<Bits> {
    if let Some(array) = ty.as_array() {
        return array_constant(expr, array);
    }

    if let ExprKind::Bool(value) = &expr.kind {
        return if ty == Ty::Bool {
            Ok(Bits::from_bool(*value))
        } else {
            Err(error(
                ElabErrorKind::TypeMismatch {
                    expected: ty,
                    actual: Ty::Bool,
                },
                expr.span,
            ))
        };
    }

    let Some((literal, negative)) = integer_literal(expr) else {
        return Err(unsupported("non-literal reset values", expr.span));
    };
    literal_bits(literal, negative, ty, expr.span)
}

pub(super) fn literal_u64(literal: &IntLiteral) -> Option<u64> {
    match literal.value.to_u64_digits().as_slice() {
        [] => Some(0),
        [value] => Some(*value),
        _ => None,
    }
}

pub(super) fn literal_width(literal: &IntLiteral, span: Span) -> ElabResult<u32> {
    literal_u64(literal)
        .and_then(|width| u32::try_from(width).ok())
        .ok_or_else(|| unsupported("this width", span))
}

/// `5` or `-5`.
pub(super) fn integer_literal(expr: &ast::Expr) -> Option<(&IntLiteral, bool)> {
    match &expr.kind {
        ExprKind::Int(literal) => Some((literal, false)),
        ExprKind::Unary {
            operator: UnaryOperator::Negate,
            operand,
        } => match &operand.kind {
            ExprKind::Int(literal) => Some((literal, true)),
            _ => None,
        },
        _ => None,
    }
}

/// The bits of a literal in `ty`, if its value is in range.
fn literal_bits(literal: &IntLiteral, negative: bool, ty: Ty, span: Span) -> ElabResult<Bits> {
    match ty {
        Ty::Bool => return Err(error(ElabErrorKind::IntegerAsBool, span)),
        Ty::Array { .. } => return Err(error(ElabErrorKind::IntegerAsArray, span)),
        _ => {}
    }

    let sign = if negative { Sign::Minus } else { Sign::Plus };
    let value = BigInt::from_biguint(sign, literal.value.clone());
    if !ty.fits(&value) {
        return Err(error(ElabErrorKind::LiteralOutOfRange { ty }, span));
    }
    Ok(Bits::from_bigint(&value, ty.width()))
}

/// Whether `expr` is built only from literals. Until constants exist, every
/// name is hardware, so anything else counts as a hardware condition.
pub(super) fn is_comptime(expr: &ast::Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) => true,
        ExprKind::Parenthesized(inner)
        | ExprKind::Unary { operand: inner, .. }
        | ExprKind::Cast { value: inner, .. } => is_comptime(inner),
        ExprKind::Binary { left, right, .. } => is_comptime(left) && is_comptime(right),
        ExprKind::Index { value, index } => is_comptime(value) && is_comptime(index),
        ExprKind::Slice { value, high, low } => {
            is_comptime(value) && is_comptime(high) && is_comptime(low)
        }
        _ => false,
    }
}

/// A literal index or bound: `3` or `-3`.
pub(super) fn comptime_integer(expr: &ast::Expr) -> Option<i128> {
    let (literal, negative) = integer_literal(expr)?;
    let magnitude = i128::from(literal_u64(literal)?);
    Some(if negative { -magnitude } else { magnitude })
}

impl<'a> Lowerer<'a, '_> {
    pub(super) fn lower_literal(
        &mut self,
        literal: &IntLiteral,
        negative: bool,
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = match expected {
            Some(ty) => ty,
            None if negative => return Err(error(ElabErrorKind::UnsizedLiteral, span)),
            None => match literal.written_width() {
                Some(width) => integer(false, width, span)?,
                None => return Err(error(ElabErrorKind::UnsizedLiteral, span)),
            },
        };
        let bits = literal_bits(literal, negative, ty, span)?;
        Ok(Value {
            node: self.push_const(bits, span),
            ty,
        })
    }
}
