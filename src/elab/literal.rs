use num_bigint::BigInt;

use crate::ast;
use crate::bits::Bits;
use crate::lexer::IntLiteral;
use crate::source::Span;

use super::array::array_constant;
use super::comptime::{Comptime, Names, require};
use super::error::{ElabErrorKind, ElabResult, error};
use super::types::{Ty, integer};
use super::{Lowerer, Value};

/// A register's reset value: the bits of comptime `expr` in `ty`.
pub(super) fn constant(expr: &ast::Expr, ty: Ty, names: Names) -> ElabResult<Bits> {
    if let Some(array) = ty.as_array() {
        return array_constant(expr, array, names);
    }

    comptime_bits(&require(expr, names)?, ty, expr.span)
}

/// The bits of `value` in `ty`, if it is one of `ty`'s values.
pub(super) fn comptime_bits(value: &Comptime, ty: Ty, span: Span) -> ElabResult<Bits> {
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
