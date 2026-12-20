use num_bigint::{BigInt, Sign};

use crate::ast::{self, BinaryOperator, ExprKind, GenericArg, UnaryOperator};
use crate::bits::Bits;
use crate::ir::{BinaryOp, DomainId, Label, NodeId, NodeKind, ReduceOp, ResetPolarity, ShiftKind};
use crate::lexer::Symbol;
use crate::source::{Span, Spanned};

use super::aggregate::{
    Named, Written, enum_path, needs_check, not_a_value_path, struct_inits, struct_named,
    variant_path,
};
use super::comptime::{
    Comptime, DomainField, Eval, Mode, Names, block_value, comptime_condition, domain_field,
    evaluate, no_value, require,
};
use super::error::{ElabError, ElabErrorKind, ElabResult, GenericProblem, error, unsupported};
use super::generics::{argument_span, type_argument, uninferred};
use super::types::{
    Part, Ty, array_type, integer, lower_type, named_type, tuple_type, width_argument,
};
use super::{Lowerer, Value, is_next};

/// Whether `value` is or holds a comptime integer, which has no width of its own.
fn holds_integer(value: &Comptime) -> bool {
    match value {
        Comptime::Int(_) => true,
        Comptime::Tuple(elements) | Comptime::Array(elements) => elements.iter().any(holds_integer),
        _ => false,
    }
}

