use std::collections::{HashMap, HashSet};

use crate::ast::{self, BinaryOperator, ExprKind, GenericArg, StmtKind, TypeKind, UnaryOperator};
use crate::ir::{self, BinaryOp, Module, Node, NodeId, NodeKind, Output, Port};
use crate::lexer::{IntLiteral, Symbol};
use crate::source::Span;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{kind}")]
pub struct ElabError {
    pub kind: ElabErrorKind,
    pub span: Span,
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ElabErrorKind {
    #[error("not supported yet: {0}")]
    Unsupported(&'static str),
    #[error("unknown name `{0}`")]
    UnknownName(Symbol),
    #[error("`{0}` is assigned more than once")]
    MultipleDrivers(Symbol),
    #[error("output `{0}` is never assigned")]
    UndrivenOutput(Symbol),
    #[error("`{0}` cannot be assigned")]
    NotAssignable(Symbol),
    #[error("expected {expected}, found {actual}")]
    TypeMismatch { expected: Ty, actual: Ty },
    #[error("expected an integer, found {0}")]
    NotInteger(Ty),
    #[error("logical operators need bool operands, found {0}")]
    NotBool(Ty),
    #[error("cannot cast {from} to {to}")]
    InvalidCast { from: Ty, to: Ty },
    #[error("cannot truncate {from} to {width} bits")]
    InvalidTruncation { from: Ty, width: u32 },
    #[error("an integer literal cannot be a bool; use true or false")]
    IntegerAsBool,
    #[error("cannot mix {left} and {right}{}", widen_hint(*.left, *.right))]
    SignednessMismatch { left: Ty, right: Ty },
    #[error("literal does not fit in {ty}")]
    LiteralOutOfRange { ty: Ty },
    #[error("cannot infer the width of this literal")]
    UnsizedLiteral,
    #[error("`{0}` is defined more than once")]
    DuplicateName(Symbol),
    #[error("combinational loop through {} nodes", path.len())]
    CombinationalLoop { path: Vec<Span> },
}

pub type ElabResult<T> = Result<T, ElabError>;

fn error(kind: ElabErrorKind, span: Span) -> ElabError {
    ElabError { kind, span }
}

fn unsupported(what: &'static str, span: Span) -> ElabError {
    error(ElabErrorKind::Unsupported(what), span)
}

/// Signed can't be cast to unsigned, so suggest widening the unsigned side.
/// A `u<64>` has no wider signed type.
fn widen_hint(left: Ty, right: Ty) -> String {
    match (left, right) {
        (Ty::U(width), _) | (_, Ty::U(width)) if width < 64 => {
            format!("; widen the unsigned side with `as s<{}>`", width + 1)
        }
        _ => String::new(),
    }
}

struct OutputSlot {
    name: Symbol,
    ty: Ty,
    node: NodeId,
    driven: bool,
    span: Span,
}

#[derive(Debug, Clone, Copy)]
enum Binding {
    Value(Value),
    Let(usize),
}

#[derive(Debug, Clone, Copy)]
enum LetState {
    Pending,
    InProgress { wire: Option<Value> },
    Done(Value),
}

#[derive(Debug, Clone, Copy)]
struct PendingLet<'a> {
    name: &'a ast::Ident,
    ty: Option<&'a ast::Type>,
    value: &'a ast::Expr,
    state: LetState,
}

#[derive(Default)]
struct Lowerer<'a> {
    nodes: Vec<Node>,
    scope: HashMap<Symbol, Binding>,
    outputs: Vec<OutputSlot>,
    assigned_next: HashSet<NodeId>,
    lets: Vec<PendingLet<'a>>,
    let_stack: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Bool,
    U(u32),
    S(u32),
}

