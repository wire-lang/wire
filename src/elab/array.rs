use num_bigint::{BigInt, Sign};

use crate::ast::{self, ExprKind};
use crate::bits::Bits;
use crate::ir::{BinaryOp, Contents, NodeId, NodeKind, ShiftKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{Comptime, Eval, Names, evaluate, require_value};
use super::error::{ElabErrorKind, ElabResult, error, unsupported};
use super::expr::bit_width;
use super::generics::wrong_kind;
use super::literal::constant;
use super::types::{Array, Ty, array_type};
use super::{Lowerer, Value};

/// Where an index points.
#[derive(Debug, Clone, Copy)]
pub(super) enum Position {
    /// Known at compile time.
    Fixed(u32),
    /// Computed in hardware.
    Dynamic(Value),
}

/// An array reset value: `[a, b, ...]` or `[v; N]` of constants.
pub(super) fn array_constant(expr: &ast::Expr, array: Array, names: Names) -> ElabResult<Bits> {
    Ok(array_words(expr, array, names)?.into_bits())
}

/// The elements of `[a, b, ...]` or `[v; N]` of constants, as words.
pub(super) fn array_words(expr: &ast::Expr, array: Array, names: Names) -> ElabResult<Contents> {
    let mismatch = |length: usize| {
        error(
            ElabErrorKind::TypeMismatch {
                expected: Ty::array(array.element, array.length),
                actual: Ty::array(array.element, length as u32),
            },
            expr.span,
        )
    };

    let mut words = Contents::zeros(array.element.width(), array.length);
    match &expr.kind {
        ExprKind::Array(elements) => {
            if elements.len() != array.length as usize {
                return Err(mismatch(elements.len()));
            }
            for (index, element) in elements.iter().enumerate() {
                words.set(index as u32, &constant(element, array.element, names)?);
            }
        }
        ExprKind::ArrayRepeat { value, length } => {
            let count = array_length(length, names)?;
            if count != array.length {
                return Err(mismatch(count as usize));
            }
            let word = constant(value, array.element, names)?;
            for index in 0..count {
                words.set(index, &word);
            }
        }
        _ => unreachable!("only an array literal is an array constant here"),
    }
    Ok(words)
}

pub(super) fn array_length(length: &ast::Expr, names: Names) -> ElabResult<u32> {
    let value = length_value(length, names)?;
    u32::try_from(&value).map_err(|_| unsupported("this array length", length.span))
}

/// The value of array length `length`, a compile-time `uint`.
pub(super) fn length_value(length: &ast::Expr, names: Names) -> ElabResult<BigInt> {
    match require_value(length, names)? {
        Some(Comptime::Int(value)) if value.sign() != Sign::Minus => Ok(value),
        _ => Err(wrong_kind(&Symbol::from("length"), "a `uint`", length.span)),
    }
}

/// The element type an array literal should have.
fn expected_element(expected: Option<Ty>) -> Option<Ty> {
    Some(expected?.as_array()?.element)
}

impl<'a> Lowerer<'a, '_> {
    /// `[a, b, c]`
    pub(super) fn lower_array(
        &mut self,
        span: Span,
        elements: &[ast::Expr],
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let Some((first, rest)) = elements.split_first() else {
            return Err(error(ElabErrorKind::EmptyArray, span));
        };
        let first = self.lower_expr(first, expected_element(expected))?;
        let ty = array_type(first.ty, elements.len() as u32, span)?;
        let mut array = first;
        for element in rest {
            let value = self.lower_expr(element, Some(first.ty))?;
            self.expect_type(value, first.ty, element.span)?;
            array = self.concat(value, array, span);
        }
        Ok(Value {
            node: array.node,
            ty,
        })
    }

    /// `[value; length]`
    pub(super) fn lower_array_repeat(
        &mut self,
        span: Span,
        value: &ast::Expr,
        length: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let length = array_length(length, self.names())?;
        let element = self.lower_expr(value, expected_element(expected))?;
        let ty = array_type(element.ty, length, span)?;

        let mut result: Option<Value> = None;
        let mut power = element;
        let mut remaining = length;
        loop {
            if remaining & 1 == 1 {
                result = Some(match result {
                    Some(low) => self.concat(power, low, span),
                    None => power,
                });
            }
            remaining >>= 1;
            if remaining == 0 {
                break;
            }
            power = self.concat(power, power, span);
        }

        Ok(Value {
            node: result.expect("an array has at least one element").node,
            ty,
        })
    }

    /// Checks an index into `value`. Returns the element type and where it points.
    pub(super) fn lower_position(
        &mut self,
        value: Value,
        index: &ast::Expr,
        span: Span,
    ) -> ElabResult<(Ty, Position)> {
        let (count, element) = match value.ty.as_array() {
            Some(array) => (array.length, array.element),
            None => (bit_width(value, span)?, Ty::Bool),
        };
        let position = self.position(count, value.ty, index)?;
        Ok((element, position))
    }

    /// Checks an index into `count` elements or bits of a value of type `ty`.
    pub(super) fn position(
        &mut self,
        count: u32,
        ty: Ty,
        index: &ast::Expr,
    ) -> ElabResult<Position> {
        if let Eval::Value(Comptime::Int(position)) = evaluate(index, self.names())?
            && let Ok(position) = i128::try_from(&position)
        {
            if !(0..i128::from(count)).contains(&position) {
                let kind = ElabErrorKind::IndexOutOfRange {
                    index: position,
                    of: Symbol::from(ty.to_string().as_str()),
                };
                return Err(error(kind, index.span));
            }
            return Ok(Position::Fixed(position as u32));
        }

        let index_span = index.span;
        let index = self.lower_expr(index, None)?;
        let in_range = match index.ty {
            Ty::Index(bound) => bound == count,
            Ty::U(bits) => bits < 32 && (1u64 << bits) <= u64::from(count),
            _ => false,
        };
        if !in_range {
            return Err(error(
                ElabErrorKind::InvalidIndexType {
                    ty,
                    width: count,
                    index: index.ty,
                },
                index_span,
            ));
        }
        Ok(Position::Dynamic(index))
    }

    /// `index * factor`, wide enough that it cannot overflow.
    fn scale(&mut self, index: Value, factor: u32, span: Span) -> NodeId {
        if factor == 1 {
            return index.node;
        }
        if factor.is_power_of_two() {
            let shift = factor.trailing_zeros();
            let zeros = self.push_const(Bits::zero(shift), span);
            return self.push(
                NodeKind::Concat {
                    high: index.node,
                    low: zeros,
                },
                index.ty.width() + shift,
                span,
            );
        }
        let width = index.ty.width() + (u32::BITS - factor.leading_zeros());
        let index = self.extend(index, width, span);
        let factor = self.push_const(Bits::from_u64(u64::from(factor), width), span);
        self.push(NodeKind::Binary(BinaryOp::Mul, index, factor), width, span)
    }

    /// The `element`-typed element of `value` at `position`.
    pub(super) fn element_at(
        &mut self,
        value: Value,
        element: Ty,
        position: Position,
        span: Span,
    ) -> Value {
        match position {
            Position::Fixed(index) => self.slice(value, index * element.width(), element, span),
            Position::Dynamic(index) => {
                let amount = self.scale(index, element.width(), span);
                let shifted = self.push_value(
                    NodeKind::Shift {
                        kind: ShiftKind::RightLogical,
                        value: value.node,
                        amount,
                    },
                    Ty::U(value.ty.width()),
                    span,
                );
                self.slice(shifted, 0, element, span)
            }
        }
    }

    /// `old` with bits `lo .. lo + width(part)` replaced by `part`.
    pub(super) fn splice(&mut self, old: Value, lo: u32, part: Value, span: Span) -> Value {
        let width = old.ty.width();
        let top = lo + part.ty.width();
        let mut spliced = part;
        if lo > 0 {
            let below = self.slice(old, 0, Ty::U(lo), span);
            spliced = self.concat(spliced, below, span);
        }
        if top < width {
            let above = self.slice(old, top, Ty::U(width - top), span);
            spliced = self.concat(above, spliced, span);
        }
        Value {
            node: spliced.node,
            ty: old.ty,
        }
    }

    /// `old` with the part-sized slot at `index` replaced by `part`.
    fn splice_dynamic(&mut self, old: Value, index: Value, part: Value, span: Span) -> Value {
        let width = old.ty.width();
        let amount = self.scale(index, part.ty.width(), span);

        let ones = Bits::zero(part.ty.width()).not().extend(width, false);
        let ones = self.push_const(ones, span);
        let hole = self.push(
            NodeKind::Shift {
                kind: ShiftKind::Left,
                value: ones,
                amount,
            },
            width,
            span,
        );
        let keep = self.push(NodeKind::Not(hole), width, span);
        let kept = self.push(NodeKind::Binary(BinaryOp::And, old.node, keep), width, span);

        // Zero-extended, so a negative element doesn't spill over its neighbours
        let part = self.slice(part, 0, Ty::U(part.ty.width()), span);
        let part = self.extend(part, width, span);
        let placed = self.push(
            NodeKind::Shift {
                kind: ShiftKind::Left,
                value: part,
                amount,
            },
            width,
            span,
        );
        self.push_value(NodeKind::Binary(BinaryOp::Or, kept, placed), old.ty, span)
    }

    pub(super) fn splice_at(
        &mut self,
        old: Value,
        position: Position,
        part: Value,
        span: Span,
    ) -> Value {
        match position {
            Position::Fixed(index) => self.splice(old, index * part.ty.width(), part, span),
            Position::Dynamic(index) => self.splice_dynamic(old, index, part, span),
        }
    }
}
