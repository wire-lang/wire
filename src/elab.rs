use std::collections::{HashMap, HashSet};
use std::error::Error;

use crate::ast::{self, BinaryOperator, ExprKind, GenericArg, StmtKind, TypeKind, UnaryOperator};
use crate::ir::{self, BinaryOp, Module, Node, NodeId, NodeKind, Output, Port};
use crate::lexer::{IntLiteral, Symbol, lex};
use crate::parser::parse_source_file;
use crate::source::{SourceId, Span};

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
    #[error("expected width {expected}, found {actual}")]
    WidthMismatch { expected: u32, actual: u32 },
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
    width: u32,
    node: NodeId,
    driven: bool,
    span: Span,
}

#[derive(Default)]
struct Lowerer {
    nodes: Vec<Node>,
    scope: HashMap<Symbol, NodeId>,
    assigned_next: HashSet<NodeId>,
    outputs: Vec<OutputSlot>,
}

pub fn lower_module(item: &ast::ModuleItem) -> ElabResult<Module> {
    let signature = &item.signature;
    if !signature.generics.is_empty() {
        return Err(unsupported("generic modules", signature.name.span));
    }

    let mut lowerer = Lowerer::default();

    let mut inputs = Vec::new();
    for (index, port) in signature.inputs.iter().enumerate() {
        let width = lower_type(&port.ty)?;
        let id = lowerer.push(NodeKind::Input(index), width, port.span);
        lowerer.define(&port.name, id)?;
        inputs.push(Port {
            name: port.name.value.clone(),
            width,
        });
    }

    for port in &signature.outputs {
        let width = lower_type(&port.ty)?;
        let id = lowerer.push_placeholder_wire(width, port.span);

        lowerer.define(&port.name, id)?;
        lowerer.outputs.push(OutputSlot {
            name: port.name.value.clone(),
            width,
            node: id,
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
            width: slot.width,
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

/// `bool` is 1 bit, `u<N>` is N bits with N a literal in 1..=64.
fn lower_type(ty: &ast::Type) -> ElabResult<u32> {
    let TypeKind::Path { path, arguments } = &ty.kind else {
        return Err(unsupported("this kind of type", ty.span));
    };
    let Some(name) = path.as_single() else {
        return Err(unsupported("qualified type names", ty.span));
    };

    let width = match (name.value.as_str(), arguments.as_slice()) {
        ("bool", []) => 1,
        (
            "u",
            [
                GenericArg::Const(ast::Expr {
                    kind: ExprKind::Int(literal),
                    ..
                }),
            ],
        ) => literal_u64(literal)
            .and_then(|width| u32::try_from(width).ok())
            .ok_or_else(|| unsupported("this width", ty.span))?,
        _ => return Err(unsupported("types other than bool and u<N>", ty.span)),
    };

    if !(1..=64).contains(&width) {
        return Err(unsupported("widths outside 1..=64", ty.span));
    }
    Ok(width)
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

fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single()
        .ok_or_else(|| unsupported("qualified names", path.span))
}

impl Lowerer {
    fn push(&mut self, kind: NodeKind, width: u32, span: Span) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node { kind, width, span });
        id
    }

    fn define(&mut self, name: &ast::Ident, id: NodeId) -> ElabResult<()> {
        if self.scope.insert(name.value.clone(), id).is_some() {
            return Err(error(
                ElabErrorKind::DuplicateName(name.value.clone()),
                name.span,
            ));
        }
        Ok(())
    }

    fn declare(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        let StmtKind::Reg { name, ty, init } = &statement.kind else {
            return Ok(());
        };

        let width = lower_type(ty)?;
        let Some(init) = init else {
            return Err(unsupported(
                "registers without a reset value",
                statement.span,
            ));
        };
        let ExprKind::Int(literal) = &init.kind else {
            return Err(unsupported("non-literal reset values", init.span));
        };
        let init = literal_value(literal, width, init.span)?;

        let id = NodeId(self.nodes.len() as u32);
        self.push(NodeKind::Reg { init, next: id }, width, statement.span);
        self.define(name, id)
    }

    fn connect(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        match &statement.kind {
            StmtKind::Reg { .. } => Ok(()),
            StmtKind::Assign { target, value } => self.lower_assign(target, value),
            _ => Err(unsupported("this statement", statement.span)),
        }
    }

    fn push_placeholder_wire(&mut self, width: u32, span: Span) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.push(NodeKind::Wire { driver: id }, width, span)
    }

    fn width(&self, id: NodeId) -> u32 {
        self.nodes[id.0 as usize].width
    }

    fn expect_width(&self, id: NodeId, expected: u32, span: Span) -> ElabResult<()> {
        let actual = self.width(id);
        if actual == expected {
            Ok(())
        } else {
            Err(error(
                ElabErrorKind::WidthMismatch { expected, actual },
                span,
            ))
        }
    }

    fn lookup(&self, name: &ast::Ident) -> ElabResult<NodeId> {
        self.scope
            .get(&name.value)
            .copied()
            .ok_or_else(|| error(ElabErrorKind::UnknownName(name.value.clone()), name.span))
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
                let width = self.width(wire);
                let driver = self.lower_expr(value, Some(width))?;
                self.expect_width(driver, width, value.span)?;
                self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver };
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
                let id = self.lookup(name)?;
                let NodeKind::Reg { init, .. } = self.nodes[id.0 as usize].kind else {
                    return Err(error(
                        ElabErrorKind::NotAssignable(name.value.clone()),
                        name.span,
                    ));
                };
                if !self.assigned_next.insert(id) {
                    return Err(error(
                        ElabErrorKind::MultipleDrivers(name.value.clone()),
                        target.span,
                    ));
                }

                let width = self.width(id);
                let next = self.lower_expr(value, Some(width))?;
                self.expect_width(next, width, value.span)?;
                self.nodes[id.0 as usize].kind = NodeKind::Reg { init, next };
                Ok(())
            }
            _ => Err(unsupported("this assignment target", target.span)),
        }
    }

    fn lower_expr(&mut self, expr: &ast::Expr, expected: Option<u32>) -> ElabResult<NodeId> {
        match &expr.kind {
            ExprKind::Path(path) => self.lookup(single_name(path)?),
            ExprKind::Bool(value) => {
                Ok(self.push(NodeKind::Const(u64::from(*value)), 1, expr.span))
            }
            ExprKind::Int(literal) => {
                let width =
                    expected.ok_or_else(|| error(ElabErrorKind::UnsizedLiteral, expr.span))?;
                let value = literal_value(literal, width, expr.span)?;
                Ok(self.push(NodeKind::Const(value), width, expr.span))
            }
            ExprKind::Parenthesized(inner) => self.lower_expr(inner, expected),
            ExprKind::Unary {
                operator: UnaryOperator::Not,
                operand,
            } => {
                let operand = self.lower_expr(operand, expected)?;
                let width = self.width(operand);
                Ok(self.push(NodeKind::Not(operand), width, expr.span))
            }
            ExprKind::Binary {
                left,
                operator,
                right,
            } => self.lower_binary(expr.span, left, *operator, right, expected),
            ExprKind::Block(block) => self.lower_value_block(block, expected),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let Some(otherwise) = else_branch else {
                    return Err(unsupported("if without else as a value", expr.span));
                };
                let select = self.lower_expr(condition, Some(1))?;
                self.expect_width(select, 1, condition.span)?;

                let then = self.lower_value_block(then_branch, expected)?;
                let otherwise = self.lower_expr(otherwise, Some(self.width(then)))?;
                let width = self.width(then);
                self.expect_width(otherwise, width, expr.span)?;

                Ok(self.push(
                    NodeKind::Mux {
                        select,
                        then,
                        otherwise,
                    },
                    width,
                    expr.span,
                ))
            }
            _ => Err(unsupported("this expression", expr.span)),
        }
    }

    fn lower_binary(
        &mut self,
        span: Span,
        left: &ast::Expr,
        operator: BinaryOperator,
        right: &ast::Expr,
        expected: Option<u32>,
    ) -> ElabResult<NodeId> {
        let op = match operator {
            BinaryOperator::BitAnd => BinaryOp::And,
            BinaryOperator::BitOr => BinaryOp::Or,
            BinaryOperator::BitXor => BinaryOp::Xor,
            BinaryOperator::WrappingAdd => BinaryOp::WrappingAdd,
            BinaryOperator::WrappingSubtract => BinaryOp::WrappingSub,
            BinaryOperator::Equal => BinaryOp::Eq,
            BinaryOperator::NotEqual => BinaryOp::Ne,
            _ => return Err(unsupported("this operator", span)),
        };
        let is_comparison = matches!(op, BinaryOp::Eq | BinaryOp::Ne);

        // A comparison's operands don't inherit the result's width (1 bit).
        let operand_expected = if is_comparison { None } else { expected };

        // Lower the non-literal side first so the literal can take its width.
        let (left, right) = if matches!(left.kind, ExprKind::Int(_)) {
            let right = self.lower_expr(right, operand_expected)?;
            let left = self.lower_expr(left, Some(self.width(right)))?;
            (left, right)
        } else {
            let left = self.lower_expr(left, operand_expected)?;
            let right = self.lower_expr(right, Some(self.width(left)))?;
            (left, right)
        };

        let width = self.width(left);
        self.expect_width(right, width, span)?;

        let result_width = if is_comparison { 1 } else { width };
        Ok(self.push(NodeKind::Binary(op, left, right), result_width, span))
    }

    fn lower_value_block(
        &mut self,
        block: &ast::Block,
        expected: Option<u32>,
    ) -> ElabResult<NodeId> {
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
}

/// Lexes, parses and lowers the first module in `source`.
pub fn lower_source(source: &str) -> Result<Module, Box<dyn Error>> {
    let source_id = SourceId::new(0);
    let tokens = lex(source_id, source)?;
    let file = parse_source_file(source_id, tokens)?;
    let item = file
        .items
        .iter()
        .find_map(|item| match &item.kind {
            ast::ItemKind::Module(module) => Some(module),
            _ => None,
        })
        .ok_or("no module in file")?;

    Ok(lower_module(item)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower_error(source: &str) -> ElabErrorKind {
        let error = lower_source(source).expect_err("source should fail to lower");
        error
            .downcast::<ElabError>()
            .expect("expected an elaboration error")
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
}
