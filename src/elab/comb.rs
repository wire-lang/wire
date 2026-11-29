use std::collections::HashMap;

use crate::ast::{self, ExprKind, StmtKind};
use crate::ir::{NodeId, NodeKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{Comptime, Eval, evaluate};
use super::error::{ElabErrorKind, ElabResult, error, unsupported};
use super::expr::bit_range;
use super::types::{Ty, lower_type};
use super::{Binding, Lowerer, Value, check_attributes, is_next, single_name};

/// Something a `comb` block assigns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Output(usize),
    Next(NodeId),
    Local,
}

#[derive(Debug, Clone)]
struct Slot {
    target: Target,
    name: Symbol,
    ty: Ty,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Local {
    Value(Value),
    Slot(usize),
    /// A `let` the claim pass has seen but not lowered.
    Declared,
}

pub(super) struct Comb {
    slots: Vec<Slot>,
    env: Vec<Option<NodeId>>,
    scopes: Vec<HashMap<Symbol, Local>>,
}

impl Comb {
    fn slot(&self, target: Target) -> Option<usize> {
        self.slots.iter().position(|slot| slot.target == target)
    }

    pub(super) fn local(&self, name: &Symbol) -> Option<Local> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn read(&self, slot: usize, name: &ast::Ident) -> ElabResult<Value> {
        match self.env.get(slot).copied().flatten() {
            Some(node) => Ok(Value {
                node,
                ty: self.slots[slot].ty,
            }),
            None => Err(error(
                ElabErrorKind::ReadBeforeAssignment(name.value.clone()),
                name.span,
            )),
        }
    }

    fn set(&mut self, slot: usize, node: NodeId) {
        if self.env.len() <= slot {
            self.env.resize(slot + 1, None);
        }
        self.env[slot] = Some(node);
    }
}

impl<'a> Lowerer<'a, '_> {
    pub(super) fn lookup_comb(&self, name: &ast::Ident) -> ElabResult<Option<Value>> {
        let Some(comb) = &self.comb else {
            return Ok(None);
        };
        let slot = match comb.local(&name.value) {
            Some(Local::Value(value)) => return Ok(Some(value)),
            Some(Local::Slot(slot)) => slot,
            Some(Local::Declared) => unreachable!("declared locals don't outlive the claim pass"),
            None => {
                let output = self.outputs.iter().position(|slot| slot.name == name.value);
                match output.and_then(|index| comb.slot(Target::Output(index))) {
                    Some(slot) => slot,
                    None => return Ok(None),
                }
            }
        };
        comb.read(slot, name).map(Some)
    }

    fn comb(&mut self) -> &mut Comb {
        self.comb
            .as_mut()
            .expect("only called inside a `comb` block")
    }

    /// The slot of `register.next` in the current block, if the block assigns it.
    fn next_slot(&mut self, register: &ast::Expr) -> ElabResult<Option<usize>> {
        let ExprKind::Path(path) = &register.kind else {
            return Err(unsupported("this register expression", register.span));
        };
        let name = single_name(path)?;
        if self.is_comptime_name(&name.value) {
            return Err(error(
                ElabErrorKind::NotAssignable(name.value.clone()),
                name.span,
            ));
        }
        let value = self.lookup(name)?;
        if !matches!(self.nodes[value.node.0 as usize].kind, NodeKind::Reg { .. }) {
            return Err(error(
                ElabErrorKind::NotAssignable(name.value.clone()),
                name.span,
            ));
        }
        Ok(self.comb().slot(Target::Next(value.node)))
    }

    pub(super) fn lower_next_read(
        &mut self,
        register: &ast::Expr,
        span: Span,
    ) -> ElabResult<Value> {
        if self.comb.is_none() {
            return Err(unsupported("reading `.next` outside a `comb` block", span));
        }
        let Some(slot) = self.next_slot(register)? else {
            return Err(unsupported(
                "reading the `.next` of a register this block doesn't assign",
                span,
            ));
        };
        let comb = self.comb();
        let node = comb.env[slot].expect("a `.next` always has a value");
        Ok(Value {
            node,
            ty: comb.slots[slot].ty,
        })
    }

