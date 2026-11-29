use num_bigint::Sign;

use crate::ast::{self, BinaryOperator, ExprKind, GenericArg, UnaryOperator};
use crate::bits::Bits;
use crate::ir::{BinaryOp, NodeId, NodeKind, ShiftKind};
use crate::source::Span;

use super::comptime::{Comptime, Eval, Names, comptime_condition, evaluate, require};
use super::error::{ElabError, ElabErrorKind, ElabResult, error, unsupported};
use super::types::{Ty, integer, lower_type, width_argument};
use super::{Lowerer, Value, is_next, single_name};

/// Bitwise operators work on bool, u and s only. On an `Index` they could
/// leave `0..N`, and arrays aren't integers.
fn require_bitwise(value: Value, span: Span) -> ElabResult<()> {
    match value.ty {
        Ty::Index(_) | Ty::Array { .. } => Err(error(ElabErrorKind::NotInteger(value.ty), span)),
        _ => Ok(()),
    }
}

/// An integer's signedness and width.
fn integer_parts(value: Value, span: Span) -> ElabResult<(bool, u32)> {
    match value.ty {
        Ty::U(width) => Ok((false, width)),
        Ty::S(width) => Ok((true, width)),
        Ty::Bool => Err(error(ElabErrorKind::NotInteger(Ty::Bool), span)),
        other => Err(error(ElabErrorKind::NotInteger(other), span)),
    }
}

/// Both integers with the same signedness. Widths may differ.
fn matching_integers(left: Value, right: Value, span: Span) -> ElabResult<(bool, u32, u32)> {
    let (left_signed, left_width) = integer_parts(left, span)?;
    let (right_signed, right_width) = integer_parts(right, span)?;
    if left_signed != right_signed {
        return Err(error(
            ElabErrorKind::SignednessMismatch {
                left: left.ty,
                right: right.ty,
            },
            span,
        ));
    }
    Ok((left_signed, left_width, right_width))
}

/// The width of a value whose bits can be addressed.
pub(super) fn bit_width(value: Value, span: Span) -> ElabResult<u32> {
    match value.ty {
        Ty::U(width) | Ty::S(width) => Ok(width),
        Ty::Bool => Err(error(ElabErrorKind::NotBits(Ty::Bool), span)),
        Ty::Index(_) | Ty::Array { .. } => Err(error(ElabErrorKind::NotInteger(value.ty), span)),
    }
}

/// `[high:low]` of `value`.
pub(super) fn bit_range(
    value: Value,
    high: &ast::Expr,
    low: &ast::Expr,
    names: Names,
    span: Span,
) -> ElabResult<(u32, Ty)> {
    let width = bit_width(value, span)?;
    let bound = |expr: &ast::Expr| -> ElabResult<i128> {
        let Comptime::Int(value) = require(expr, names)? else {
            return Err(error(ElabErrorKind::NotInteger(Ty::Bool), expr.span));
        };
        i128::try_from(&value).map_err(|_| unsupported("bit ranges this large", expr.span))
    };
    let (high, low) = (bound(high)?, bound(low)?);

    if !(0 <= low && low <= high && high < i128::from(width)) {
        return Err(error(
            ElabErrorKind::InvalidBitRange {
                high,
                low,
                ty: value.ty,
            },
            span,
        ));
    }

    Ok((low as u32, integer(false, (high - low + 1) as u32, span)?))
}

