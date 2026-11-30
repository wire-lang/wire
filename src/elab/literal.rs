use num_bigint::BigInt;

use crate::ast::{self, ExprKind};
use crate::bits::Bits;
use crate::lexer::IntLiteral;
use crate::source::Span;

use super::aggregate::{
    Written, settle, struct_inits, struct_named, variant_path, variant_payload,
};
use super::array::array_constant;
use super::comptime::{Comptime, Names, require};
use super::error::{ElabErrorKind, ElabResult, error, unsupported};
use super::types::{Part, Ty, integer};
use super::{Lowerer, Value, single_name};

/// A register's reset value: the bits of comptime `expr` in `ty`.
pub(super) fn constant(expr: &ast::Expr, ty: Ty, names: Names) -> ElabResult<Bits> {
    if let Some(bits) = variant_constant(expr, ty, names)? {
        return Ok(bits);
    }
    if let Some(array) = ty.as_array() {
        return array_constant(expr, array, names);
    }
    if let Some(parts) = ty.parts() {
        return aggregate_constant(expr, ty, &parts, names);
    }

    comptime_bits(&require(expr, names)?, ty, expr.span)
}

/// A tuple or struct literal of compile-time values, first part on top.
fn aggregate_constant(expr: &ast::Expr, ty: Ty, parts: &[Part], names: Names) -> ElabResult<Bits> {
    let values: Vec<&ast::Expr> = match (&expr.kind, ty) {
        (ExprKind::Tuple(elements), Ty::Tuple { .. }) if elements.len() == parts.len() => {
            elements.iter().collect()
        }
        (ExprKind::Struct { path, fields }, Ty::Struct { .. }) => {
            let named = struct_named(single_name(path)?, names.types, names)?;
            let named = settle(named, Some(ty), expr.span, names)?;
            if named != ty {
                return Err(error(
                    ElabErrorKind::TypeMismatch {
                        expected: ty,
                        actual: named,
                    },
                    path.span,
                ));
            }
            struct_inits(parts, ty, fields, expr.span)?
                .into_iter()
                .map(|init| &init.value)
                .collect()
        }
        _ => return Err(unsupported("non-literal reset values", expr.span)),
    };

    let mut bits: Option<Bits> = None;
    for (value, part) in values.into_iter().zip(parts) {
        let piece = constant(value, part.ty, names)?;
        bits = Some(match bits {
            Some(high) => Bits::concat(&high, &piece),
            None => piece,
        });
    }
    Ok(bits.expect("a tuple or struct has parts"))
}

/// The bits of `expr` if it is an enum value `E::V`, `E::V(...)` or
/// `E::V { ... }` of type `ty` with a compile-time payload, or `None` if `expr`
/// is no enum value.
fn variant_constant(expr: &ast::Expr, ty: Ty, names: Names) -> ElabResult<Option<Bits>> {
    let (path, written) = match &expr.kind {
        ExprKind::Path(path) => (path, Written::Unit),
        ExprKind::Call { callee, arguments } => match &callee.kind {
            ExprKind::Path(path) => (path, Written::Tuple(arguments)),
            _ => return Ok(None),
        },
        ExprKind::Struct { path, fields } => (path, Written::Struct(fields)),
        _ => return Ok(None),
    };
    let Some((named, index)) = variant_path(path, names.types, names)? else {
        return Ok(None);
    };
    let named = settle(named, Some(ty), expr.span, names)?;
    if named != ty {
        return Err(error(
            ElabErrorKind::TypeMismatch {
                expected: ty,
                actual: named,
            },
            path.span,
        ));
    }

    let payload = variant_payload(ty, index, written, path, expr.span)?;
    let definition = ty.as_enum().expect("an enum type");
    let mut bits = definition.variants[index].tag.clone();
    for (value, part) in payload.into_iter().zip(definition.parts(index)) {
        bits = Bits::concat(&bits, &constant(value, part.ty, names)?);
    }
    let padding = ty.width() - bits.width();
    if padding > 0 {
        bits = Bits::concat(&bits, &Bits::zero(padding));
    }
    Ok(Some(bits))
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
        (Comptime::Int(_), Ty::Tuple { .. } | Ty::Struct { .. } | Ty::Enum { .. }) => {
            Err(error(ElabErrorKind::IntegerAsAggregate(ty), span))
        }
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
