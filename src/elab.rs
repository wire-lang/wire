mod array;
mod comb;
mod error;
mod expr;
mod literal;
mod types;

use std::collections::HashMap;

use crate::ast::{self, ExprKind, StmtKind};
use crate::bits::Bits;
use crate::ir::{self, ConstId, Module, Node, NodeId, NodeKind, Output, Port};
use crate::lexer::Symbol;
use crate::source::Span;

use comb::{Comb, Target};
pub use error::ElabError;
use error::{ElabErrorKind, ElabResult, error, loop_error, unsupported};
use literal::{constant, is_comptime};
use types::{Ty, Types, lower_type};

struct OutputSlot {
    name: Symbol,
    ty: Ty,
    node: NodeId,
    driven_at: Option<Span>,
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
    definitions: HashMap<Symbol, Span>,
    assigned_next: HashMap<NodeId, Span>,
    lets: Vec<PendingLet<'a>>,
    let_stack: Vec<usize>,
    comb: Option<Comb>,
    constants: Vec<Bits>,
}

#[derive(Debug, Clone, Copy)]
struct Value {
    node: NodeId,
    ty: Ty,
}

pub fn lower_module(item: &ast::ModuleItem) -> ElabResult<Module> {
    Types::scope(|| lower(item).map_err(ElabError::rendered))
}

fn lower(item: &ast::ModuleItem) -> ElabResult<Module> {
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
            driven_at: None,
            span: port.span,
        });
    }

    for statement in &item.body.statements {
        lowerer.declare(statement)?;
    }

    // Registers get implicit `clk` and `rst` ports in Verilog.
    if let Some(register) = lowerer
        .nodes
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Reg { .. }))
    {
        let ports = signature.inputs.iter().chain(&signature.outputs);
        if let Some(port) = ports
            .into_iter()
            .find(|port| matches!(port.name.value.as_str(), "clk" | "rst"))
        {
            return Err(error(
                ElabErrorKind::ReservedPortName(port.name.value.clone()),
                port.name.span,
            )
            .with_label(register.span, "this register adds `clk` and `rst` ports"));
        }
    }

    for statement in &item.body.statements {
        lowerer.connect(statement)?;
    }

    if let Some(tail) = &item.body.tail {
        lowerer.connect_expr(tail)?;
    }

    for index in 0..lowerer.lets.len() {
        lowerer.force_let(index)?;
    }

    let mut outputs = vec![];

    for slot in lowerer.outputs {
        if slot.driven_at.is_none() {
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
        loop_error(
            cycle
                .iter()
                .map(|id| lowerer.nodes[id.0 as usize].span)
                .collect(),
        )
    })?;

    Ok(Module {
        name: signature.name.value.clone(),
        inputs,
        outputs,
        nodes: lowerer.nodes,
        order,
        constants: lowerer.constants,
    })
}

fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single()
        .ok_or_else(|| unsupported("qualified names", path.span))
}

fn is_next(field: &ast::FieldName) -> bool {
    matches!(field, ast::FieldName::Named(name) if name.as_str() == "next")
}