    /// Claims every output and `.next` assigned anywhere in `block`.
    fn claim_targets(&mut self, block: &ast::Block, slots: &mut Vec<Slot>) -> ElabResult<()> {
        self.comb().scopes.push(HashMap::new());

        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Assign { target, .. } => self.claim_target(target, slots)?,
                StmtKind::Expr(expr) => self.claim_nested_targets(expr, slots)?,
                StmtKind::Let { pattern, .. } => {
                    // Record the local, so a later condition that names it isn't read as a constant.
                    if let ast::PatternKind::Path(path) = &pattern.kind
                        && let Some(name) = path.as_single()
                    {
                        let scope = self.comb().scopes.last_mut().expect("a block is open");
                        scope.insert(name.value.clone(), Local::Declared);
                    }
                }
                _ => {}
            }
        }

        if let Some(tail) = &block.tail {
            self.claim_nested_targets(tail, slots)?;
        }

        self.comb().scopes.pop();

        Ok(())
    }

    fn claim_nested_targets(&mut self, expr: &ast::Expr, slots: &mut Vec<Slot>) -> ElabResult<()> {
        match &expr.kind {
            ExprKind::Block(block) => self.claim_targets(block, slots),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let taken = match evaluate(condition, self.names())? {
                    Eval::Value(Comptime::Bool(taken)) => Some(taken),
                    _ => None,
                };
                if taken != Some(false) {
                    self.claim_targets(then_branch, slots)?;
                }
                match else_branch {
                    Some(otherwise) if taken != Some(true) => {
                        self.claim_nested_targets(otherwise, slots)
                    }
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }

    /// Anything other than an output or a `.next` is checked when the
    /// assignment is lowered.
    fn claim_target(&mut self, assigned: &ast::Expr, slots: &mut Vec<Slot>) -> ElabResult<()> {
        let mut assigned = assigned;
        while let ExprKind::Index { value, .. } | ExprKind::Slice { value, .. } = &assigned.kind {
            assigned = value;
        }

        let (name, target, ty) = match &assigned.kind {
            ExprKind::Path(path) => {
                let Some(name) = path.as_single() else {
                    return Ok(());
                };
                let Some(index) = self.outputs.iter().position(|slot| slot.name == name.value)
                else {
                    return Ok(());
                };
                (name, Target::Output(index), self.outputs[index].ty)
            }
            ExprKind::Field { value, field } if is_next(&field.value) => {
                let ExprKind::Path(path) = &value.kind else {
                    return Ok(());
                };
                let Some(name) = path.as_single() else {
                    return Ok(());
                };
                let Some(&Binding::Value(register)) = self.scope.get(&name.value) else {
                    return Ok(());
                };
                if !matches!(
                    self.nodes[register.node.0 as usize].kind,
                    NodeKind::Reg { .. }
                ) {
                    return Ok(());
                }
                (name, Target::Next(register.node), register.ty)
            }
            _ => return Ok(()),
        };

        if slots.iter().any(|slot| slot.target == target) {
            return Ok(());
        }
        self.claim_driver(target, name, assigned.span)?;
        slots.push(Slot {
            target,
            name: name.value.clone(),
            ty,
        });
        Ok(())
    }

    /// Lowers a `comb` block by symbolic execution.
    pub(super) fn lower_comb(&mut self, block: &ast::Block, span: Span) -> ElabResult<()> {
        // The claim pass needs scopes to tell the block's locals from constants.
        self.comb = Some(Comb {
            slots: Vec::new(),
            env: Vec::new(),
            scopes: Vec::new(),
        });
        let mut slots = Vec::new();
        let claimed = self.claim_targets(block, &mut slots);
        self.comb = None;
        claimed?;

        let env = slots
            .iter()
            .map(|slot| match slot.target {
                Target::Next(register) => Some(register),
                _ => None,
            })
            .collect();
        self.comb = Some(Comb {
            slots,
            env,
            scopes: Vec::new(),
        });

        let lowered = self.lower_comb_block(block);
        let comb = self.comb.take().expect("the block's state is still there");
        lowered?;

        for (slot, value) in comb.slots.iter().zip(&comb.env) {
            match (slot.target, *value) {
                (Target::Output(index), Some(driver)) => {
                    let wire = self.outputs[index].node;
                    self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver };
                }
                (Target::Output(index), None) => {
                    let first = self.outputs[index]
                        .driven_at
                        .expect("claimed when the block was scanned");
                    return Err(error(
                        ElabErrorKind::IncompleteAssignment(slot.name.clone()),
                        first,
                    )
                    .with_label(span, "in this `comb` block"));
                }
                (Target::Next(register), Some(next)) => self.set_next(register, next),
                _ => {}
            }
        }
        Ok(())
    }

    fn lower_comb_block(&mut self, block: &ast::Block) -> ElabResult<()> {
        self.comb().scopes.push(HashMap::new());

        for statement in &block.statements {
            self.lower_comb_statement(statement)?;
        }

        if let Some(tail) = &block.tail {
            self.lower_comb_control(tail)?;
        }

        self.comb().scopes.pop();

        Ok(())
    }

    fn lower_comb_statement(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        check_attributes(
            &statement.attributes,
            &[],
            &[
                ("name", "`#[name]`"),
                ("read", "memories"),
                ("read_during_write", "memories"),
                ("init_file", "memories"),
            ],
        )?;
        match &statement.kind {
            StmtKind::Empty => Ok(()),
            StmtKind::Assign { target, value } => self.lower_comb_assign(target, value),
            StmtKind::Let { pattern, ty, value } => {
                self.lower_comb_let(statement, pattern, ty.as_ref(), value.as_ref())
            }
            StmtKind::Expr(expr) => self.lower_comb_control(expr),
            _ => Err(unsupported(
                "this statement in a `comb` block",
                statement.span,
            )),
        }
    }

    fn lower_comb_control(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        match &expr.kind {
            ExprKind::Block(block) => self.lower_comb_block(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.lower_comb_if(expr.span, condition, then_branch, else_branch.as_deref()),
            ExprKind::Match { .. } => Err(unsupported("`match`", expr.span)),
            _ => Err(unsupported("this statement in a `comb` block", expr.span)),
        }
    }

    fn lower_comb_assign(&mut self, target: &ast::Expr, value: &ast::Expr) -> ElabResult<()> {
        self.store(target, &mut |lowerer, ty| {
            let lowered = lowerer.lower_expr(value, Some(ty))?;
            lowerer.expect_type(lowered, ty, value.span)?;
            Ok(lowered)
        })
    }

    /// Assigns the value `produce` makes for the target's type. A projection
    /// reads the whole target, replaces its part, and stores the result.
    fn store(
        &mut self,
        target: &ast::Expr,
        produce: &mut dyn FnMut(&mut Self, Ty) -> ElabResult<Value>,
    ) -> ElabResult<()> {
        let (base, whole) = match &target.kind {
            ExprKind::Index { value: base, index } => {
                let old = self.lower_expr(base, None)?;
                let (element, position) = self.lower_position(old, index, target.span)?;
                let part = produce(self, element)?;
                (base, self.splice_at(old, position, part, target.span))
            }
            ExprKind::Slice {
                value: base,
                high,
                low,
            } => {
                let old = self.lower_expr(base, None)?;
                let (lo, ty) = bit_range(old, high, low, self.names(), target.span)?;
                let part = produce(self, ty)?;
                (base, self.splice(old, lo, part, target.span))
            }
            _ => {
                let slot = self.comb_target(target)?;
                let ty = self.comb().slots[slot].ty;
                let value = produce(self, ty)?;
                self.comb().set(slot, value.node);
                return Ok(());
            }
        };
        self.store(base, &mut |_, _| Ok(whole))
    }

    /// The slot an assignment inside a `comb` block writes.
    fn comb_target(&mut self, target: &ast::Expr) -> ElabResult<usize> {
        match &target.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                match self.comb().local(&name.value) {
                    Some(Local::Slot(slot)) => return Ok(slot),
                    Some(Local::Value(_)) => {
                        return Err(error(
                            ElabErrorKind::NotAssignable(name.value.clone()),
                            name.span,
                        ));
                    }
                    Some(Local::Declared) => {
                        unreachable!("declared locals don't outlive the claim pass")
                    }
                    None => {}
                }
                let output = self.outputs.iter().position(|slot| slot.name == name.value);
                if let Some(slot) = output.and_then(|index| self.comb().slot(Target::Output(index)))
                {
                    return Ok(slot);
                }
                let kind =
                    if self.scope.contains_key(&name.value) || self.is_comptime_name(&name.value) {
                        ElabErrorKind::NotAssignable(name.value.clone())
                    } else {
                        ElabErrorKind::UnknownName(name.value.clone())
                    };
                Err(error(kind, name.span))
            }
            ExprKind::Field {
                value: register,
                field,
            } if is_next(&field.value) && !self.is_instance(register) => Ok(self
                .next_slot(register)?
                .expect("every `.next` assigned in a block is claimed by it")),
            ExprKind::Field { .. } => Err(self.field_assignment_error(target)),
            _ => Err(unsupported("this assignment target", target.span)),
        }
    }

    fn lower_comb_let(
        &mut self,
        statement: &ast::Stmt,
        pattern: &ast::Pattern,
        ty: Option<&ast::Type>,
        value: Option<&ast::Expr>,
    ) -> ElabResult<()> {
        let ast::PatternKind::Path(path) = &pattern.kind else {
            return Err(unsupported("destructuring let", pattern.span));
        };
        let name = single_name(path)?;
        if let Some(&previous) = self.definitions.get(&name.value) {
            return Err(
                error(ElabErrorKind::DuplicateName(name.value.clone()), name.span)
                    .with_label(previous, "first defined here"),
            );
        }

        let ty = ty.map(|ty| lower_type(ty, self.names())).transpose()?;
        let local = match (ty, value) {
            (_, Some(value)) => {
                let lowered = self.lower_expr(value, ty)?;
                if let Some(ty) = ty {
                    self.expect_type(lowered, ty, value.span)?;
                }
                Local::Value(lowered)
            }
            (Some(ty), None) => {
                let comb = self.comb();
                comb.slots.push(Slot {
                    target: Target::Local,
                    name: name.value.clone(),
                    ty,
                });
                Local::Slot(comb.slots.len() - 1)
            }
            (None, None) => {
                return Err(unsupported(
                    "a let without a type or a value",
                    statement.span,
                ));
            }
        };
        self.comb()
            .scopes
            .last_mut()
            .expect("a block is open")
            .insert(name.value.clone(), local);
        Ok(())
    }

    fn lower_comb_if(
        &mut self,
        span: Span,
        condition: &ast::Expr,
        then_branch: &ast::Block,
        else_branch: Option<&ast::Expr>,
    ) -> ElabResult<()> {
        // A compile-time condition elaborates only the taken branch.
        if let Eval::Value(Comptime::Bool(taken)) = evaluate(condition, self.names())? {
            return match (taken, else_branch) {
                (true, _) => self.lower_comb_block(then_branch),
                (false, Some(otherwise)) => self.lower_comb_control(otherwise),
                (false, None) => Ok(()),
            };
        }

        let select = self.lower_expr(condition, Some(Ty::Bool))?;
        self.expect_type(select, Ty::Bool, condition.span)?;

        let before = self.comb().env.clone();
        self.lower_comb_block(then_branch)?;
        let then_env = std::mem::replace(&mut self.comb().env, before);
        if let Some(otherwise) = else_branch {
            self.lower_comb_control(otherwise)?;
        }
        let else_env = std::mem::take(&mut self.comb().env);

        let merged = self.merge(select.node, &then_env, &else_env, span);
        self.comb().env = merged;
        Ok(())
    }

    /// Joins the two paths of an `if`. A target with different values gets a
    /// mux. A target unassigned on either path stays unassigned.
    fn merge(
        &mut self,
        select: NodeId,
        then: &[Option<NodeId>],
        otherwise: &[Option<NodeId>],
        span: Span,
    ) -> Vec<Option<NodeId>> {
        let length = then.len().max(otherwise.len());
        let mut merged = Vec::with_capacity(length);
        for slot in 0..length {
            let then = then.get(slot).copied().flatten();
            let otherwise = otherwise.get(slot).copied().flatten();
            merged.push(then.zip(otherwise).map(|(then, otherwise)| {
                if then == otherwise {
                    then
                } else {
                    let width = self.comb().slots[slot].ty.width();
                    self.push(
                        NodeKind::Mux {
                            select,
                            then,
                            otherwise,
                        },
                        width,
                        span,
                    )
                }
            }));
        }
        merged
    }
}
