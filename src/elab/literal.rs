use num_bigint::BigInt;

use crate::ast::{self, ExprKind};
use crate::bits::Bits;
use crate::lexer::IntLiteral;
use crate::source::Span;

use super::array::array_constant;
use super::error::{ElabErrorKind, ElabResult, error, unsupported};
use super::generics::{Comptime, Names, Params, comptime};
use super::types::{Ty, integer};
use super::{Lowerer, Value};

/// A register's reset value: the bits of comptime `expr` in `ty`.
pub(super) fn constant(expr: &ast::Expr, ty: Ty, names: Names) -> ElabResult<Bits> {
    if let Some(array) = ty.as_array() {
        return array_constant(expr, array, names);
    }

    match comptime(expr, names.params) {
        Some(value) => comptime_bits(&value, ty, expr.span),
        None => Err(unsupported("non-constant reset values", expr.span)),
    }
}

/// The bits of `value` in `ty`, if it is one of `ty`'s values.
fn comptime_bits(value: &Comptime, ty: Ty, span: Span) -> ElabResult<Bits> {
    match (value, ty) {
        (Comptime::Bool(value), Ty::Bool) => Ok(Bits::from_bool(*value)),
        (Comptime::Bool(_), _) => Err(error(
            ElabErrorKind::TypeMismatch {
                expected: ty,
                actual: Ty::Bool,
            },
            span,
        )),
        (Comptime::Int(_), Ty::Bool) => Err(error(ElabErrorKind::IntegerAsBool, span)),
        (Comptime::Int(_), Ty::Array { .. }) => Err(error(ElabErrorKind::IntegerAsArray, span)),
        (Comptime::Int(value), _) if ty.fits(value) => Ok(Bits::from_bigint(value, ty.width())),
        (Comptime::Int(_), _) => Err(error(ElabErrorKind::ValueOutOfRange { ty }, span)),
    }
}

/// Whether `expr` is built only from literals and const parameters.
pub(super) fn is_comptime(expr: &ast::Expr, params: &Params) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) => true,
        ExprKind::Path(path) => path
            .as_single()
            .is_some_and(|name| params.value(&name.value).is_some()),
        ExprKind::Parenthesized(inner)
        | ExprKind::Unary { operand: inner, .. }
        | ExprKind::Cast { value: inner, .. } => is_comptime(inner, params),
        ExprKind::Binary { left, right, .. } => {
            is_comptime(left, params) && is_comptime(right, params)
        }
        ExprKind::Index { value, index } => {
            is_comptime(value, params) && is_comptime(index, params)
        }
        ExprKind::Slice { value, high, low } => {
            is_comptime(value, params) && is_comptime(high, params) && is_comptime(low, params)
        }
        _ => false,
    }
}

/// A comptime index or bound: `3`, `-3` or a const parameter.
pub(super) fn comptime_integer(expr: &ast::Expr, params: &Params) -> Option<i128> {
    match comptime(expr, params)? {
        Comptime::Int(value) => i128::try_from(&value).ok(),
        Comptime::Bool(_) => None,
    }
}

impl Lowerer<'_, '_> {
    /// A literal as a constant of `expected`, else of its written width:
    /// `0b1010` is `u<4>`.
    pub(super) fn lower_literal(
        &mut self,
        literal: &IntLiteral,
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = match expected {
            Some(ty) => ty,
            None => match literal.written_width() {
                Some(width) => integer(false, width, span)?,
                None => return Err(error(ElabErrorKind::UnsizedValue, span)),
            },
        };
        let value = Comptime::Int(BigInt::from(literal.value.clone()));
        self.push_comptime(&value, ty, span)
    }

    /// A comptime value as a constant of `expected`.
    pub(super) fn lower_comptime(
        &mut self,
        value: &Comptime,
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = match (value, expected) {
            (Comptime::Bool(_), _) => Ty::Bool,
            (Comptime::Int(_), Some(ty)) => ty,
            (Comptime::Int(_), None) => return Err(error(ElabErrorKind::UnsizedValue, span)),
        };
        self.push_comptime(value, ty, span)
    }

    fn push_comptime(&mut self, value: &Comptime, ty: Ty, span: Span) -> ElabResult<Value> {
        let bits = comptime_bits(value, ty, span)?;
        Ok(Value {
            node: self.push_const(bits, span),
            ty,
        })
    }
}