impl<'a> Lowerer<'a, '_> {
    pub(super) fn lower_expr(
        &mut self,
        expr: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        // Literals keep their written width, parentheses and blocks pass `expected` in, and paths are looked up below.
        if !matches!(
            expr.kind,
            ExprKind::Int(_) | ExprKind::Parenthesized(_) | ExprKind::Block(_) | ExprKind::Path(_)
        ) && let Eval::Value(value) = evaluate(expr, self.names())?
        {
            return self.lower_comptime(&value, expected, expr.span);
        }

        match &expr.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                match self.names().constant(name)? {
                    // A `const` with a hardware type has that type. `expected` only types untyped ones.
                    Some(constant) => {
                        let ty = constant.ty.or(expected);
                        self.lower_comptime(&constant.value, ty, expr.span)
                    }
                    None => self
                        .lookup(name)
                        .map_err(|failure| self.domain_hint(failure, name)),
                }
            }
            ExprKind::Int(literal) => self.lower_literal(literal, expected, expr.span),
            ExprKind::Parenthesized(inner) => self.lower_expr(inner, expected),
            ExprKind::Unary {
                operator: UnaryOperator::Not,
                operand,
            } => {
                let operand = self.lower_expr(operand, expected)?;
                require_bitwise(operand, expr.span)?;
                Ok(self.push_value(NodeKind::Not(operand.node), operand.ty, expr.span))
            }
            ExprKind::Unary {
                operator: UnaryOperator::Negate,
                operand,
            } => self.lower_negation(operand, expr.span),
            ExprKind::Binary {
                left,
                operator,
                right,
            } => self.lower_binary(expr.span, left, *operator, right, expected),
            ExprKind::Index { value, index } => self.lower_index(expr.span, value, index),
            ExprKind::Slice { value, high, low } => {
                self.lower_bit_range(expr.span, value, high, low)
            }
            ExprKind::Cast { value, ty } => self.lower_cast(expr.span, value, ty),
            ExprKind::Call { callee, arguments } => match self.module_callee(expr) {
                Some(module) => self.lower_inline_instance(module, arguments, expr.span),
                None => self.lower_call(expr.span, callee, arguments),
            },
            ExprKind::Block(block) => self.lower_value_block(block, expected),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let Some(otherwise) = else_branch else {
                    return Err(unsupported("if without else as a value", expr.span));
                };

                // A compile-time condition elaborates only the taken branch.
                if let Some(taken) = comptime_condition(condition, self.names())? {
                    return if taken {
                        self.lower_value_block(then_branch, expected)
                    } else {
                        self.lower_expr(otherwise, expected)
                    };
                }

                let select = self.lower_expr(condition, Some(Ty::Bool))?;
                self.expect_type(select, Ty::Bool, condition.span)?;

                let then = self.lower_value_block(then_branch, expected)?;
                let otherwise = self.lower_expr(otherwise, Some(then.ty))?;
                self.expect_type(otherwise, then.ty, expr.span)?;

                Ok(self.push_value(
                    NodeKind::Mux {
                        select: select.node,
                        then: then.node,
                        otherwise: otherwise.node,
                    },
                    then.ty,
                    expr.span,
                ))
            }
            ExprKind::Field { value, field }
                if is_next(&field.value) && !self.is_instance(value) =>
            {
                self.lower_next_read(value, expr.span)
            }
            ExprKind::Field { value, field } => self.lower_instance_field(value, field, expr.span),
            ExprKind::Array(elements) => self.lower_array(expr.span, elements, expected),
            ExprKind::ArrayRepeat { value, length } => {
                self.lower_array_repeat(expr.span, value, length, expected)
            }
            ExprKind::Dontcare => match expected {
                Some(ty) => Ok(self.push_value(NodeKind::Poison, ty, expr.span)),
                None => Err(error(ElabErrorKind::UnsizedValue, expr.span)),
            },
            _ => Err(unsupported("this expression", expr.span)),
        }
    }

    fn lower_value_block(&mut self, block: &ast::Block, expected: Option<Ty>) -> ElabResult<Value> {
        if let Some(statement) = block.statements.first() {
            return Err(unsupported(
                "statements inside a value block",
                statement.span,
            ));
        }
        let Some(tail) = &block.tail else {
            return Err(unsupported("empty blocks as values", block.span));
        };
        self.lower_expr(tail, expected)
    }

    fn lower_binary(
        &mut self,
        span: Span,
        left: &ast::Expr,
        operator: BinaryOperator,
        right: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        use BinaryOperator as Op;

        match operator {
            Op::Concat => return self.lower_concat(span, left, right),
            Op::ShiftLeft | Op::ShiftRight => {
                return self.lower_shift(span, left, operator, right, expected);
            }
            _ => (),
        }

        // Only operators whose operands have the result's type pass it down.
        let shares_type = matches!(
            operator,
            Op::BitAnd
                | Op::BitOr
                | Op::BitXor
                | Op::And
                | Op::Or
                | Op::WrappingAdd
                | Op::WrappingSubtract
                | Op::WrappingMultiply
        );
        let operand_expected = if shares_type { expected } else { None };
        let (left, right) = self.lower_operands(left, right, operand_expected)?;

        match operator {
            Op::BitAnd | Op::BitOr | Op::BitXor => {
                require_bitwise(left, span)?;
                self.expect_type(right, left.ty, span)?;
                let op = match operator {
                    Op::BitAnd => BinaryOp::And,
                    Op::BitOr => BinaryOp::Or,
                    _ => BinaryOp::Xor,
                };
                Ok(self.push_value(NodeKind::Binary(op, left.node, right.node), left.ty, span))
            }
            Op::And | Op::Or => {
                for operand in [left, right] {
                    if operand.ty != Ty::Bool {
                        return Err(error(ElabErrorKind::NotBool(operand.ty), span));
                    }
                }
                let op = if operator == Op::And {
                    BinaryOp::And
                } else {
                    BinaryOp::Or
                };
                Ok(self.push_value(NodeKind::Binary(op, left.node, right.node), Ty::Bool, span))
            }
            Op::WrappingAdd | Op::WrappingSubtract | Op::WrappingMultiply => {
                let op = match operator {
                    Op::WrappingAdd => BinaryOp::Add,
                    Op::WrappingSubtract => BinaryOp::Sub,
                    _ => BinaryOp::Mul,
                };

                if let Ty::Index(bound) = left.ty {
                    if op == BinaryOp::Mul {
                        return Err(error(ElabErrorKind::NotInteger(left.ty), span));
                    }
                    self.expect_type(right, left.ty, span)?;
                    return Ok(self.lower_index_wrapping(op, bound, left, right, span));
                }

                integer_parts(left, span)?;
                self.expect_type(right, left.ty, span)?;
                Ok(self.push_value(NodeKind::Binary(op, left.node, right.node), left.ty, span))
            }
            Op::Add | Op::Subtract | Op::Multiply => {
                let (signed, left_width, right_width) = matching_integers(left, right, span)?;
                let (op, width, result_signed) = match operator {
                    Op::Add => (BinaryOp::Add, left_width.max(right_width) + 1, signed),
                    // Unsigned subtraction can go negative, so its result is signed.
                    Op::Subtract => (BinaryOp::Sub, left_width.max(right_width) + 1, true),
                    _ => (BinaryOp::Mul, left_width + right_width, signed),
                };
                let ty = integer(result_signed, width, span)?;
                let left = self.extend(left, width, span);
                let right = self.extend(right, width, span);
                Ok(self.push_value(NodeKind::Binary(op, left, right), ty, span))
            }
            Op::Equal
            | Op::NotEqual
            | Op::Less
            | Op::LessEqual
            | Op::Greater
            | Op::GreaterEqual => self.lower_comparison(operator, left, right, span),
            _ => Err(unsupported("this operator", span)),
        }
    }

    /// Labels a failed lookup of a domain name as not a value.
    fn domain_hint(&self, failure: ElabError, name: &ast::Ident) -> ElabError {
        if self.names().is_domain(&name.value) {
            failure.with_label(
                name.span,
                format!("`{}` is a domain, not a value", name.value),
            )
        } else {
            failure
        }
    }

    fn lower_negation(&mut self, operand: &ast::Expr, span: Span) -> ElabResult<Value> {
        let operand = self.lower_expr(operand, None)?;
        let (_, width) = integer_parts(operand, span)?;
        let ty = integer(true, width + 1, span)?;
        let zero = self.push_const(Bits::zero(ty.width()), span);
        let operand = self.extend(operand, ty.width(), span);
        Ok(self.push_value(NodeKind::Binary(BinaryOp::Sub, zero, operand), ty, span))
    }

    /// Lowers the hardware side first, so a comptime operand takes its type.
    fn lower_operands(
        &mut self,
        left: &ast::Expr,
        right: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<(Value, Value)> {
        if let Eval::Value(_) = evaluate(left, self.names())? {
            let right = self.lower_expr(right, expected)?;
            let left = self.lower_expr(left, Some(right.ty))?;
            Ok((left, right))
        } else {
            let left = self.lower_expr(left, expected)?;
            let right = self.lower_expr(right, Some(left.ty))?;
            Ok((left, right))
        }
    }

    fn lower_comparison(
        &mut self,
        operator: BinaryOperator,
        left: Value,
        right: Value,
        span: Span,
    ) -> ElabResult<Value> {
        use BinaryOperator as Op;

        let equality = matches!(operator, Op::Equal | Op::NotEqual);
        let (left, right, signed) = match left.ty {
            Ty::Bool | Ty::Array { .. } if equality => {
                self.expect_type(right, left.ty, span)?;
                (left.node, right.node, false)
            }
            Ty::Index(_) => {
                self.expect_type(right, left.ty, span)?;
                (left.node, right.node, false)
            }
            _ => {
                let (signed, left_width, right_width) = matching_integers(left, right, span)?;
                let width = left_width.max(right_width);
                (
                    self.extend(left, width, span),
                    self.extend(right, width, span),
                    signed,
                )
            }
        };

        let less = if signed { BinaryOp::LtS } else { BinaryOp::LtU };
        let less_equal = if signed { BinaryOp::LeS } else { BinaryOp::LeU };

        let (op, first, second) = match operator {
            Op::Equal => (BinaryOp::Eq, left, right),
            Op::NotEqual => (BinaryOp::Ne, left, right),
            Op::Less => (less, left, right),
            Op::LessEqual => (less_equal, left, right),
            Op::Greater => (less, right, left),
            _ => (less_equal, right, left),
        };
        Ok(self.push_value(NodeKind::Binary(op, first, second), Ty::Bool, span))
    }

    /// Extends `value` to `width` bits, sign-filling signed values.
    pub(super) fn extend(&mut self, value: Value, width: u32, span: Span) -> NodeId {
        if value.ty.width() == width {
            return value.node;
        }
        self.push(
            NodeKind::Extend {
                value: value.node,
                signed: value.ty.is_signed(),
            },
            width,
            span,
        )
    }

    fn lower_cast(&mut self, span: Span, value: &ast::Expr, ty: &ast::Type) -> ElabResult<Value> {
        let to = lower_type(ty, self.names())?;
        if let Eval::Value(Comptime::Int(_)) = evaluate(value, self.names())? {
            return self.lower_expr(value, Some(to));
        }

        let value = self.lower_expr(value, None)?;
        let widens = match (value.ty, to) {
            (from, target) if from == target => return Ok(value),
            (Ty::U(from), Ty::U(width) | Ty::S(width)) => width > from,
            (Ty::S(from), Ty::S(width)) => width > from,
            (Ty::Bool, Ty::U(_)) => true,
            (Ty::Index(_), Ty::U(width)) => width >= value.ty.width(),
            _ => false,
        };
        if !widens {
            return Err(error(
                ElabErrorKind::InvalidCast { from: value.ty, to },
                span,
            ));
        }

        Ok(Value {
            node: self.extend(value, to.width(), span),
            ty: to,
        })
    }

    fn lower_call(
        &mut self,
        span: Span,
        callee: &ast::Expr,
        arguments: &[ast::Argument],
    ) -> ElabResult<Value> {
        let (target, generic_arguments): (&ast::Expr, &[GenericArg]) = match &callee.kind {
            ExprKind::Generic { target, arguments } => (target.as_ref(), arguments.as_slice()),
            _ => (callee, &[]),
        };

        if let ExprKind::Path(path) = &target.kind {
            let name = single_name(path)?;
            return Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            ));
        }

        let ExprKind::Field {
            value: receiver,
            field,
        } = &target.kind
        else {
            return Err(unsupported("calls", span));
        };

        let ast::FieldName::Named(method) = &field.value else {
            return Err(unsupported("calls", span));
        };

        if !arguments.is_empty() {
            return Err(unsupported("method arguments", span));
        }

        match method.as_str() {
            "trunc" => self.lower_trunc(span, receiver, generic_arguments),
            "bits" if generic_arguments.is_empty() => self.lower_bits(receiver),
            _ => Err(unsupported("this method", span)),
        }
    }

    fn lower_trunc(
        &mut self,
        span: Span,
        receiver: &ast::Expr,
        generic_arguments: &[GenericArg],
    ) -> ElabResult<Value> {
        let [argument] = generic_arguments else {
            return Err(unsupported("`trunc` without exactly one width", span));
        };
        let width = width_argument(argument, self.names(), "trunc")?;

        let receiver = self.lower_expr(receiver, None)?;
        let invalid = || {
            error(
                ElabErrorKind::InvalidTruncation {
                    from: receiver.ty,
                    width,
                },
                span,
            )
        };

        let (signed, from) = integer_parts(receiver, span).map_err(|_| invalid())?;
        if !(1..=from).contains(&width) {
            return Err(invalid());
        }

        let ty = integer(signed, width, span)?;
        Ok(self.slice(receiver, 0, ty, span))
    }

    fn lower_bits(&mut self, receiver: &ast::Expr) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        Ok(Value {
            node: receiver.node,
            ty: Ty::U(receiver.ty.width()),
        })
    }

    fn lower_index(
        &mut self,
        span: Span,
        value: &ast::Expr,
        index: &ast::Expr,
    ) -> ElabResult<Value> {
        if let Some(element) = self.lower_element_read(value, index, span)? {
            return Ok(element);
        }
        let value = self.lower_expr(value, None)?;
        let (element, position) = self.lower_position(value, index, span)?;
        Ok(self.element_at(value, element, position, span))
    }

    /// `+%` or `-%` on `Index<bound>`: modulo `bound`, not 2^width.
    fn lower_index_wrapping(
        &mut self,
        op: BinaryOp,
        bound: u32,
        left: Value,
        right: Value,
        span: Span,
    ) -> Value {
        let (a, b) = (left.node, right.node);
        if bound.is_power_of_two() {
            return self.push_value(NodeKind::Binary(op, a, b), left.ty, span);
        }

        let width = left.ty.width();
        let n = self.push_const(Bits::from_u64(u64::from(bound), width), span);
        let (wraps, wrapped, plain) = if op == BinaryOp::Add {
            let room = self.push(NodeKind::Binary(BinaryOp::Sub, n, b), width, span);
            let wraps = self.push(NodeKind::Binary(BinaryOp::LeU, room, a), 1, span);
            let wrapped = self.push(NodeKind::Binary(BinaryOp::Sub, a, room), width, span);
            let sum = self.push(NodeKind::Binary(BinaryOp::Add, a, b), width, span);
            (wraps, wrapped, sum)
        } else {
            let borrows = self.push(NodeKind::Binary(BinaryOp::LtU, a, b), 1, span);
            let difference = self.push(NodeKind::Binary(BinaryOp::Sub, a, b), width, span);
            let wrapped = self.push(NodeKind::Binary(BinaryOp::Add, difference, n), width, span);
            (borrows, wrapped, difference)
        };

        self.push_value(
            NodeKind::Mux {
                select: wraps,
                then: wrapped,
                otherwise: plain,
            },
            left.ty,
            span,
        )
    }

    /// Bits `lo .. lo + width(ty)` of `value` retyped.
    pub(super) fn slice(&mut self, value: Value, lo: u32, ty: Ty, span: Span) -> Value {
        if lo == 0 && ty.width() == value.ty.width() {
            return Value {
                node: value.node,
                ty,
            };
        }
        self.push_value(
            NodeKind::Slice {
                value: value.node,
                lo,
            },
            ty,
            span,
        )
    }

    fn lower_bit_range(
        &mut self,
        span: Span,
        value: &ast::Expr,
        high: &ast::Expr,
        low: &ast::Expr,
    ) -> ElabResult<Value> {
        let value = self.lower_expr(value, None)?;
        let (lo, ty) = bit_range(value, high, low, self.names(), span)?;
        Ok(self.slice(value, lo, ty, span))
    }

    fn lower_concat(
        &mut self,
        span: Span,
        left: &ast::Expr,
        right: &ast::Expr,
    ) -> ElabResult<Value> {
        let high = self.lower_expr(left, None)?;
        let low = self.lower_expr(right, None)?;

        for operand in [high, low] {
            if matches!(operand.ty, Ty::S(_) | Ty::Index(_) | Ty::Array { .. }) {
                return Err(error(ElabErrorKind::NotConcatenable(operand.ty), span));
            }
        }

        integer(false, high.ty.width() + low.ty.width(), span)?;
        Ok(self.concat(high, low, span))
    }

    fn lower_shift(
        &mut self,
        span: Span,
        value: &ast::Expr,
        operator: BinaryOperator,
        amount_expr: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let value = self.lower_expr(value, expected)?;
        let (signed, width) = integer_parts(value, span)?;

        let amount = match evaluate(amount_expr, self.names())? {
            Eval::Value(Comptime::Int(amount)) => {
                if amount.sign() == Sign::Minus {
                    return Err(error(ElabErrorKind::NegativeShiftAmount, amount_expr.span));
                }
                let amount = u64::try_from(&amount)
                    .map_err(|_| unsupported("this shift amount", amount_expr.span))?;
                if amount >= u64::from(width) {
                    return Err(error(
                        ElabErrorKind::ShiftOutOfRange {
                            amount,
                            ty: value.ty,
                        },
                        amount_expr.span,
                    ));
                }
                let bits = (64 - amount.leading_zeros()).max(1);
                self.push_const(Bits::from_u64(amount, bits), amount_expr.span)
            }
            _ => {
                let amount = self.lower_expr(amount_expr, None)?;
                match amount.ty {
                    Ty::U(_) => amount.node,
                    other => {
                        return Err(error(
                            ElabErrorKind::InvalidShiftAmount(other),
                            amount_expr.span,
                        ));
                    }
                }
            }
        };

        let kind = match (operator, signed) {
            (BinaryOperator::ShiftLeft, _) => ShiftKind::Left,
            (_, false) => ShiftKind::RightLogical,
            (_, true) => ShiftKind::RightArithmetic,
        };

        Ok(self.push_value(
            NodeKind::Shift {
                kind,
                value: value.node,
                amount,
            },
            value.ty,
            span,
        ))
    }

    /// `high` above `low`, as a `u` of their combined width.
    pub(super) fn concat(&mut self, high: Value, low: Value, span: Span) -> Value {
        self.push_value(
            NodeKind::Concat {
                high: high.node,
                low: low.node,
            },
            Ty::U(high.ty.width() + low.ty.width()),
            span,
        )
    }
}