impl<'a> Lowerer<'a> {
    fn push(&mut self, kind: NodeKind, width: u32, span: Span) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            kind,
            width,
            span,
            name: None,
        });
        id
    }

    fn push_const(&mut self, bits: Bits, span: Span) -> NodeId {
        let width = bits.width();
        let constant = self.add_constant(bits);
        self.push(NodeKind::Const(constant), width, span)
    }

    fn add_constant(&mut self, bits: Bits) -> ConstId {
        self.constants.push(bits);
        ConstId(self.constants.len() as u32 - 1)
    }

    fn define(&mut self, name: &ast::Ident, binding: Binding) -> ElabResult<()> {
        if let Some(&previous) = self.definitions.get(&name.value) {
            return Err(
                error(ElabErrorKind::DuplicateName(name.value.clone()), name.span)
                    .with_label(previous, "first defined here"),
            );
        }
        self.definitions.insert(name.value.clone(), name.span);
        self.scope.insert(name.value.clone(), binding);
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
        let init = self.add_constant(constant(init, ty)?);

        // Reads itself as `next`, so it holds unless `.next` is assigned.
        let node = NodeId(self.nodes.len() as u32);
        self.push(
            NodeKind::Reg { init, next: node },
            ty.width(),
            statement.span,
        );
        self.nodes[node.0 as usize].name = Some(name.value.clone());
        self.define(name, Binding::Value(Value { node, ty }))
    }

    fn connect(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        match &statement.kind {
            StmtKind::Reg { .. } | StmtKind::Let { .. } | StmtKind::Empty => Ok(()),
            StmtKind::Assign { target, value } => self.lower_assign(target, value),
            StmtKind::Expr(expr) => self.connect_expr(expr),
            _ => Err(unsupported("this statement", statement.span)),
        }
    }

    /// A block-like statement in a module body.
    fn connect_expr(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        match &expr.kind {
            ExprKind::Comb(block) => self.lower_comb(block, expr.span),
            ExprKind::If { condition, .. } if is_comptime(condition) => {
                Err(unsupported("compile-time `if`", expr.span))
            }
            ExprKind::If { .. } => Err(error(ElabErrorKind::HardwareControlOutsideComb, expr.span)),
            ExprKind::Match { .. } => Err(unsupported("`match`", expr.span)),
            _ => Err(unsupported("this statement", expr.span)),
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
        if let Some(value) = self.lookup_comb(name)? {
            return Ok(value);
        }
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

        let comb = self.comb.take();
        let value = self.lower_expr(pending.value, wire.map(|wire| wire.ty));
        self.comb = comb;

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

        self.nodes[wire.node.0 as usize].name = Some(pending.name.value.clone());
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
        loop_error(path)
    }

    fn claim_driver(&mut self, target: Target, name: &ast::Ident, span: Span) -> ElabResult<()> {
        let first = match target {
            Target::Output(index) => self.outputs[index].driven_at.replace(span),
            Target::Next(register) => self.assigned_next.insert(register, span),
            Target::Local => unreachable!("block-local lets have no driver to claim"),
        };

        match first {
            Some(first) => Err(
                error(ElabErrorKind::MultipleDrivers(name.value.clone()), span)
                    .with_label(first, "first driven here"),
            ),
            None => Ok(()),
        }
    }

    fn lower_assign(&mut self, target: &ast::Expr, value: &ast::Expr) -> ElabResult<()> {
        match &target.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                let Some(index) = self.outputs.iter().position(|slot| slot.name == name.value)
                else {
                    let kind = if self.scope.contains_key(&name.value) {
                        ElabErrorKind::NotAssignable(name.value.clone())
                    } else {
                        ElabErrorKind::UnknownName(name.value.clone())
                    };
                    return Err(error(kind, name.span));
                };

                self.claim_driver(Target::Output(index), name, target.span)?;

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
                let ExprKind::Path(path) = &register.kind else {
                    return Err(unsupported("this assignment target", target.span));
                };
                if !is_next(&field.value) {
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
                self.claim_driver(Target::Next(register.node), name, target.span)?;

                let next = self.lower_expr(value, Some(register.ty))?;
                self.expect_type(next, register.ty, value.span)?;
                self.nodes[register.node.0 as usize].kind = NodeKind::Reg {
                    init,
                    next: next.node,
                };
                Ok(())
            }
            ExprKind::Index { .. } | ExprKind::Slice { .. } => Err(unsupported(
                "assigning part of a signal outside a `comb` block",
                target.span,
            )),
            _ => Err(unsupported("this assignment target", target.span)),
        }
    }
}

#[cfg(test)]
mod tests {
    mod arithmetic;
    mod arrays;
    mod bits;
    mod comb;
    mod index;
    mod lets;
    mod module;
    mod signed;
    mod wide;

    use super::*;
    use crate::compile::{CompileError, compile};
    use crate::sim::tests::{mask, step_u64, to_signed};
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
        step_u64(&mut crate::sim::Simulator::new(&module), inputs)
    }

    /// `value` as a `width`-bit two's-complement pattern.
    fn bits(value: i64, width: u32) -> u64 {
        value as u64 & mask(width)
    }
}