/// Bitwise operators work on bool, u and s only. On an `Index` they could
/// leave `0..N`, and arrays, tuples, structs and enums aren't integers.
fn require_bitwise(value: Value, span: Span) -> ElabResult<()> {
    match value.ty {
        Ty::Index(_)
        | Ty::Array { .. }
        | Ty::Tuple { .. }
        | Ty::Struct { .. }
        | Ty::Enum { .. } => Err(error(ElabErrorKind::NotInteger(value.ty), span)),
        Ty::Bool | Ty::U(_) | Ty::S(_) => Ok(()),
        Ty::Interface { .. } => unreachable!("an interface is never a value"),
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

/// The width of `value`, which must be a `u`.
fn unsigned_width(value: Value, span: Span) -> ElabResult<u32> {
    match value.ty {
        Ty::U(width) => Ok(width),
        Ty::S(width) => Err(error(
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(width),
                actual: value.ty,
            },
            span,
        )),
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
        Ty::Bool
        | Ty::Index(_)
        | Ty::Array { .. }
        | Ty::Tuple { .. }
        | Ty::Struct { .. }
        | Ty::Enum { .. } => Err(error(ElabErrorKind::NotInteger(value.ty), span)),
        Ty::Interface { .. } => unreachable!("an interface is never a value"),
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

/// The span of the built-in method's name that `callee` calls, as in
/// `x.trunc::<4>` or `T::from_bits`.
fn builtin_method(callee: &ast::Expr) -> Option<Span> {
    let target = match &callee.kind {
        ExprKind::Generic { target, .. } => target,
        _ => callee,
    };
    let (name, span) = match &target.kind {
        ExprKind::Field { field, .. } => match &field.value {
            ast::FieldName::Named(name) => (name, field.span),
            ast::FieldName::Index(_) => return None,
        },
        ExprKind::Path(path) if path.segments.len() > 1 => {
            let last = path.segments.last()?;
            return (last.value.as_str() == "from_bits").then_some(last.span);
        }
        _ => return None,
    };
    BUILTIN_METHODS.contains(&name.as_str()).then_some(span)
}

/// The built-in methods called on a hardware value.
const BUILTIN_METHODS: [&str; 14] = [
    "trunc",
    "sign_extend",
    "bits",
    "signed",
    "reinterpret",
    "to_index",
    "sat_add",
    "sat_sub",
    "sat_mul",
    "any",
    "all",
    "parity",
    "reverse",
    "read",
];

impl<'a> Lowerer<'a, '_> {
    pub(super) fn lower_expr(
        &mut self,
        expr: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let ExprKind::Field { field, .. } = &expr.kind else {
            return self.lower_value(expr, expected);
        };
        let value = self.lower_value(expr, expected)?;
        if super::facts::recording() {
            self.read_values.push((field.span, value));
        }
        Ok(value)
    }

    fn lower_value(&mut self, expr: &ast::Expr, expected: Option<Ty>) -> ElabResult<Value> {
        if let Some(value) = self.inferred_value(expr) {
            return Ok(value);
        }
        if matches!(expr.kind, ExprKind::Field { .. })
            && let Some((member, name)) = self.interface_member(expr, false)?
        {
            return self.read_member(member, name, expr.span);
        }

        // Literals, tuples and arrays keep their written widths. Parentheses,
        // blocks, `if` and `match` pass `expected` in, and paths are looked
        // up below.
        if !matches!(
            expr.kind,
            ExprKind::Int(_)
                | ExprKind::Tuple(_)
                | ExprKind::Array(_)
                | ExprKind::ArrayRepeat { .. }
                | ExprKind::Parenthesized(_)
                | ExprKind::Block(_)
                | ExprKind::If { .. }
                | ExprKind::Match { .. }
                | ExprKind::Path(_)
        ) && let Eval::Value(value) = evaluate(expr, self.names())?
        {
            return self.lower_comptime(&value, expected, expr.span);
        }

        match &expr.kind {
            ExprKind::Path(path) => {
                if let Some((named, index)) =
                    variant_path(path, &self.elaborator.types, self.names())?
                {
                    let unit = Written::Unit;
                    return self.lower_variant(named, index, unit, path, expr.span, expected);
                }
                let Some(name) = path.as_single() else {
                    return match self.names().path_constant(path)? {
                        Some(constant) => {
                            let ty = constant.ty.or(expected);
                            self.lower_comptime(&constant.value, ty, expr.span)
                        }
                        None => Err(not_a_value_path(path, self.names())),
                    };
                };
                match self.names().constant(name)? {
                    // A `const` with a hardware type has that type. `expected` only types untyped ones.
                    Some(constant) => {
                        let ty = constant.ty.or(expected);
                        self.lower_comptime(&constant.value, ty, expr.span)
                    }
                    None if self.names().is_function(&name.value)
                        && !self.names().is_signal(&name.value) =>
                    {
                        let function = require(expr, self.names())?;
                        self.lower_comptime(&function, expected, expr.span)
                    }
                    None => self.lookup(name).map_err(|failure| match failure.kind {
                        ElabErrorKind::UnknownName(_) => {
                            let failure = self.domain_hint(failure, name);
                            match self.names().is_package(path) {
                                Ok(true) => not_a_value_path(path, self.names()),
                                _ => failure,
                            }
                        }
                        _ => self.domain_hint(failure, name),
                    }),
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
            ExprKind::Index { value, index } => self.lower_index(expr.span, value, index, expected),
            ExprKind::Slice { value, high, low } => {
                self.lower_bit_range(expr.span, value, high, low)
            }
            ExprKind::Cast { value, ty } => self.lower_cast(expr.span, value, ty),
            ExprKind::Call { callee, arguments } => {
                if let Some(pipeline) = self.pipeline_callee(expr) {
                    return self.lower_pipeline_call(pipeline, arguments, expr.span, expected);
                }
                match self.module_callee(expr) {
                    Some(module) => {
                        self.check_instantiation(expr.span)?;
                        self.lower_inline_instance(module, arguments, expr.span, expected)
                    }
                    None => {
                        let value = self.lower_call(expr.span, callee, arguments, expected)?;
                        if super::facts::recording()
                            && let Some(method) = builtin_method(callee)
                        {
                            self.read_values.push((method, value));
                        }
                        Ok(value)
                    }
                }
            }
            ExprKind::Block(block) => self.lower_value_block(block, expected),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                // A compile-time condition elaborates only the taken branch.
                // Without an `else`, a false one leaves the `if` without a value.
                if let Some(taken) = comptime_condition(condition, self.names())? {
                    return match (taken, else_branch) {
                        (true, _) => self.lower_value_block(then_branch, expected),
                        (false, Some(otherwise)) => self.lower_expr(otherwise, expected),
                        (false, None) => Err(no_value(expr.span)),
                    };
                }

                let Some(otherwise) = else_branch else {
                    return Err(no_value(expr.span)
                        .with_label(expr.span, "an `if` without `else` has no value"));
                };

                let select = self.lower_expr(condition, Some(Ty::Bool))?;
                self.expect_type(select, Ty::Bool, condition.span)?;
                self.decide(select.node, condition.span);

                // A `then` branch without a type of its own takes the `else` branch's.
                let swapped = expected.is_none()
                    && self.block_takes_context_type(then_branch)
                    && !self.takes_context_type(otherwise);
                let (then, otherwise) = if swapped {
                    let otherwise =
                        self.on_path(select.node, false, |this| this.lower_expr(otherwise, None))?;
                    let then = self.on_path(select.node, true, |this| {
                        this.lower_value_block(then_branch, Some(otherwise.ty))
                    })?;
                    self.expect_type(then, otherwise.ty, expr.span)?;
                    (then, otherwise)
                } else {
                    let then = self.on_path(select.node, true, |this| {
                        this.lower_value_block(then_branch, expected)
                    })?;
                    let otherwise = self.on_path(select.node, false, |this| {
                        this.lower_expr(otherwise, Some(then.ty))
                    })?;
                    self.expect_type(otherwise, then.ty, expr.span)?;
                    (then, otherwise)
                };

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
                if self.is_instance(value) || self.module_callee(value).is_some() =>
            {
                self.check_instantiation(value.span)?;
                self.lower_instance_field(value, field, expr.span)
            }
            ExprKind::Field { value, field }
                if is_next(&field.value) && self.is_register(value) =>
            {
                self.lower_next_read(value, expr.span)
            }
            ExprKind::Field { value, field } => self.lower_field(value, field, expr.span),
            ExprKind::Struct { path, fields } => {
                self.lower_struct_literal(path, fields, expr.span, expected)
            }
            ExprKind::Tuple(elements) => self.lower_tuple(elements, expected, expr.span),
            ExprKind::Array(elements) => self.lower_array(expr.span, elements, expected),
            ExprKind::ArrayRepeat { value, length } => {
                self.lower_array_repeat(expr.span, value, length, expected)
            }
            ExprKind::Dontcare => match expected {
                Some(ty) => Ok(self.push_value(NodeKind::Poison, ty, expr.span)),
                None => Err(error(ElabErrorKind::UnsizedValue, expr.span)),
            },
            ExprKind::Match { scrutinee, arms } => {
                self.lower_match_expr(scrutinee, arms, expected, expr.span)
            }
            ExprKind::Comb(_) if self.comb.is_some() => Err(error(
                ElabErrorKind::NotInComb("contain a `comb` block"),
                expr.span,
            )),
            ExprKind::Comb(_) => {
                Err(no_value(expr.span).with_label(expr.span, "a `comb` block has no value"))
            }
            ExprKind::Generic { target, .. } => self.lower_expr(target, expected),
            ExprKind::Bool(_) | ExprKind::String(_) => {
                unreachable!("compile-time values are lowered above")
            }
        }
    }

    /// Whether `expr` has no type of its own, so that it takes one from its
    /// context: a comptime integer, `dontcare`, or a block, `if` or `match`
    /// whose values all are.
    pub(super) fn takes_context_type(&self, expr: &ast::Expr) -> bool {
        match &expr.kind {
            ExprKind::Dontcare => return true,
            ExprKind::Parenthesized(inner) => return self.takes_context_type(inner),
            _ => {}
        }
        // Lowering spends the steps again, so the attempt gives them back.
        let names = self.names();
        let steps = names.budget.steps();
        let evaluated = evaluate(expr, names);
        names.budget.restore(steps);
        if let Ok(Eval::Value(value)) = evaluated {
            return matches!(value, Comptime::Int(_));
        }
        match &expr.kind {
            ExprKind::Block(block) => self.block_takes_context_type(block),
            ExprKind::If {
                then_branch,
                else_branch: Some(otherwise),
                ..
            } => self.block_takes_context_type(then_branch) && self.takes_context_type(otherwise),
            ExprKind::Match { arms, .. } => {
                arms.iter().all(|arm| self.takes_context_type(&arm.body))
            }
            _ => false,
        }
    }

    /// Whether the value of `block`, its tail, has no type of its own.
    pub(super) fn block_takes_context_type(&self, block: &ast::Block) -> bool {
        let Some(tail) = &block.tail else {
            return false;
        };
        if block.statements.is_empty() {
            return self.takes_context_type(tail);
        }
        // The tail may read the block's own names, so the whole block runs.
        let names = self.names();
        let steps = names.budget.steps();
        let value = block_value(block, names, Mode::Hardware);
        names.budget.restore(steps);
        match value {
            Ok(Some(value)) => matches!(value, Comptime::Int(_)),
            _ => self.takes_context_type(tail),
        }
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

        // A compile-time zero divisor would make every result poison, so it is an error.
        if matches!(operator, Op::Divide | Op::Remainder)
            && let Eval::Value(Comptime::Int(divisor)) = evaluate(right, self.names())?
            && divisor.sign() == Sign::NoSign
        {
            return Err(error(ElabErrorKind::DivisionByZero, right.span));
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
        let spans = [left.span, right.span];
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
                for (operand, operand_span) in [left, right].into_iter().zip(spans) {
                    if operand.ty != Ty::Bool {
                        let kind = ElabErrorKind::TypeMismatch {
                            expected: Ty::Bool,
                            actual: operand.ty,
                        };
                        return Err(error(kind, operand_span));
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
            Op::Divide | Op::Remainder => {
                self.lower_division(operator == Op::Divide, left, right, span)
            }
            Op::Concat | Op::ShiftLeft | Op::ShiftRight => {
                unreachable!("lowered before the operands")
            }
        }
    }

    /// Whether `name` names something here: a signal, a local, a
    /// parameter, a constant, a domain or an item.
    fn is_defined(&self, name: &ast::Ident) -> ElabResult<bool> {
        let names = self.names();
        Ok(self.binding(&name.value).is_some()
            || names.is_signal(&name.value)
            || names.is_comptime(&name.value)
            || names.is_domain(&name.value)
            || names.params.contains(&name.value)
            || names.item(name)?.is_some())
    }

    /// `a / b` or `a % b`, computed at a common width and sliced to the result's type.
    fn lower_division(
        &mut self,
        divide: bool,
        left: Value,
        right: Value,
        span: Span,
    ) -> ElabResult<Value> {
        let (signed, left_width, right_width) = matching_integers(left, right, span)?;
        let ty = match (divide, signed) {
            (true, false) => left.ty,
            // `MIN / -1` needs one more bit.
            (true, true) => integer(true, left_width + 1, span)?,
            (false, _) => right.ty,
        };
        // A signed operand one bit wider than both inputs is never MIN, so `MIN / -1` and `MIN % -1` can't occur.
        let width = left_width.max(right_width) + u32::from(signed);
        let op = match (divide, signed) {
            (true, false) => BinaryOp::DivU,
            (true, true) => BinaryOp::DivS,
            (false, false) => BinaryOp::RemU,
            (false, true) => BinaryOp::RemS,
        };
        let a = self.extend(left, width, span);
        let b = self.extend(right, width, span);
        let exact_ty = if signed { Ty::S(width) } else { Ty::U(width) };
        let exact = self.push_value(NodeKind::Binary(op, a, b), exact_ty, span);
        Ok(self.slice(exact, 0, ty, span))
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
            Ty::Bool
            | Ty::Array { .. }
            | Ty::Tuple { .. }
            | Ty::Struct { .. }
            | Ty::Enum { .. }
                if equality =>
            {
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
            (Ty::Bool, Ty::U(_)) | (Ty::U(1), Ty::Bool) => true,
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
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let (target, generic_arguments): (&ast::Expr, &[GenericArg]) = match &callee.kind {
            ExprKind::Generic { target, arguments } => (target.as_ref(), arguments.as_slice()),
            _ => (callee, &[]),
        };

        // A variant named `from_bits` hides the built-in.
        if let ExprKind::Path(path) = &target.kind
            && let Some((named, variant)) = enum_path(path, &self.elaborator.types, self.names())?
        {
            match named.variant_index(&variant.value) {
                Some(index) => {
                    if !generic_arguments.is_empty() {
                        return Err(error(
                            ElabErrorKind::InvalidGenericArgument(GenericProblem::TooMany {
                                module: variant.value.clone(),
                                count: 0,
                            }),
                            span,
                        ));
                    }
                    let written = Written::Tuple(arguments);
                    return self.lower_variant(named, index, written, path, span, expected);
                }
                None if variant.value.as_str() != "from_bits" => {
                    return Err(error(
                        ElabErrorKind::UnknownName(variant.value.clone()),
                        variant.span,
                    ));
                }
                None => {}
            }
        }

        if let Some(ty) = from_bits_path(target, self.names())? {
            return self.lower_from_bits(ty, generic_arguments, arguments, span);
        }

        if let Some(called) = self.function_callee(target)? {
            let value = self.lower_function_call(called, callee, arguments, span, expected)?;
            return value.ok_or_else(|| no_value(span));
        }

        if let ExprKind::Path(path) = &target.kind {
            return Err(match path.as_single() {
                Some(name) if self.is_defined(name)? => not_callable(Some(name), target.span),
                Some(name) => error(ElabErrorKind::UnknownName(name.value.clone()), name.span),
                None => not_a_value_path(path, self.names()),
            });
        }

        let ExprKind::Field {
            value: receiver,
            field,
        } = &target.kind
        else {
            return Err(not_callable(None, target.span));
        };

        let ast::FieldName::Named(method) = &field.value else {
            return Err(not_callable(None, target.span));
        };

        if let "read" | "write" = method.as_str() {
            return self.lower_memory_method(
                receiver,
                (method, field.span),
                generic_arguments,
                arguments,
                span,
            );
        }
        if value_method_arity(method.as_str()).is_none() {
            return Err(error(
                ElabErrorKind::UnknownName(method.clone()),
                field.span,
            ));
        }
        check_method_arguments(method, arguments, span)?;

        let names = self.names();
        match method.as_str() {
            "trunc" => {
                let width = method_width(method, generic_arguments, expected, names, span)?;
                self.lower_trunc(span, receiver, width)
            }
            "sign_extend" => {
                let width = method_width(method, generic_arguments, expected, names, span)?;
                self.lower_sign_extend(span, receiver, width)
            }
            "reinterpret" => {
                let ty = reinterpret_type(generic_arguments, expected, names, span)?;
                self.lower_reinterpret(ty, receiver, span)
            }
            "to_index" => {
                let bound = method_width(method, generic_arguments, expected, names, span)?;
                self.lower_to_index(span, receiver, bound)
            }
            _ if !generic_arguments.is_empty() => Err(no_generic_arguments(method, span)),
            "bits" => self.lower_bits(receiver),
            "signed" => self.lower_signed(receiver, span),
            "any" | "all" | "parity" => self.lower_reduction(method.as_str(), receiver, span),
            "reverse" => self.lower_reverse(receiver, span),
            _ => self.lower_saturating(method.as_str(), receiver, &arguments[0].value, span),
        }
    }

    fn lower_trunc(&mut self, span: Span, receiver: &ast::Expr, width: u32) -> ElabResult<Value> {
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

    /// `x.sign_extend::<M>()`: `x` in `width` bits, its top bit filling the new ones.
    fn lower_sign_extend(
        &mut self,
        span: Span,
        receiver: &ast::Expr,
        width: u32,
    ) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        let from = unsigned_width(receiver, span)?;
        if width < from {
            return Err(error(
                ElabErrorKind::InvalidExtension {
                    from: receiver.ty,
                    width,
                },
                span,
            ));
        }

        let ty = integer(false, width, span)?;
        let signed = Value {
            node: receiver.node,
            ty: Ty::S(from),
        };
        Ok(Value {
            node: self.extend(signed, width, span),
            ty,
        })
    }

    /// `x.signed()`: the bits of `x` as an `s` of the same width.
    fn lower_signed(&mut self, receiver: &ast::Expr, span: Span) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        let width = unsigned_width(receiver, span)?;
        Ok(Value {
            node: receiver.node,
            ty: Ty::S(width),
        })
    }

    fn lower_bits(&mut self, receiver: &ast::Expr) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        Ok(Value {
            node: receiver.node,
            ty: Ty::U(receiver.ty.width()),
        })
    }

    /// `x.any()`, `x.all()` or `x.parity()`: the OR, AND or XOR of every bit.
    fn lower_reduction(
        &mut self,
        method: &str,
        receiver: &ast::Expr,
        span: Span,
    ) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        integer_parts(receiver, span)?;
        let op = match method {
            "any" => ReduceOp::Or,
            "all" => ReduceOp::And,
            _ => ReduceOp::Xor,
        };
        Ok(self.push_value(NodeKind::Reduce(op, receiver.node), Ty::Bool, span))
    }

    /// `x.reverse()`: `x` with its bits in the opposite order.
    fn lower_reverse(&mut self, receiver: &ast::Expr, span: Span) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        let (_, width) = integer_parts(receiver, span)?;
        // A single bit is its own reverse, and `a[0]` on a scalar wire isn't valid Verilog.
        if width == 1 {
            return Ok(receiver);
        }
        Ok(self.push_value(NodeKind::Reverse(receiver.node), receiver.ty, span))
    }

    /// `x.sat_add(y)`, `x.sat_sub(y)` or `x.sat_mul(y)`: the exact result, clamped to the bounds of the type.
    fn lower_saturating(
        &mut self,
        method: &str,
        receiver: &ast::Expr,
        argument: &ast::Expr,
        span: Span,
    ) -> ElabResult<Value> {
        let (left, right) = self.lower_operands(receiver, argument, None)?;
        let (signed, width) = integer_parts(left, span)?;
        self.expect_type(right, left.ty, span)?;

        let op = match method {
            "sat_add" => BinaryOp::Add,
            "sat_sub" => BinaryOp::Sub,
            _ => BinaryOp::Mul,
        };
        // Wide enough for the exact result, since an unsigned difference can go negative.
        let exact_width = if op == BinaryOp::Mul {
            2 * width
        } else {
            width + 1
        };
        let exact_signed = signed || op == BinaryOp::Sub;
        let exact_ty = if exact_signed {
            Ty::S(exact_width)
        } else {
            Ty::U(exact_width)
        };
        let a = self.extend(left, exact_width, span);
        let b = self.extend(right, exact_width, span);
        let exact = self.push_value(NodeKind::Binary(op, a, b), exact_ty, span);

        let (min, max) = if signed {
            let half = BigInt::from(1) << (width - 1);
            (-half.clone(), half - 1)
        } else {
            (BigInt::ZERO, (BigInt::from(1) << width) - 1)
        };
        let less = if exact_signed {
            BinaryOp::LtS
        } else {
            BinaryOp::LtU
        };

        let mut result = self.slice(exact, 0, left.ty, span).node;
        // An unsigned difference never exceeds the maximum.
        if signed || op != BinaryOp::Sub {
            let wide = self.push_const(Bits::from_bigint(&max, exact_width), span);
            let above = self.push(NodeKind::Binary(less, wide, exact.node), 1, span);
            let narrow = self.push_const(Bits::from_bigint(&max, width), span);
            result = self.push(
                NodeKind::Mux {
                    select: above,
                    then: narrow,
                    otherwise: result,
                },
                width,
                span,
            );
        }
        // Only a signed result can fall below the minimum.
        if exact_signed {
            let wide = self.push_const(Bits::from_bigint(&min, exact_width), span);
            let below = self.push(NodeKind::Binary(less, exact.node, wide), 1, span);
            let narrow = self.push_const(Bits::from_bigint(&min, width), span);
            result = self.push(
                NodeKind::Mux {
                    select: below,
                    then: narrow,
                    otherwise: result,
                },
                width,
                span,
            );
        }
        Ok(Value {
            node: result,
            ty: left.ty,
        })
    }

    /// `x.to_index::<N>()`: `x` as an `Index<N>`, poison where `x` is `N` or more.
    fn lower_to_index(
        &mut self,
        span: Span,
        receiver: &ast::Expr,
        bound: u32,
    ) -> ElabResult<Value> {
        if bound < 2 {
            return Err(error(ElabErrorKind::InvalidIndexBound(bound), span));
        }
        let ty = Ty::Index(bound);
        let index_width = ty.width();

        let receiver = self.lower_expr(receiver, None)?;
        let width = unsigned_width(receiver, span)?;

        // Every value is below the bound: only the width changes.
        if width < 32 && (1u64 << width) <= u64::from(bound) {
            return Ok(Value {
                node: self.extend(receiver, index_width, span),
                ty,
            });
        }

        // The bound itself may need one bit more than the index.
        let compare_width = width.max(index_width + 1);
        let x = self.extend(receiver, compare_width, span);
        let limit = self.push_const(Bits::from_u64(u64::from(bound), compare_width), span);
        let in_range = self.push(NodeKind::Binary(BinaryOp::LtU, x, limit), 1, span);
        let value = self.slice(receiver, 0, ty, span).node;
        let poison = self.push(NodeKind::Poison, index_width, span);
        Ok(self.push_value(
            NodeKind::Mux {
                select: in_range,
                then: value,
                otherwise: poison,
            },
            ty,
            span,
        ))
    }

    /// `value[index]` with a hardware `index`. A comptime array takes
    /// `expected` as its element type.
    fn lower_index(
        &mut self,
        span: Span,
        value: &ast::Expr,
        index: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        if let Some(element) = self.lower_element_read(value, index, span)? {
            return Ok(element);
        }
        // A value is evaluated once. Integers keep their written widths, which
        // `lower_expr` reads from the expression.
        let value = match (evaluate(value, self.names())?, expected) {
            (Eval::Value(Comptime::Array(elements)), Some(element)) => {
                let length = u32::try_from(elements.len()).expect("an array length fits");
                let ty = array_type(element, length, value.span)?;
                self.lower_comptime(&Comptime::Array(elements), Some(ty), value.span)?
            }
            (Eval::Value(evaluated), _) if !holds_integer(&evaluated) => {
                self.lower_comptime(&evaluated, None, value.span)?
            }
            _ => self.lower_expr(value, None)?,
        };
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

    /// The part of `value` at bit `lo`, of type `ty`, labelled with `step`.
    /// A part of a labelled part is read from the value that part is read
    /// from, under both steps.
    pub(super) fn part_read(
        &mut self,
        value: Value,
        lo: u32,
        ty: Ty,
        step: &str,
        label: fn(Symbol) -> Label,
        span: Span,
    ) -> Value {
        if lo == 0 && ty.width() == value.ty.width() {
            let node = value.node;
            return Value { node, ty };
        }

        let outer = &self.nodes[value.node.0 as usize];
        let (from, lo, path) = match (&outer.label, outer.kind) {
            (
                Some(Label::Field(path) | Label::Element(path)),
                NodeKind::Slice {
                    value: from,
                    lo: base,
                },
            ) => (from, base + lo, format!("{path}_{step}")),
            _ => (value.node, lo, step.to_string()),
        };

        let read = self.push_value(NodeKind::Slice { value: from, lo }, ty, span);
        self.nodes[read.node.0 as usize].label = Some(label(Symbol::from(path.as_str())));
        read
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
            if !matches!(operand.ty, Ty::U(_) | Ty::Bool) {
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
                let Some(amount) = u64::try_from(&amount)
                    .ok()
                    .filter(|amount| *amount < u64::from(width))
                else {
                    let kind = ElabErrorKind::ShiftOutOfRange {
                        amount,
                        ty: Some(value.ty),
                    };
                    return Err(error(kind, amount_expr.span));
                };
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

    /// `P { x: a, y: b }`: the fields concatenated, first field on top. `E::V { x: a }` is an enum value.
    fn lower_struct_literal(
        &mut self,
        path: &ast::Path,
        inits: &[ast::FieldInit],
        span: Span,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        if let Some((named, index)) = variant_path(path, &self.elaborator.types, self.names())? {
            let written = Written::Struct(inits);
            return self.lower_variant(named, index, written, path, span, expected);
        }

        let named = struct_named(path, &self.elaborator.types, self.names())?;
        self.with_inferred(|lowerer| {
            let ty = match named {
                Named::Type(ty) => ty,
                Named::Generic(generic) => {
                    let parts = generic.struct_parts(inits);
                    lowerer.infer_literal(generic, &parts, expected, span)?
                }
            };
            let fields = ty.parts().expect("a struct has parts");

            let mut value: Option<Value> = None;
            for (init, field) in struct_inits(&fields, ty, inits, span)?
                .into_iter()
                .zip(&fields)
            {
                let part = lowerer.lower_part(&init.value, field.ty)?;
                value = Some(match value {
                    Some(high) => lowerer.concat(high, part, span),
                    None => part,
                });
            }

            let node = value.expect("a struct has at least one field").node;
            Ok(Value { node, ty })
        })
    }

    /// `(a, b)`: the elements concatenated, first element on top.
    fn lower_tuple(
        &mut self,
        elements: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        if elements.is_empty() {
            let empty = ElabErrorKind::NotPackable(Symbol::from("()"));
            return Err(error(empty, span));
        }

        let expected: Vec<Option<Ty>> = match expected {
            Some(ty @ Ty::Tuple { .. }) => {
                let parts = ty.parts().expect("a tuple has parts");
                if parts.len() == elements.len() {
                    parts.into_iter().map(|part| Some(part.ty)).collect()
                } else {
                    vec![None; elements.len()]
                }
            }
            _ => vec![None; elements.len()],
        };

        let mut types = Vec::new();
        let mut value: Option<Value> = None;
        for (element, expected) in elements.iter().zip(expected) {
            let part = self.lower_expr(element, expected)?;
            types.push(part.ty);
            value = Some(match value {
                Some(high) => self.concat(high, part, span),
                None => part,
            });
        }

        let ty = tuple_type(types, span)?;
        let node = value.expect("a tuple has at least one element").node;
        Ok(Value { node, ty })
    }

    /// The part of `ty` that `field` names.
    pub(super) fn part(&self, ty: Ty, field: &Spanned<ast::FieldName>) -> ElabResult<Part> {
        let unknown = |name: Symbol, label: String| {
            error(ElabErrorKind::UnknownName(name), field.span).with_label(field.span, label)
        };
        match (&field.value, ty) {
            (ast::FieldName::Named(name), Ty::Struct { .. }) => ty
                .parts()
                .expect("a struct has parts")
                .into_iter()
                .find(|part| part.name.as_ref() == Some(name))
                .ok_or_else(|| unknown(name.clone(), format!("`{ty}` has no field `{name}`"))),
            (ast::FieldName::Index(index), Ty::Tuple { .. }) => {
                let parts = ty.parts().expect("a tuple has parts");
                parts.get(*index as usize).cloned().ok_or_else(|| {
                    error(
                        ElabErrorKind::IndexOutOfRange {
                            index: i128::from(*index),
                            of: Symbol::from(ty.to_string().as_str()),
                        },
                        field.span,
                    )
                })
            }
            (ast::FieldName::Named(name), _) => Err(unknown(
                name.clone(),
                format!("`{ty}` has no field `{name}`"),
            )),
            (ast::FieldName::Index(index), _) => Err(unknown(
                Symbol::from(index.to_string().as_str()),
                format!("`{ty}` has no element `{index}`"),
            )),
        }
    }

    /// `p.x` or `t.0`: that part's bits.
    fn lower_field(
        &mut self,
        base: &ast::Expr,
        field: &Spanned<ast::FieldName>,
        span: Span,
    ) -> ElabResult<Value> {
        if let Some((domain, DomainField::Asserted)) = domain_field(base, field, self.names())? {
            return Ok(self.lower_in_reset(domain, span));
        }
        if let Some(part) = self.lower_part_read(base, field)? {
            return Ok(part);
        }
        let value = self.lower_expr(base, None)?;
        let part = self.part(value.ty, field)?;
        let step = match &field.value {
            ast::FieldName::Named(name) => name.to_string(),
            ast::FieldName::Index(index) => index.to_string(),
        };
        Ok(self.part_read(value, part.lo, part.ty, &step, Label::Field, span))
    }

    /// `D.in_reset`: whether `domain`'s reset is asserted. A domain without
    /// a reset is never in reset.
    fn lower_in_reset(&mut self, domain: DomainId, span: Span) -> Value {
        let polarity = self.elaborator.domains.get(domain).reset.as_ref();
        let Some(polarity) = polarity.map(|reset| reset.polarity) else {
            let node = self.push_const(Bits::from_u64(0, 1), span);
            return Value { node, ty: Ty::Bool };
        };
        let level = self.push(NodeKind::Reset(domain), 1, span);
        let node = match polarity {
            ResetPolarity::High => level,
            ResetPolarity::Low => self.push(NodeKind::Not(level), 1, span),
        };
        Value { node, ty: Ty::Bool }
    }

    /// `T::from_bits(x)`: `x` as a `T`, with each out-of-range `Index` part and invalid enum tag poison.
    fn lower_from_bits(
        &mut self,
        path: &[ast::Ident],
        generic_arguments: &[GenericArg],
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<Value> {
        let ty = from_bits_type(path, self.names())?;
        let argument = from_bits_argument(generic_arguments, arguments, span)?;
        self.lower_reinterpret(ty, argument, span)
    }

    /// `bits` as a `ty`, with each out-of-range `Index` part and invalid enum tag poison.
    fn lower_reinterpret(&mut self, ty: Ty, bits: &ast::Expr, span: Span) -> ElabResult<Value> {
        let layout = Ty::U(ty.width());
        let x = self.lower_expr(bits, Some(layout))?;
        if let Ty::U(actual) = x.ty
            && actual != ty.width()
        {
            let kind = ElabErrorKind::WidthMismatch {
                expected: ty.width(),
                actual,
                ty: Some(ty),
            };
            return Err(error(kind, span));
        }
        self.expect_type(x, layout, bits.span)?;
        let node = self.valid_parts(Value { node: x.node, ty }, span);
        Ok(Value { node, ty })
    }

    /// `value` with each `Index<N>` part that holds N or more replaced by
    /// poison, each enum with an invalid tag poison, and enum padding cleared.
    fn valid_parts(&mut self, value: Value, span: Span) -> NodeId {
        if !needs_check(value.ty) {
            return value.node;
        }

        match value.ty {
            Ty::Enum { .. } => {
                let definition = value.ty.as_enum().expect("an enum type");
                let tag = self.tag_of(value, span);

                // A tag that is no variant's is poison.
                let mut result = self.push(NodeKind::Poison, value.ty.width(), span);
                for index in (0..definition.variants.len()).rev() {
                    let parts: Vec<Value> = definition
                        .parts(index)
                        .into_iter()
                        .map(|part| {
                            let piece = self.slice(value, part.lo, part.ty, span);
                            Value {
                                node: self.valid_parts(piece, span),
                                ty: part.ty,
                            }
                        })
                        .collect();
                    let normalized = self.variant_value(value.ty, index, &parts, span);
                    let expected = self.push_tag(value.ty, index, span);
                    let select =
                        self.push(NodeKind::Binary(BinaryOp::Eq, tag.node, expected), 1, span);
                    result = self.push(
                        NodeKind::Mux {
                            select,
                            then: normalized.node,
                            otherwise: result,
                        },
                        value.ty.width(),
                        span,
                    );
                }
                result
            }
            Ty::Index(bound) => {
                let width = value.ty.width();
                let x = self.extend(value, width + 1, span);
                let limit = self.push_const(Bits::from_u64(u64::from(bound), width + 1), span);
                let in_range = self.push(NodeKind::Binary(BinaryOp::LtU, x, limit), 1, span);
                let poison = self.push(NodeKind::Poison, width, span);
                self.push(
                    NodeKind::Mux {
                        select: in_range,
                        then: value.node,
                        otherwise: poison,
                    },
                    width,
                    span,
                )
            }
            Ty::Array { .. } => {
                let array = value.ty.as_array().expect("an array type");
                let width = array.element.width();

                // Element 0 is lowest, so concatenate from the last element down.
                let mut result: Option<Value> = None;
                for index in (0..array.length).rev() {
                    let element = self.slice(value, index * width, array.element, span);
                    let element = Value {
                        node: self.valid_parts(element, span),
                        ty: array.element,
                    };
                    result = Some(match result {
                        Some(high) => self.concat(high, element, span),
                        None => element,
                    });
                }
                result.expect("an array has at least one element").node
            }
            _ => {
                let mut result: Option<Value> = None;
                for part in value.ty.parts().expect("a tuple or struct") {
                    let piece = self.slice(value, part.lo, part.ty, span);
                    let piece = Value {
                        node: self.valid_parts(piece, span),
                        ty: part.ty,
                    };
                    result = Some(match result {
                        Some(high) => self.concat(high, piece, span),
                        None => piece,
                    });
                }
                result.expect("a tuple or struct has parts").node
            }
        }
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

/// The number of arguments of built-in method `method` on a value, or
/// `None` if there is no such method. `read` and `write` are memory methods.
pub(super) fn value_method_arity(method: &str) -> Option<usize> {
    match method {
        "trunc" | "sign_extend" | "bits" | "signed" | "reinterpret" | "to_index" | "any"
        | "all" | "parity" | "reverse" => Some(0),
        "sat_add" | "sat_sub" | "sat_mul" => Some(1),
        _ => None,
    }
}

/// Checks the arguments of a call at `span` to built-in method `method`,
/// which has no named parameters.
pub(super) fn check_method_arguments(
    method: &Symbol,
    arguments: &[ast::Argument],
    span: Span,
) -> ElabResult<()> {
    let count = value_method_arity(method.as_str()).expect("a built-in method");
    if let Some(name) = arguments.iter().find_map(|argument| argument.name.as_ref()) {
        return Err(error(
            ElabErrorKind::UnknownName(name.value.clone()),
            name.span,
        ));
    }
    if arguments.len() != count {
        return Err(error(
            ElabErrorKind::ArgumentCount {
                callee: method.clone(),
                expected: count,
                found: arguments.len(),
            },
            span,
        ));
    }
    Ok(())
}

/// `InvalidGenericArgument` for generic arguments given to `method`, which takes none.
pub(super) fn no_generic_arguments(method: &Symbol, span: Span) -> ElabError {
    error(
        ElabErrorKind::InvalidGenericArgument(GenericProblem::TooMany {
            module: method.clone(),
            count: 0,
        }),
        span,
    )
}

/// The one generic argument of `trunc`, `sign_extend` or `to_index`, a
/// width or a bound: written, else inferred from `expected`.
pub(super) fn method_width(
    method: &Symbol,
    generic_arguments: &[GenericArg],
    expected: Option<Ty>,
    names: Names,
    span: Span,
) -> ElabResult<u32> {
    let (parameter, inferred) = match method.as_str() {
        "to_index" => (
            "N",
            expected.and_then(|ty| match ty {
                Ty::Index(bound) => Some(bound),
                _ => None,
            }),
        ),
        _ => (
            "M",
            expected.and_then(|ty| match ty {
                Ty::U(width) | Ty::S(width) => Some(width),
                _ => None,
            }),
        ),
    };
    match (generic_arguments, inferred) {
        ([argument], _) => width_argument(argument, names, method.as_str()),
        ([], Some(inferred)) => Ok(inferred),
        ([], None) => Err(uninferred(&Symbol::from(parameter), span)),
        ([_, extra, ..], _) => Err(one_generic_argument(method.as_str(), extra)),
    }
}

/// The type `x.reinterpret::<T>()` gives: written, else the expected type.
pub(super) fn reinterpret_type(
    generic_arguments: &[GenericArg],
    expected: Option<Ty>,
    names: Names,
    span: Span,
) -> ElabResult<Ty> {
    let parameter = Symbol::from("T");
    match (generic_arguments, expected) {
        ([argument], _) => type_argument(&parameter, argument, names, false),
        ([], Some(expected)) => Ok(expected),
        ([], None) => Err(uninferred(&parameter, span)),
        ([_, extra, ..], _) => Err(one_generic_argument("reinterpret", extra)),
    }
}

/// `InvalidGenericArgument` at `extra`, an argument past the one `method` takes.
fn one_generic_argument(method: &str, extra: &GenericArg) -> ElabError {
    let problem = GenericProblem::TooMany {
        module: Symbol::from(method),
        count: 1,
    };
    error(
        ElabErrorKind::InvalidGenericArgument(problem),
        argument_span(extra),
    )
}

/// The segments that name `T` if `target` is `T::from_bits`, the built-in.
/// A function named `from_bits` hides it, and so does a variant, which
/// the caller looks for first.
pub(super) fn from_bits_path<'e>(
    target: &'e ast::Expr,
    names: Names,
) -> ElabResult<Option<&'e [ast::Ident]>> {
    let ExprKind::Path(path) = &target.kind else {
        return Ok(None);
    };
    let [ty @ .., function] = path.segments.as_slice() else {
        return Ok(None);
    };
    if ty.is_empty() || function.value.as_str() != "from_bits" {
        return Ok(None);
    }
    if super::comptime::callee(target, names)?.is_some() {
        return Ok(None);
    }
    Ok(Some(ty))
}

/// The type `T` that `T::from_bits` names with `path`, the segments before `from_bits`.
pub(super) fn from_bits_type(path: &[ast::Ident], names: Names) -> ElabResult<Ty> {
    let unknown =
        |name: &ast::Ident| error(ElabErrorKind::UnknownName(name.value.clone()), name.span);
    Ok(match path {
        [name] => {
            if names.params.ty(&name.value).is_none()
                && let Some(key) = names.item(name)?
            {
                names.types.not_interface(&key, name)?;
            }
            named_type(name, &[], name.span, names)?.ok_or_else(|| unknown(name))?
        }
        _ => match names.segments_item(path)? {
            Some(item) if item.rest.is_empty() => {
                let name = item.name;
                names.types.not_interface(&item.key, name)?;
                let resolved = names
                    .types
                    .resolve(&item.key, name, &[], name.span, names)?;
                resolved.ok_or_else(|| unknown(name))?
            }
            Some(item) => return Err(unknown(&item.rest[0])),
            None => return Err(unknown(&path[0])),
        },
    })
}

/// The one argument of a call at `span` to `T::from_bits`, which takes no generic arguments.
pub(super) fn from_bits_argument<'e>(
    generic_arguments: &[GenericArg],
    arguments: &'e [ast::Argument],
    span: Span,
) -> ElabResult<&'e ast::Expr> {
    let callee = Symbol::from("from_bits");
    if !generic_arguments.is_empty() {
        return Err(no_generic_arguments(&callee, span));
    }
    if let Some(name) = arguments.iter().find_map(|argument| argument.name.as_ref()) {
        return Err(error(
            ElabErrorKind::UnknownName(name.value.clone()),
            name.span,
        ));
    }
    match arguments {
        [argument] => Ok(&argument.value),
        _ => Err(error(
            ElabErrorKind::ArgumentCount {
                callee,
                expected: 1,
                found: arguments.len(),
            },
            span,
        )),
    }
}

/// `NotCallable` for calling `target`, at `span`, which is neither a
/// function, a module, a pipeline nor a method.
fn not_callable(name: Option<&ast::Ident>, span: Span) -> ElabError {
    error(
        ElabErrorKind::NotCallable(name.map(|name| name.value.clone())),
        span,
    )
}