impl Ty {
    pub fn width(self) -> u32 {
        match self {
            Self::Bool => 1,
            Self::U(width) | Self::S(width) => width,
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Self::S(_))
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool => f.write_str("bool"),
            Self::U(width) => write!(f, "u<{width}>"),
            Self::S(width) => write!(f, "s<{width}>"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Value {
    node: NodeId,
    ty: Ty,
}

pub fn lower_module(item: &ast::ModuleItem) -> ElabResult<Module> {
    let signature = &item.signature;
    if !signature.generics.is_empty() {
        return Err(unsupported("generic modules", signature.name.span));
    }

    let mut lowerer = Lowerer::default();

    let mut inputs = Vec::new();
    for (index, port) in signature.inputs.iter().enumerate() {
        let ty = lower_type(&port.ty)?;
        let node = lowerer.push(NodeKind::Input(index), ty.width(), port.span);

        lowerer.define(&port.name, Binding::Value(Value { node, ty }))?;
        inputs.push(Port {
            name: port.name.value.clone(),
            width: ty.width(),
            signed: ty.is_signed(),
        });
    }

    for port in &signature.outputs {
        let ty = lower_type(&port.ty)?;
        let wire = lowerer.push_placeholder_wire(ty, port.span);

        lowerer.define(&port.name, Binding::Value(wire))?;
        lowerer.outputs.push(OutputSlot {
            name: port.name.value.clone(),
            ty,
            node: wire.node,
            driven: false,
            span: port.span,
        });
    }

    for statement in &item.body.statements {
        lowerer.declare(statement)?;
    }

    for statement in &item.body.statements {
        lowerer.connect(statement)?;
    }

    for index in 0..lowerer.lets.len() {
        lowerer.force_let(index)?;
    }

    if let Some(tail) = &item.body.tail {
        return Err(unsupported(
            "a value at the end of a module body",
            tail.span,
        ));
    }

    let mut outputs = vec![];

    for slot in lowerer.outputs {
        if !slot.driven {
            return Err(error(ElabErrorKind::UndrivenOutput(slot.name), slot.span));
        }

        outputs.push(Output {
            name: slot.name,
            width: slot.ty.width(),
            signed: slot.ty.is_signed(),
            driver: slot.node,
        });
    }

    let order = ir::schedule(&lowerer.nodes).map_err(|cycle| {
        let path: Vec<Span> = cycle
            .iter()
            .map(|id| lowerer.nodes[id.0 as usize].span)
            .collect();
        let span = path[0];
        error(ElabErrorKind::CombinationalLoop { path }, span)
    })?;

    Ok(Module {
        name: signature.name.value.clone(),
        inputs,
        outputs,
        nodes: lowerer.nodes,
        order,
    })
}

fn lower_type(ty: &ast::Type) -> ElabResult<Ty> {
    let TypeKind::Path { path, arguments } = &ty.kind else {
        return Err(unsupported("this kind of type", ty.span));
    };
    let Some(name) = path.as_single() else {
        return Err(unsupported("qualified type names", ty.span));
    };

    match (name.value.as_str(), arguments.as_slice()) {
        ("bool", []) => Ok(Ty::Bool),
        (
            prefix @ ("u" | "s"),
            [
                GenericArg::Const(ast::Expr {
                    kind: ExprKind::Int(literal),
                    ..
                }),
            ],
        ) => integer(prefix == "s", literal_width(literal, ty.span)?, ty.span),
        _ => Err(unsupported("types other than bool, u<N> and s<N>", ty.span)),
    }
}

fn constant(expr: &ast::Expr, ty: Ty) -> ElabResult<u64> {
    if let ExprKind::Bool(value) = &expr.kind {
        return if ty == Ty::Bool {
            Ok(u64::from(*value))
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

fn literal_u64(literal: &IntLiteral) -> Option<u64> {
    match literal.value.to_u64_digits().as_slice() {
        [] => Some(0),
        [value] => Some(*value),
        _ => None,
    }
}

fn literal_width(literal: &IntLiteral, span: Span) -> ElabResult<u32> {
    literal_u64(literal)
        .and_then(|width| u32::try_from(width).ok())
        .ok_or_else(|| unsupported("this width", span))
}

/// `5` or `-5`.
fn integer_literal(expr: &ast::Expr) -> Option<(&IntLiteral, bool)> {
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
fn literal_bits(literal: &IntLiteral, negative: bool, ty: Ty, span: Span) -> ElabResult<u64> {
    if ty == Ty::Bool {
        return Err(error(ElabErrorKind::IntegerAsBool, span));
    }

    let out_of_range = || error(ElabErrorKind::LiteralOutOfRange { ty }, span);
    let magnitude = literal_u64(literal).ok_or_else(out_of_range)?;
    let value = if negative {
        -i128::from(magnitude)
    } else {
        i128::from(magnitude)
    };
    if !ir::value_range(ty.width(), ty.is_signed()).contains(&value) {
        return Err(out_of_range());
    }

    Ok((value as u64) & ir::mask(ty.width()))
}

fn integer(signed: bool, width: u32, span: Span) -> ElabResult<Ty> {
    if !(1..=64).contains(&width) {
        return Err(unsupported("widths outside 1..=64", span));
    }
    Ok(if signed { Ty::S(width) } else { Ty::U(width) })
}

fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single()
        .ok_or_else(|| unsupported("qualified names", path.span))
}

/// An integer's signedness and width.
fn integer_parts(value: Value, span: Span) -> ElabResult<(bool, u32)> {
    match value.ty {
        Ty::U(width) => Ok((false, width)),
        Ty::S(width) => Ok((true, width)),
        Ty::Bool => Err(error(ElabErrorKind::NotInteger(Ty::Bool), span)),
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

impl<'a> Lowerer<'a> {
    fn push(&mut self, kind: NodeKind, width: u32, span: Span) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node { kind, width, span });
        id
    }

    fn define(&mut self, name: &ast::Ident, binding: Binding) -> ElabResult<()> {
        if self.scope.insert(name.value.clone(), binding).is_some() {
            return Err(error(
                ElabErrorKind::DuplicateName(name.value.clone()),
                name.span,
            ));
        }
        Ok(())
    }

    fn declare(&mut self, statement: &'a ast::Stmt) -> ElabResult<()> {
        match &statement.kind {
            StmtKind::Reg { name, ty, init } => self.declare_register(statement, name, ty, init),
            StmtKind::Let { pattern, ty, value } => {
                let ast::PatternKind::Path(path) = &pattern.kind else {
                    return Err(unsupported("destructuring let", pattern.span));
                };

                let name = single_name(path)?;

                let Some(value) = value else {
                    return Err(unsupported("let without a value", statement.span));
                };

                let index = self.lets.len();
                self.lets.push(PendingLet {
                    name,
                    ty: ty.as_ref(),
                    value,
                    state: LetState::Pending,
                });
                self.define(name, Binding::Let(index))
            }

            _ => Ok(()),
        }
    }

    fn declare_register(
        &mut self,
        statement: &ast::Stmt,
        name: &ast::Ident,
        ty: &ast::Type,
        init: &Option<ast::Expr>,
    ) -> ElabResult<()> {
        let ty = lower_type(ty)?;
        let Some(init) = init else {
            return Err(unsupported(
                "registers without a reset value",
                statement.span,
            ));
        };
        let init = constant(init, ty)?;

        // Reads itself as `next`, so it holds unless `.next` is assigned.
        let node = NodeId(self.nodes.len() as u32);
        self.push(
            NodeKind::Reg { init, next: node },
            ty.width(),
            statement.span,
        );
        self.define(name, Binding::Value(Value { node, ty }))
    }

    fn connect(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        match &statement.kind {
            StmtKind::Reg { .. } | StmtKind::Let { .. } => Ok(()),
            StmtKind::Assign { target, value } => self.lower_assign(target, value),
            _ => Err(unsupported("this statement", statement.span)),
        }
    }

    fn push_value(&mut self, kind: NodeKind, ty: Ty, span: Span) -> Value {
        let node = self.push(kind, ty.width(), span);
        Value { node, ty }
    }

    fn push_placeholder_wire(&mut self, ty: Ty, span: Span) -> Value {
        let id = NodeId(self.nodes.len() as u32);
        self.push_value(NodeKind::Wire { driver: id }, ty, span)
    }

    fn expect_type(&self, value: Value, expected: Ty, span: Span) -> ElabResult<()> {
        if value.ty == expected {
            Ok(())
        } else {
            Err(error(
                ElabErrorKind::TypeMismatch {
                    expected,
                    actual: value.ty,
                },
                span,
            ))
        }
    }

    fn lookup(&mut self, name: &ast::Ident) -> ElabResult<Value> {
        match self.scope.get(&name.value).copied() {
            Some(Binding::Value(value)) => Ok(value),
            Some(Binding::Let(index)) => self.force_let(index),
            None => Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            )),
        }
    }

    fn force_let(&mut self, index: usize) -> ElabResult<Value> {
        let pending = self.lets[index];
        match pending.state {
            LetState::Done(wire) => return Ok(wire),
            LetState::InProgress { wire: Some(wire) } => return Ok(wire),
            LetState::InProgress { wire: None } => return Err(self.let_loop(index)),
            LetState::Pending => {}
        }

        let wire = match pending.ty {
            Some(ty) => Some(self.push_placeholder_wire(lower_type(ty)?, pending.name.span)),
            None => None,
        };
        self.lets[index].state = LetState::InProgress { wire };
        self.let_stack.push(index);

        let value = self.lower_expr(pending.value, wire.map(|wire| wire.ty));
        self.let_stack.pop();
        let value = value?;

        let wire = match wire {
            Some(wire) => {
                self.expect_type(value, wire.ty, pending.value.span)?;
                self.nodes[wire.node.0 as usize].kind = NodeKind::Wire { driver: value.node };
                wire
            }
            None => self.push_value(
                NodeKind::Wire { driver: value.node },
                value.ty,
                pending.name.span,
            ),
        };

        self.lets[index].state = LetState::Done(wire);
        Ok(wire)
    }

    fn let_loop(&self, index: usize) -> ElabError {
        let start = self
            .let_stack
            .iter()
            .position(|&other| other == index)
            .expect("an in-progress let is on the stack");
        let path: Vec<Span> = self.let_stack[start..]
            .iter()
            .map(|&other| self.lets[other].name.span)
            .collect();
        let span = path[0];
        error(ElabErrorKind::CombinationalLoop { path }, span)
    }

    fn lower_assign(&mut self, target: &ast::Expr, value: &ast::Expr) -> ElabResult<()> {
        match &target.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                let Some(index) = self.outputs.iter().position(|slot| slot.name == name.value)
                else {
                    return Err(error(
                        ElabErrorKind::NotAssignable(name.value.clone()),
                        name.span,
                    ));
                };
                if self.outputs[index].driven {
                    return Err(error(
                        ElabErrorKind::MultipleDrivers(name.value.clone()),
                        target.span,
                    ));
                }
                self.outputs[index].driven = true;

                let wire = self.outputs[index].node;
                let ty = self.outputs[index].ty;
                let driver = self.lower_expr(value, Some(ty))?;
                self.expect_type(driver, ty, value.span)?;
                self.nodes[wire.0 as usize].kind = NodeKind::Wire {
                    driver: driver.node,
                };
                Ok(())
            }
            ExprKind::Field {
                value: register,
                field,
            } => {
                let is_next = matches!(
                    &field.value,
                    ast::FieldName::Named(name) if name.as_str() == "next"
                );
                let ExprKind::Path(path) = &register.kind else {
                    return Err(unsupported("this assignment target", target.span));
                };
                if !is_next {
                    return Err(unsupported("assigning to fields", target.span));
                }

                let name = single_name(path)?;
                let register = self.lookup(name)?;
                let NodeKind::Reg { init, .. } = self.nodes[register.node.0 as usize].kind else {
                    return Err(error(
                        ElabErrorKind::NotAssignable(name.value.clone()),
                        name.span,
                    ));
                };
                if !self.assigned_next.insert(register.node) {
                    return Err(error(
                        ElabErrorKind::MultipleDrivers(name.value.clone()),
                        target.span,
                    ));
                }

                let next = self.lower_expr(value, Some(register.ty))?;
                self.expect_type(next, register.ty, value.span)?;
                self.nodes[register.node.0 as usize].kind = NodeKind::Reg {
                    init,
                    next: next.node,
                };
                Ok(())
            }
            _ => Err(unsupported("this assignment target", target.span)),
        }
    }

    fn lower_expr(&mut self, expr: &ast::Expr, expected: Option<Ty>) -> ElabResult<Value> {
        match &expr.kind {
            ExprKind::Path(path) => self.lookup(single_name(path)?),
            ExprKind::Bool(value) => {
                Ok(self.push_value(NodeKind::Const(u64::from(*value)), Ty::Bool, expr.span))
            }
            ExprKind::Int(literal) => self.lower_literal(literal, false, expected, expr.span),
            ExprKind::Parenthesized(inner) => self.lower_expr(inner, expected),
            ExprKind::Unary {
                operator: UnaryOperator::Not,
                operand,
            } => {
                let operand = self.lower_expr(operand, expected)?;
                Ok(self.push_value(NodeKind::Not(operand.node), operand.ty, expr.span))
            }
            ExprKind::Unary {
                operator: UnaryOperator::Negate,
                operand,
            } => match integer_literal(expr) {
                Some((literal, negative)) => {
                    self.lower_literal(literal, negative, expected, expr.span)
                }
                None => self.lower_negation(operand, expr.span),
            },
            ExprKind::Binary {
                left,
                operator,
                right,
            } => self.lower_binary(expr.span, left, *operator, right, expected),
            ExprKind::Cast { value, ty } => self.lower_cast(expr.span, value, ty),
            ExprKind::Call { callee, arguments } => self.lower_call(expr.span, callee, arguments),
            ExprKind::Block(block) => self.lower_value_block(block, expected),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let Some(otherwise) = else_branch else {
                    return Err(unsupported("if without else as a value", expr.span));
                };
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
            _ => Err(unsupported("this expression", expr.span)),
        }
    }

    fn lower_literal(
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
        Ok(self.push_value(NodeKind::Const(bits), ty, span))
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
                integer_parts(left, span)?;
                self.expect_type(right, left.ty, span)?;
                let op = match operator {
                    Op::WrappingAdd => BinaryOp::Add,
                    Op::WrappingSubtract => BinaryOp::Sub,
                    _ => BinaryOp::Mul,
                };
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

    fn lower_negation(&mut self, operand: &ast::Expr, span: Span) -> ElabResult<Value> {
        let operand = self.lower_expr(operand, None)?;
        let (_, width) = integer_parts(operand, span)?;
        let ty = integer(true, width + 1, span)?;
        let zero = self.push(NodeKind::Const(0), ty.width(), span);
        let operand = self.extend(operand, ty.width(), span);
        Ok(self.push_value(NodeKind::Binary(BinaryOp::Sub, zero, operand), ty, span))
    }

    /// Lowers the non-literal side first, so a literal takes its type.
    fn lower_operands(
        &mut self,
        left: &ast::Expr,
        right: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<(Value, Value)> {
        if integer_literal(left).is_some() {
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
        let (left, right, signed) = if equality && left.ty == Ty::Bool {
            self.expect_type(right, Ty::Bool, span)?;
            (left.node, right.node, false)
        } else {
            let (signed, left_width, right_width) = matching_integers(left, right, span)?;
            let width = left_width.max(right_width);
            (
                self.extend(left, width, span),
                self.extend(right, width, span),
                signed,
            )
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
    fn extend(&mut self, value: Value, width: u32, span: Span) -> NodeId {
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
        let to = lower_type(ty)?;
        if integer_literal(value).is_some() {
            return self.lower_expr(value, Some(to));
        }

        let value = self.lower_expr(value, None)?;
        let widens = match (value.ty, to) {
            (from, target) if from == target => return Ok(value),
            (Ty::U(from), Ty::U(width) | Ty::S(width)) => width > from,
            (Ty::S(from), Ty::S(width)) => width > from,
            (Ty::Bool, Ty::U(_)) => true,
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
        let ExprKind::Generic {
            target,
            arguments: generic_arguments,
        } = &callee.kind
        else {
            return Err(unsupported("calls", span));
        };
        let ExprKind::Field {
            value: receiver,
            field,
        } = &target.kind
        else {
            return Err(unsupported("calls", span));
        };

        let is_trunc = matches!(
            &field.value,
            ast::FieldName::Named(name) if name.as_str() == "trunc"
        );
        if !is_trunc || !arguments.is_empty() {
            return Err(unsupported("this method", span));
        }

        let [
            GenericArg::Const(ast::Expr {
                kind: ExprKind::Int(literal),
                ..
            }),
        ] = generic_arguments.as_slice()
        else {
            return Err(unsupported("a non-literal width", span));
        };
        let width = literal_width(literal, span)?;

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

        if width == from {
            return Ok(receiver);
        }
        if !(1..from).contains(&width) {
            return Err(invalid());
        }

        let ty = integer(signed, width, span)?;
        Ok(self.push_value(
            NodeKind::Slice {
                value: receiver.node,
                lo: 0,
            },
            ty,
            span,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{CompileError, compile};
    use crate::source::SourceId;

    /// Lowers `source`, which must lex and parse.
    fn lower_source(source: &str) -> ElabResult<Module> {
        match compile(SourceId::new(0), source) {
            Ok(module) => Ok(module),
            Err(CompileError::Elab(error)) => Err(error),
            Err(error) => panic!("source should lex and parse: {error}"),
        }
    }

    fn lower_error(source: &str) -> ElabErrorKind {
        lower_source(source)
            .expect_err("source should fail to lower")
            .kind
    }

    fn simulate(source: &str, inputs: &[u64]) -> Vec<u64> {
        let module = lower_source(source).unwrap();
        crate::sim::Simulator::new(&module).step(inputs)
    }

    /// `value` as a `width`-bit two's-complement pattern.
    fn bits(value: i64, width: u32) -> u64 {
        value as u64 & ir::mask(width)
    }

    #[test]
    fn lowers_combinational_logic() {
        let module = lower_source(
            "module Mix(a: in u<4>, b: in u<4>) -> (y: out u<4>, same: out bool) {
                y = (a ^ b) +% 1;
                same = a == b;
            }",
        )
        .unwrap();

        assert_eq!(module.outputs.len(), 2);
        assert_eq!(module.node(module.outputs[1].driver).width, 1);
    }

    #[test]
    fn rejects_double_and_missing_drivers() {
        let twice = lower_error("module M(a: in bool) -> (y: out bool) { y = a; y = a; }");
        assert!(matches!(twice, ElabErrorKind::MultipleDrivers(_)));

        let missing = lower_error("module M(a: in bool) -> (y: out bool) {}");
        assert!(matches!(missing, ElabErrorKind::UndrivenOutput(_)));
    }

    #[test]
    fn statement_order_does_not_matter() {
        let module = lower_source(
            "module M(a: in bool) -> (y: out bool, z: out bool) {
                y = !z;
                z = a;
            }",
        )
        .unwrap();

        let position = |id: NodeId| module.order.iter().position(|&other| other == id).unwrap();
        assert!(position(module.outputs[1].driver) < position(module.outputs[0].driver));
    }

    #[test]
    fn rejects_combinational_loops() {
        let error = lower_error(
            "module Loop(a: in bool) -> (x: out bool, y: out bool) {
                x = y ^ a;
                y = !x;
            }",
        );
        let ElabErrorKind::CombinationalLoop { path } = error else {
            panic!("expected a loop, got {error:?}")
        };
        assert_eq!(path.len(), 4);

        let error = lower_error("module M() -> (y: out bool) { y = y; }");
        assert!(matches!(
            error,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 1
        ));
    }

    #[test]
    fn a_register_breaks_a_loop() {
        lower_source(
            "module M() -> (count: out u<8>) {
                count = c;
                c.next = count +% 1;
                reg c: u<8> = 0;
            }",
        )
        .unwrap();
    }

    #[test]
    fn rejects_duplicate_names() {
        let error = lower_error("module M(a: in bool) -> (a: out bool) { a = a; }");
        assert!(matches!(error, ElabErrorKind::DuplicateName(_)));

        let error = lower_error("module M(a: in bool, a: in bool) -> (y: out bool) { y = a; }");
        assert!(matches!(error, ElabErrorKind::DuplicateName(_)));
    }

    #[test]
    fn lets_work_in_any_order() {
        let outputs = simulate(
            "module Mask(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
                y = sum ^ mask;
                let sum = a +% b;
                let mask: u<4> = 0b1010;
            }",
            &[3, 4],
        );
        assert_eq!(outputs, vec![(3 + 4) ^ 0b1010]);
    }

    #[test]
    fn a_let_takes_its_width_from_its_definition() {
        let error = lower_error(
            "module M() -> (y: out u<4>) {
                let unused = 5;
                y = 0;
            }",
        );
        assert_eq!(error, ElabErrorKind::UnsizedLiteral);
    }

    #[test]
    fn rejects_loops_through_lets() {
        // Unannotated: caught while lowering, because neither width is known.
        let error = lower_error(
            "module M() -> (y: out bool) {
                let p = !q;
                let q = !p;
                y = p;
            }",
        );
        assert!(matches!(
            error,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 2
        ));

        let error = lower_error(
            "module M() -> (y: out bool) {
                let p: bool = !q;
                let q: bool = !p;
                y = p;
            }",
        );
        assert!(matches!(
            error,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 4
        ));
    }

    #[test]
    fn lets_cannot_shadow() {
        let error = lower_error(
            "module M(a: in bool) -> (y: out bool) {
                let x = a;
                let x = !a;
                y = x;
            }",
        );
        assert!(matches!(error, ElabErrorKind::DuplicateName(_)));
    }

    #[test]
    fn addition_and_multiplication_grow() {
        let outputs = simulate(
            "module M(a: in u<8>, b: in u<8>) -> (sum: out u<9>, product: out u<16>) {
                sum = a + b;
                product = a * b;
            }",
            &[200, 100],
        );
        assert_eq!(outputs, vec![300, 20_000]);
    }

    #[test]
    fn a_literal_operand_takes_the_other_sides_type() {
        let outputs = simulate(
            "module M(a: in u<8>) -> (y: out u<9>, same: out bool) {
                y = a + 1;
                same = y == 256;
            }",
            &[255],
        );
        assert_eq!(outputs, vec![256, 1]);
    }

