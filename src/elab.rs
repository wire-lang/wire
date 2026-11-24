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
    #[error("arithmetic needs unsigned operands, found {0}")]
    NotArithmetic(Ty),
    #[error("logical operators need bool operands, found {0}")]
    NotBool(Ty),
    #[error("cannot cast {from} to {to}")]
    InvalidCast { from: Ty, to: Ty },
    #[error("cannot truncate {from} to {width} bits")]
    InvalidTruncation { from: Ty, width: u32 },
    #[error("an integer literal cannot be a bool; use true or false")]
    IntegerAsBool,
    #[error("literal does not fit in {width} bits")]
    LiteralTooWide { width: u32 },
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
}

impl Ty {
    pub fn width(self) -> u32 {
        match self {
            Ty::Bool => 1,
            Ty::U(width) => width,
        }
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Bool => f.write_str("bool"),
            Ty::U(width) => write!(f, "u<{width}>"),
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
            "u",
            [
                GenericArg::Const(ast::Expr {
                    kind: ExprKind::Int(literal),
                    ..
                }),
            ],
        ) => {
            let width = literal_u64(literal)
                .and_then(|width| u32::try_from(width).ok())
                .ok_or_else(|| unsupported("this width", ty.span))?;
            unsigned(width, ty.span)
        }
        _ => Err(unsupported("types other than bool and u<N>", ty.span)),
    }
}

fn constant(expr: &ast::Expr, ty: Ty) -> ElabResult<u64> {
    match (&expr.kind, ty) {
        (ExprKind::Bool(value), Ty::Bool) => Ok(u64::from(*value)),
        (ExprKind::Int(_), Ty::Bool) => Err(error(ElabErrorKind::IntegerAsBool, expr.span)),
        (ExprKind::Int(literal), Ty::U(width)) => literal_value(literal, width, expr.span),
        (ExprKind::Bool(_), Ty::U(_)) => Err(error(
            ElabErrorKind::TypeMismatch {
                expected: ty,
                actual: Ty::Bool,
            },
            expr.span,
        )),
        _ => Err(unsupported("non-literal reset values", expr.span)),
    }
}

fn literal_u64(literal: &IntLiteral) -> Option<u64> {
    match literal.value.to_u64_digits().as_slice() {
        [] => Some(0),
        [value] => Some(*value),
        _ => None,
    }
}

fn literal_value(literal: &IntLiteral, width: u32, span: Span) -> ElabResult<u64> {
    literal_u64(literal)
        .filter(|value| width == 64 || *value < 1_u64 << width)
        .ok_or_else(|| error(ElabErrorKind::LiteralTooWide { width }, span))
}

fn unsigned(width: u32, span: Span) -> ElabResult<Ty> {
    if !(1..=64).contains(&width) {
        return Err(unsupported("widths outside 1..=64", span));
    }
    Ok(Ty::U(width))
}

fn unsigned_width(value: Value, span: Span) -> ElabResult<u32> {
    match value.ty {
        Ty::U(width) => Ok(width),
        other => Err(error(ElabErrorKind::NotArithmetic(other), span)),
    }
}

fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single()
        .ok_or_else(|| unsupported("qualified names", path.span))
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

        // `next` points at itself until `c.next = ...` replaces it: hold.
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

    // fn expect_width(&self, id: NodeId, expected: u32, span: Span) -> ElabResult<()> {
    //     let actual = self.width(id);
    //     if actual == expected {
    //         Ok(())
    //     } else {
    //         Err(error(
    //             ElabErrorKind::WidthMismatch { expected, actual },
    //             span,
    //         ))
    //     }
    // }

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
            ExprKind::Int(literal) => self.lower_literal(literal, expected, expr.span),
            ExprKind::Parenthesized(inner) => self.lower_expr(inner, expected),
            ExprKind::Unary {
                operator: UnaryOperator::Not,
                operand,
            } => {
                let operand = self.lower_expr(operand, expected)?;
                Ok(self.push_value(NodeKind::Not(operand.node), operand.ty, expr.span))
            }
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
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = match expected {
            Some(Ty::Bool) => return Err(error(ElabErrorKind::IntegerAsBool, span)),
            Some(ty) => ty,
            None => match literal.written_width() {
                Some(width) => unsigned(width, span)?,
                None => return Err(error(ElabErrorKind::UnsizedLiteral, span)),
            },
        };
        let value = literal_value(literal, ty.width(), span)?;
        Ok(self.push_value(NodeKind::Const(value), ty, span))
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
            Op::WrappingAdd | Op::WrappingSubtract => {
                unsigned_width(left, span)?;
                self.expect_type(right, left.ty, span)?;
                let op = if operator == Op::WrappingAdd {
                    BinaryOp::Add
                } else {
                    BinaryOp::Sub
                };
                Ok(self.push_value(NodeKind::Binary(op, left.node, right.node), left.ty, span))
            }
            Op::Add => {
                let width = unsigned_width(left, span)?.max(unsigned_width(right, span)?) + 1;
                self.extended_binary(BinaryOp::Add, left, right, width, span)
            }
            Op::Multiply => {
                let width = unsigned_width(left, span)? + unsigned_width(right, span)?;
                self.extended_binary(BinaryOp::Mul, left, right, width, span)
            }
            Op::Equal | Op::NotEqual => {
                let op = if operator == Op::Equal {
                    BinaryOp::Eq
                } else {
                    BinaryOp::Ne
                };
                let (left, right) = match (left.ty, right.ty) {
                    // Different widths compare values: extend the narrower side.
                    (Ty::U(left_width), Ty::U(right_width)) => {
                        let width = left_width.max(right_width);
                        (
                            self.extend(left, width, span),
                            self.extend(right, width, span),
                        )
                    }
                    _ => {
                        self.expect_type(right, left.ty, span)?;
                        (left.node, right.node)
                    }
                };
                Ok(self.push_value(NodeKind::Binary(op, left, right), Ty::Bool, span))
            }
            _ => Err(unsupported("this operator", span)),
        }
    }

    /// Lowers the non-literal side first, so a literal takes its type.
    fn lower_operands(
        &mut self,
        left: &ast::Expr,
        right: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<(Value, Value)> {
        if matches!(left.kind, ExprKind::Int(_)) {
            let right = self.lower_expr(right, expected)?;
            let left = self.lower_expr(left, Some(right.ty))?;
            Ok((left, right))
        } else {
            let left = self.lower_expr(left, expected)?;
            let right = self.lower_expr(right, Some(left.ty))?;
            Ok((left, right))
        }
    }

    /// Zero-extends `value` to `width` bits and creates no node if it's
    /// already that wide.
    fn extend(&mut self, value: Value, width: u32, span: Span) -> NodeId {
        if value.ty.width() == width {
            value.node
        } else {
            self.push(NodeKind::Extend(value.node), width, span)
        }
    }

    /// Extends both operands to `width`, then applies a modular `op` there.
    fn extended_binary(
        &mut self,
        op: BinaryOp,
        left: Value,
        right: Value,
        width: u32,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = unsigned(width, span)?;
        let left = self.extend(left, width, span);
        let right = self.extend(right, width, span);
        Ok(self.push_value(NodeKind::Binary(op, left, right), ty, span))
    }

    fn lower_cast(&mut self, span: Span, value: &ast::Expr, ty: &ast::Type) -> ElabResult<Value> {
        let to = lower_type(ty)?;
        if matches!(value.kind, ExprKind::Int(_)) {
            return self.lower_expr(value, Some(to));
        }

        let value = self.lower_expr(value, None)?;
        match (value.ty, to) {
            (from, target) if from == target => Ok(value),
            (Ty::U(from), Ty::U(width)) if width > from => Ok(Value {
                node: self.extend(value, width, span),
                ty: to,
            }),
            (Ty::Bool, Ty::U(width)) => Ok(Value {
                node: self.extend(value, width, span),
                ty: to,
            }),
            (from, _) => Err(error(ElabErrorKind::InvalidCast { from, to }, span)),
        }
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
        let width = literal_u64(literal)
            .and_then(|width| u32::try_from(width).ok())
            .ok_or_else(|| unsupported("this width", span))?;

        let receiver = self.lower_expr(receiver, None)?;
        match receiver.ty {
            Ty::U(from) if width == from => Ok(receiver),
            Ty::U(from) if (1..from).contains(&width) => Ok(self.push_value(
                NodeKind::Slice {
                    value: receiver.node,
                    lo: 0,
                },
                Ty::U(width),
                span,
            )),
            from => Err(error(
                ElabErrorKind::InvalidTruncation { from, width },
                span,
            )),
        }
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
        let module = lower_source(
            "module Mask(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
                y = sum ^ mask;
                let sum = a +% b;
                let mask: u<4> = 0b1010;
            }",
        )
        .unwrap();

        let mut simulator = crate::sim::Simulator::new(&module);
        assert_eq!(simulator.step(&[3, 4]), vec![(3 + 4) ^ 0b1010]);
    }

    #[test]
    fn a_let_takes_its_width_from_its_definition() {
        let error = lower_source(
            "module M() -> (y: out u<4>) {
                let unused = 5;
                y = 0;
            }",
        )
        .unwrap_err();
        assert_eq!(error.kind, ElabErrorKind::UnsizedLiteral);
    }

    #[test]
    fn rejects_loops_through_lets() {
        // Unannotated: caught while lowering, because neither width is known.
        let error = lower_source(
            "module M() -> (y: out bool) {
                let p = !q;
                let q = !p;
                y = p;
            }",
        )
        .unwrap_err();
        assert!(matches!(
            error.kind,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 2
        ));

        let error = lower_source(
            "module M() -> (y: out bool) {
                let p: bool = !q;
                let q: bool = !p;
                y = p;
            }",
        )
        .unwrap_err();
        assert!(matches!(
            error.kind,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 4
        ));
    }

    #[test]
    fn lets_cannot_shadow() {
        let error = lower_source(
            "module M(a: in bool) -> (y: out bool) {
                let x = a;
                let x = !a;
                y = x;
            }",
        )
        .unwrap_err();
        assert!(matches!(error.kind, ElabErrorKind::DuplicateName(_)));
    }

    fn simulate(source: &str, inputs: &[u64]) -> Vec<u64> {
        let module = lower_source(source).unwrap();
        crate::sim::Simulator::new(&module).step(inputs)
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
        let error = lower_source(
            "module M(a: in u<8>) -> (y: out u<8>) {
                let mask = 0xF;
                y = a & mask;
            }",
        )
        .unwrap_err();
        assert_eq!(
            error.kind,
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
                ElabErrorKind::NotArithmetic(Ty::Bool),
            ),
            (
                "module M() -> (y: out bool) { y = 1; }",
                ElabErrorKind::IntegerAsBool,
            ),
        ];

        for (source, expected) in cases {
            assert_eq!(lower_source(source).unwrap_err().kind, expected, "{source}");
        }
    }
}
