use num_bigint::BigInt;

use crate::ast::{self, ExprKind};
use crate::bits::Bits;
use crate::ir::Contents;
use crate::lexer::IntLiteral;
use crate::source::Span;

use super::aggregate::{
    Written, settle, struct_inits, struct_named, variant_path, variant_payload,
};
use super::array::{array_constant, array_words};
use super::comptime::{Comptime, Names, require};
use super::error::{ElabErrorKind, ElabResult, error};
use super::method;
use super::types::{Part, Ty, integer};
use super::value::{from_bits, natural_type, to_bits};
use super::{Lowerer, Value};

/// The bits of compile-time `expr` converted to `ty`, as a reset value or
/// a typed constant. A literal of an array, tuple, struct or enum takes its
/// parts' types from `ty`, and a built-in method its generic argument.
pub(super) fn constant(expr: &ast::Expr, ty: Ty, names: Names) -> ElabResult<Bits> {
    if let Some((actual, bits)) = method::evaluate(expr, names, Some(ty))? {
        return to_bits(&from_bits(actual, bits), ty, expr.span);
    }
    if let Some(bits) = variant_constant(expr, ty, names)? {
        return Ok(bits);
    }
    match (&expr.kind, ty) {
        (ExprKind::Parenthesized(inner), _) => constant(inner, ty, names),
        (ExprKind::Array(_) | ExprKind::ArrayRepeat { .. }, Ty::Array { .. }) => {
            array_constant(expr, ty.as_array().expect("an array type"), names)
        }
        (ExprKind::Tuple(elements), Ty::Tuple { .. })
            if ty
                .parts()
                .is_some_and(|parts| parts.len() == elements.len()) =>
        {
            aggregate_constant(expr, ty, &ty.parts().expect("a tuple has parts"), names)
        }
        (ExprKind::Struct { .. }, Ty::Struct { .. }) => {
            aggregate_constant(expr, ty, &ty.parts().expect("a struct has parts"), names)
        }
        _ => to_bits(&require(expr, names)?, ty, expr.span),
    }
}

/// The words of `expr`, the contents of a memory of type `ty`. A built-in
/// method takes its generic argument from `ty`.
pub(super) fn memory_words(expr: &ast::Expr, ty: Ty, names: Names) -> ElabResult<Contents> {
    let array = ty.as_array().expect("a memory's type is an array");
    let width = array.element.width();
    if let Some((actual, bits)) = method::evaluate(expr, names, Some(ty))? {
        let bits = to_bits(&from_bits(actual, bits), ty, expr.span)?;
        return Ok(Contents::from_bits(width, bits));
    }
    if let Some(bits) = variant_constant(expr, ty, names)? {
        return Ok(Contents::from_bits(width, bits));
    }
    match &expr.kind {
        ExprKind::Parenthesized(inner) => memory_words(inner, ty, names),
        ExprKind::Array(_) | ExprKind::ArrayRepeat { .. } => array_words(expr, array, names),
        _ => {
            let bits = to_bits(&require(expr, names)?, ty, expr.span)?;
            Ok(Contents::from_bits(width, bits))
        }
    }
}

/// The type of struct literal or enum value `expr` written without an
/// expected type, or `None` if `expr` is neither. A generic one takes its
/// defaults.
pub(super) fn literal_type(expr: &ast::Expr, names: Names) -> ElabResult<Option<Ty>> {
    let path = match &expr.kind {
        ExprKind::Path(path) | ExprKind::Struct { path, .. } => path,
        ExprKind::Call { callee, .. } => match &callee.kind {
            ExprKind::Path(path) => path,
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    if let Some((named, _)) = variant_path(path, names.types, names)? {
        return settle(named, None, expr.span, names).map(Some);
    }
    let ExprKind::Struct { .. } = &expr.kind else {
        return Ok(None);
    };
    let named = struct_named(path, names.types, names)?;
    settle(named, None, expr.span, names).map(Some)
}

/// A tuple or struct literal of compile-time values, first part on top.
fn aggregate_constant(expr: &ast::Expr, ty: Ty, parts: &[Part], names: Names) -> ElabResult<Bits> {
    let values: Vec<&ast::Expr> = match (&expr.kind, ty) {
        (ExprKind::Tuple(elements), Ty::Tuple { .. }) if elements.len() == parts.len() => {
            elements.iter().collect()
        }
        (ExprKind::Struct { path, fields }, Ty::Struct { .. }) => {
            let named = struct_named(path, names.types, names)?;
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
        _ => unreachable!("only a tuple or struct literal is a tuple or struct constant here"),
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

    /// A comptime value as a constant of `expected`. A `bool` or a constant
    /// keeps its own type, and without `expected` a tuple or array takes the
    /// types of its elements.
    pub(super) fn lower_comptime(
        &mut self,
        value: &Comptime,
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = match (value, expected) {
            (Comptime::Bool(_), _) => Ty::Bool,
            (Comptime::Constant { ty, .. }, _) => *ty,
            (_, Some(ty)) => ty,
            (_, None) => match natural_type(value, span)? {
                Some(ty) => ty,
                None => return Err(error(ElabErrorKind::UnsizedValue, span)),
            },
        };
        self.push_comptime(value, ty, span)
    }

    fn push_comptime(&mut self, value: &Comptime, ty: Ty, span: Span) -> ElabResult<Value> {
        let bits = to_bits(value, ty, span)?;
        Ok(Value {
            node: self.push_const(bits, span),
            ty,
        })
    }
}