    #[test]
    fn widening_and_truncation_are_explicit() {
        let outputs = simulate(
            "module M(a: in u<8>, b: in u<4>, flag: in bool)
                -> (low: out u<4>, wide: out u<8>, bit: out u<8>) {
                low = (a + b).trunc::<4>();
                wide = b as u<8>;
                bit = flag as u<8>;
            }",
            &[15, 3, 1],
        );
        assert_eq!(outputs, vec![2, 3, 1]);
    }

    #[test]
    fn hex_literals_have_their_written_width() {
        let error = lower_error(
            "module M(a: in u<8>) -> (y: out u<8>) {
                let mask = 0xF;
                y = a & mask;
            }",
        );
        assert_eq!(
            error,
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(8),
                actual: Ty::U(4),
            }
        );
    }

    #[test]
    fn rejects_lossy_or_untyped_conversions() {
        let cases = [
            (
                "module M(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a + b; }",
                ElabErrorKind::TypeMismatch {
                    expected: Ty::U(8),
                    actual: Ty::U(9),
                },
            ),
            (
                "module M(a: in u<8>) -> (y: out u<4>) { y = a as u<4>; }",
                ElabErrorKind::InvalidCast {
                    from: Ty::U(8),
                    to: Ty::U(4),
                },
            ),
            (
                "module M(a: in u<8>) -> (y: out u<9>) { y = a.trunc::<9>(); }",
                ElabErrorKind::InvalidTruncation {
                    from: Ty::U(8),
                    width: 9,
                },
            ),
            (
                "module M(f: in bool) -> (y: out u<2>) { y = f + f; }",
                ElabErrorKind::NotInteger(Ty::Bool),
            ),
            (
                "module M() -> (y: out bool) { y = 1; }",
                ElabErrorKind::IntegerAsBool,
            ),
        ];

        for (source, expected) in cases {
            assert_eq!(lower_error(source), expected, "{source}");
        }
    }

    #[test]
    fn signed_arithmetic_grows_and_sign_extends() {
        let outputs = simulate(
            "module M(a: in s<4>, b: in s<4>) -> (
                sum: out s<5>,
                difference: out s<5>,
                product: out s<8>,
                wide: out s<8>,
                low: out s<2>,
            ) {
                sum = a + b;
                difference = a - b;
                product = a * b;
                wide = a as s<8>;
                low = b.trunc::<2>();
            }",
            &[bits(-8, 4), 7],
        );
        assert_eq!(
            outputs,
            vec![
                bits(-1, 5),
                bits(-15, 5),
                bits(-56, 8),
                bits(-8, 8),
                bits(-1, 2),
            ]
        );
    }

    #[test]
    fn unsigned_subtraction_and_negation_are_signed() {
        let outputs = simulate(
            "module M(a: in u<4>, b: in u<4>)
                -> (difference: out s<5>, negated: out s<5>, widened: out s<5>) {
                difference = a - b;
                negated = -a;
                widened = b as s<5>;
            }",
            &[3, 15],
        );
        assert_eq!(outputs, vec![bits(-12, 5), bits(-3, 5), 15]);
    }

    #[test]
    fn comparisons_follow_signedness() {
        // 0b1000 is 8 as a u<4> but -8 as an s<4>.
        let outputs = simulate(
            "module M(ua: in u<4>, ub: in u<4>, sa: in s<4>, sb: in s<4>, wide: in s<8>) -> (
                unsigned_less: out bool,
                signed_less: out bool,
                greater: out bool,
                at_least: out bool,
                extended: out bool,
            ) {
                unsigned_less = ua < ub;
                signed_less = sa < sb;
                greater = sb > sa;
                at_least = sa >= -8;
                extended = sa > wide;
            }",
            &[0b1000, 0b0111, 0b1000, 0b0111, bits(-5, 8)],
        );
        assert_eq!(outputs, vec![0, 1, 1, 1, 0]);
    }

    #[test]
    fn signed_literals_are_range_checked() {
        let outputs = simulate(
            "module M() -> (low: out s<4>, high: out s<4>, one: out s<1>, min: out s<64>) {
                low = -8;
                high = 7;
                one = -1;
                min = -9223372036854775808;
            }",
            &[],
        );
        assert_eq!(outputs, vec![bits(-8, 4), 7, 1, 1 << 63]);

        let cases = [
            (
                "module M() -> (y: out s<4>) { y = -9; }",
                ElabErrorKind::LiteralOutOfRange { ty: Ty::S(4) },
            ),
            (
                "module M() -> (y: out s<4>) { y = 8; }",
                ElabErrorKind::LiteralOutOfRange { ty: Ty::S(4) },
            ),
            (
                "module M(a: in u<4>) -> (y: out u<4>) { y = a +% -1; }",
                ElabErrorKind::LiteralOutOfRange { ty: Ty::U(4) },
            ),
            (
                "module M() -> (y: out bool) { let x = -1; y = true; }",
                ElabErrorKind::UnsizedLiteral,
            ),
            (
                "module M() -> (y: out bool) { y = 99999999999999999999999; }",
                ElabErrorKind::IntegerAsBool,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(lower_error(source), expected, "{source}");
        }
    }

    #[test]
    fn signedness_errors_suggest_a_widening_cast() {
        let message = |source| lower_source(source).unwrap_err().to_string();

        assert_eq!(
            message("module M(a: in u<4>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix u<4> and s<4>; widen the unsigned side with `as s<5>`"
        );
        assert_eq!(
            message("module M(a: in s<8>, b: in u<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix s<8> and u<4>; widen the unsigned side with `as s<5>`"
        );
        assert_eq!(
            message("module M(a: in u<64>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix u<64> and s<4>"
        );
    }

    #[test]
    fn rejects_mixed_signedness_and_lossy_signed_casts() {
        let cases = [
            (
                "module M(a: in u<4>, b: in s<4>) -> (y: out bool) { y = a < b; }",
                ElabErrorKind::SignednessMismatch {
                    left: Ty::U(4),
                    right: Ty::S(4),
                },
            ),
            (
                "module M(a: in s<4>, b: in u<4>) -> (y: out s<5>) { y = a + b; }",
                ElabErrorKind::SignednessMismatch {
                    left: Ty::S(4),
                    right: Ty::U(4),
                },
            ),
            (
                "module M(a: in u<4>) -> (y: out s<4>) { y = a as s<4>; }",
                ElabErrorKind::InvalidCast {
                    from: Ty::U(4),
                    to: Ty::S(4),
                },
            ),
            (
                "module M(a: in s<4>) -> (y: out u<8>) { y = a as u<8>; }",
                ElabErrorKind::InvalidCast {
                    from: Ty::S(4),
                    to: Ty::U(8),
                },
            ),
            (
                "module M(a: in bool) -> (y: out bool) { y = a < a; }",
                ElabErrorKind::NotInteger(Ty::Bool),
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(lower_error(source), expected, "{source}");
        }
    }
}
