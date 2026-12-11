use std::cell::Cell;
use std::collections::HashMap;

use crate::ast::{self, ExprKind, StmtKind};
use crate::bits::Bits;
use crate::ir::{DomainId, NodeId, NodeKind, ObservedKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::aggregate::pattern_names;
use super::comptime::{Comptime, Eval, comptime_condition, evaluate};
use super::error::{ElabError, ElabErrorKind, ElabResult, error};
use super::expr::bit_range;
use super::extern_module::check_names;
use super::function::check_expression_statement;
use super::generate::loop_range;
use super::interface::Member;
use super::matching::MatchKind;
use super::types::Ty;
use super::unused::{Reads, allows_unused, checked_name, unused_assignment};
use super::{
    Binding, Control, Lowerer, Value, check_attributes, check_reserved_word, is_next, single_name,
};

/// Something a `comb` block assigns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Output(usize),
    /// A value-less `let`.
    Let(usize),
    Next(NodeId),
    Local,
    /// Part of write port `.0` of the block.
    Write(usize, WritePart),
}

/// The values a write port takes on the paths through a `comb` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WritePart {
    /// Whether the path writes: 0 on paths that don't run the write.
    Enable,
    /// On paths that don't write, the address, data and mask are those of a path that does.
    Address,
    Data,
    Mask,
}

/// A write port of a `comb` block.
#[derive(Debug, Clone, Copy)]
struct CombWrite {
    memory: usize,
    span: Span,
    /// The slots of its enable, address and data.
    slots: [usize; 3],
    /// The slot of its mask, for a masked write.
    mask: Option<usize>,
}

#[derive(Debug, Clone)]
struct Slot {
    target: Target,
    name: Symbol,
    ty: Ty,
    /// For a local `let` annotated `T @ D`: `D`, and the local's name.
    domain: Option<(DomainId, ast::Ident)>,
    /// For a local `let` checked for reads, its index in `Lowerer::local_lets`.
    tracked: Option<usize>,
}

/// An assignment of the block being lowered to the whole of a target or
/// local, checked for reads.
#[derive(Debug, Clone)]
struct Assigned {
    /// The target as the warning names it: `y` or `r.next`.
    name: Symbol,
    span: Span,
    /// Whether a path reads the value it assigns.
    read: Cell<bool>,
    /// The first assignment found that replaces it on a path.
    replaced: Option<Span>,
}

/// Whether each assignment and block-local `let` checked so far is read,
/// and what first replaces each assignment.
pub(super) struct ReadState {
    assigned: Vec<(bool, Option<Span>)>,
    lets: Vec<bool>,
}

#[derive(Debug, Clone)]
pub(super) enum Local {
    Value(Value),
    /// A hardware `let` checked for reads, with its index in `Lowerer::local_lets`.
    Let(Value, usize),
    Slot(usize),
    /// A `let` the claim pass has seen but not lowered.
    Declared,
    /// A compile-time value: a `for` loop variable, the name a generate
    /// `match` arm binds, a compile-time `let` or a constant.
    Variable(Comptime),
}

/// The locals of one block.
type Locals = HashMap<Symbol, Local>;

pub(super) struct Comb {
    slots: Vec<Slot>,
    writes: Vec<CombWrite>,
    /// Each slot's value on the path being lowered, by index.
    pub(super) env: Vec<Option<NodeId>>,
    pub(super) scopes: Vec<HashMap<Symbol, Local>>,
    assigned: Vec<Assigned>,
    /// For each slot, by index, the assignments in `assigned` whose values
    /// it may hold on the path being lowered.
    pub(super) held: Vec<Vec<usize>>,
}

impl Comb {
    /// The type of each slot, by index.
    pub(super) fn slot_types(&self) -> Vec<Ty> {
        self.slots.iter().map(|slot| slot.ty).collect()
    }

    /// The part of a write port that `slot` holds, if it holds one.
    pub(super) fn write_part(&self, slot: usize) -> Option<WritePart> {
        match self.slots[slot].target {
            Target::Write(_, part) => Some(part),
            _ => None,
        }
    }

    fn slot(&self, target: Target) -> Option<usize> {
        self.slots.iter().position(|slot| slot.target == target)
    }

    pub(super) fn local(&self, name: &Symbol) -> Option<Local> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn read(&self, slot: usize, name: &ast::Ident) -> ElabResult<Value> {
        self.read_held(slot);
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

    /// Records that the path being lowered reads the value `slot` holds.
    fn read_held(&self, slot: usize) {
        for &index in self.held.get(slot).into_iter().flatten() {
            self.assigned[index].read.set(true);
        }
    }

    /// Records an assignment to the whole of `slot` at `span`, which
    /// replaces what the slot holds. A `checked` one is checked for reads.
    fn assign_whole(&mut self, slot: usize, span: Span, checked: bool) {
        if !matches!(
            self.slots[slot].target,
            Target::Output(_) | Target::Let(_) | Target::Next(_) | Target::Local
        ) {
            return;
        }
        if self.held.len() <= slot {
            self.held.resize(slot + 1, Vec::new());
        }
        for index in std::mem::take(&mut self.held[slot]) {
            let replaced = &mut self.assigned[index].replaced;
            replaced.get_or_insert(span);
        }
        if checked && checked_name(&self.slots[slot].name) {
            let name = match self.slots[slot].target {
                Target::Next(_) => Symbol::from(format!("{}.next", self.slots[slot].name).as_str()),
                _ => self.slots[slot].name.clone(),
            };
            self.held[slot].push(self.assigned.len());
            self.assigned.push(Assigned {
                name,
                span,
                read: Cell::new(false),
                replaced: None,
            });
        }
    }

    /// The values each slot may hold on either of two paths, each given
    /// by what its slots may hold.
    pub(super) fn join(then: &[Vec<usize>], otherwise: &[Vec<usize>]) -> Vec<Vec<usize>> {
        let length = then.len().max(otherwise.len());
        (0..length)
            .map(|slot| {
                let mut held = then.get(slot).cloned().unwrap_or_default();
                for index in otherwise.get(slot).into_iter().flatten() {
                    if !held.contains(index) {
                        held.push(*index);
                    }
                }
                held
            })
            .collect()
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
            Some(Local::Let(value, index)) => {
                self.read_let(index, name.span);
                return Ok(Some(value));
            }
            Some(Local::Slot(slot)) => {
                if let Some(index) = comb.slots[slot].tracked {
                    self.read_let(index, name.span);
                }
                slot
            }
            Some(Local::Declared) => unreachable!("declared locals don't outlive the claim pass"),
            Some(Local::Variable(_)) => return Ok(None),
            None => match self
                .driven(&name.value)
                .and_then(|target| comb.slot(target))
            {
                Some(slot) => slot,
                None => return Ok(None),
            },
        };
        comb.read(slot, name).map(Some)
    }

    /// The value `target`, named `name`, has at `span` on the path being
    /// lowered, if the `comb` block being lowered assigns it.
    pub(super) fn read_comb_target(
        &self,
        target: Target,
        name: &Symbol,
        span: Span,
    ) -> ElabResult<Option<Value>> {
        let Some(comb) = &self.comb else {
            return Ok(None);
        };
        match comb.slot(target) {
            Some(slot) => {
                let name = ast::Ident {
                    value: name.clone(),
                    span,
                };
                comb.read(slot, &name).map(Some)
            }
            None => Ok(None),
        }
    }

    /// The slot of interface field `member`, named `name`, which the block assigns at `span`.
    fn member_slot(&mut self, member: Member, name: Symbol, span: Span) -> ElabResult<usize> {
        let slot = match member {
            Member::Driven(target) => self.comb().slot(target),
            Member::Read(_) | Member::Interface(_) => None,
        };
        slot.ok_or_else(|| error(ElabErrorKind::NotAssignable(name), span))
    }

    /// What the code lowered so far reads and replaces.
    pub(super) fn read_state(&mut self) -> ReadState {
        let assigned = self.comb().assigned.iter();
        let assigned = assigned.map(|assigned| (assigned.read.get(), assigned.replaced));
        ReadState {
            assigned: assigned.collect(),
            lets: self.local_lets.iter().map(|(_, read)| read.get()).collect(),
        }
    }

    /// Forgets what was read and replaced since `state` was taken.
    pub(super) fn restore_reads(&mut self, state: ReadState) {
        let assigned = self.comb().assigned.iter_mut().zip(state.assigned);
        for (assigned, (read, replaced)) in assigned {
            assigned.read.set(read);
            assigned.replaced = replaced;
        }
        for ((_, flag), read) in self.local_lets.iter().zip(state.lets) {
            flag.set(read);
        }
    }

    pub(super) fn comb(&mut self) -> &mut Comb {
        self.comb
            .as_mut()
            .expect("only called inside a `comb` block")
    }

    /// The slot of `register.next` in the current block, if the block assigns it.
    fn next_slot(&mut self, register: &ast::Expr) -> ElabResult<Option<usize>> {
        let ExprKind::Path(path) = &register.kind else {
            unreachable!("a register is a path");
        };
        let name = single_name(path)?;
        if self.names().is_comptime(&name.value) {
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

    /// `register.next`: in the `comb` block that assigns it, its value on
    /// this path. Anywhere else, its final next value.
    pub(super) fn lower_next_read(
        &mut self,
        register: &ast::Expr,
        span: Span,
    ) -> ElabResult<Value> {
        if self.comb.is_some()
            && let Some(slot) = self.next_slot(register)?
        {
            let comb = self.comb();
            comb.read_held(slot);
            let node = comb.env[slot].expect("a `.next` always has a value");
            return Ok(Value {
                node,
                ty: comb.slots[slot].ty,
            });
        }
        let ExprKind::Path(path) = &register.kind else {
            unreachable!("a register is a path");
        };
        let register = self.lookup(single_name(path)?)?;
        Ok(self.next_wire(register, span))
    }

    /// Claims every output, value-less `let` and `.next` assigned anywhere in `block`.
    fn claim_targets(&mut self, block: &ast::Block, slots: &mut Vec<Slot>) -> ElabResult<()> {
        self.claim_scope(block, HashMap::new(), slots)
    }

    /// `claim_targets` with `scope` as the block's scope.
    fn claim_scope(
        &mut self,
        block: &ast::Block,
        scope: Locals,
        slots: &mut Vec<Slot>,
    ) -> ElabResult<()> {
        self.comb().scopes.push(scope);
        self.bind_block_constants(block, true)?;

        for statement in &block.statements {
            self.step(statement.span)?;
            match &statement.kind {
                StmtKind::Assign { target, .. } => self.claim_target(target, slots)?,
                StmtKind::Expr(expr) => self.claim_nested_targets(expr, slots)?,
                StmtKind::For {
                    variable,
                    range,
                    body,
                } => {
                    let outer = self.loop_span.replace(statement.span);
                    self.comb_loop(variable, range, &mut |lowerer, scope| {
                        lowerer.step(statement.span)?;
                        lowerer.claim_scope(body, scope, slots)
                    })?;
                    self.loop_span = outer;
                }
                StmtKind::Let { pattern, ty, value } => {
                    // A compile-time `let` binds its value, as lowering does, for
                    // the generate constructs after it. Other locals are recorded,
                    // so a later condition that names one isn't read as a constant.
                    if ty.is_none()
                        && let ast::PatternKind::Path(path) = &pattern.kind
                        && let Some(name) = path.as_single()
                        && let Some(value) = value
                        && let Eval::Value(value) = evaluate(value, self.names())?
                    {
                        let scope = self.comb().scopes.last_mut().expect("a block is open");
                        scope.insert(name.value.clone(), Local::Variable(value));
                        continue;
                    }
                    let mut bound = Vec::new();
                    pattern_names(pattern, &mut bound);
                    let scope = self.comb().scopes.last_mut().expect("a block is open");
                    for name in bound {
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
            ExprKind::Match { scrutinee, arms } => {
                match self.match_kind(scrutinee, arms, expr.span)? {
                    // The arms of the chain: the alternatives and the arm that ends it.
                    MatchKind::Generate { alternatives, last } => {
                        for chained in alternatives.iter().chain([&last]) {
                            let scope = self.chain_scope(chained)?;
                            self.comb().scopes.push(scope);
                            self.claim_nested_targets(&chained.arm.body, slots)?;
                            self.comb().scopes.pop();
                        }
                        Ok(())
                    }
                    MatchKind::Hardware => {
                        for arm in arms {
                            self.claim_nested_targets(&arm.body, slots)?;
                        }
                        Ok(())
                    }
                }
            }
            ExprKind::Block(block) => self.claim_targets(block, slots),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let taken = comptime_condition(condition, self.names())?;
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

    /// What an assignment to `target` stores into: `target` without its
    /// projections. A register's `.next` and an instance's output are no projections.
    fn assigned_root<'e>(&self, target: &'e ast::Expr) -> &'e ast::Expr {
        let mut root = target;
        loop {
            root = match &root.kind {
                ExprKind::Index { value, .. } | ExprKind::Slice { value, .. } => value,
                ExprKind::Field { value, field }
                    if !self.is_instance(value)
                        && !(is_next(&field.value) && self.is_register(value)) =>
                {
                    value
                }
                _ => return root,
            };
        }
    }

    /// Targets other than outputs, value-less `let`s and `.next`s are checked when lowered.
    fn claim_target(&mut self, assigned: &ast::Expr, slots: &mut Vec<Slot>) -> ElabResult<()> {
        // Fields of interfaces the module reads are checked when lowered.
        if let Some((member, name, root)) = self.member_root(assigned)? {
            if let Member::Driven(target) = member
                && !slots.iter().any(|slot| slot.target == target)
            {
                let written = ast::Ident {
                    value: name.clone(),
                    span: root.span,
                };
                self.claim_driver(target, &written, root.span)?;
                let ty = self.signal(target).wire.ty;
                slots.push(Slot {
                    target,
                    name,
                    ty,
                    domain: None,
                    tracked: None,
                });
            }
            return Ok(());
        }
        let assigned = self.assigned_root(assigned);

        let (name, target, ty) = match &assigned.kind {
            ExprKind::Path(path) => {
                let Some(name) = path.as_single() else {
                    return Ok(());
                };
                let Some(target) = self.driven(&name.value) else {
                    return Ok(());
                };
                (name, target, self.signal(target).wire.ty)
            }
            ExprKind::Field { value, field } if is_next(&field.value) => {
                let ExprKind::Path(path) = &value.kind else {
                    return Ok(());
                };
                let Some(name) = path.as_single() else {
                    return Ok(());
                };
                let Some(Binding::Value(register)) = self.binding(&name.value) else {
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
            domain: None,
            tracked: None,
        });
        Ok(())
    }

    /// Lowers a `comb` block by symbolic execution.
    pub(super) fn lower_comb(&mut self, block: &ast::Block, span: Span) -> ElabResult<()> {
        // The claim pass needs scopes to tell the block's locals from constants.
        self.comb = Some(Comb {
            slots: Vec::new(),
            writes: Vec::new(),
            env: Vec::new(),
            scopes: Vec::new(),
            assigned: Vec::new(),
            held: Vec::new(),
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
            writes: Vec::new(),
            env,
            scopes: Vec::new(),
            assigned: Vec::new(),
            held: Vec::new(),
        });

        let lets = self.local_lets.len();
        let lowered = self.lower_comb_block(block);
        let comb = self.comb.take().expect("the block's state is still there");
        // The end of the block reads what each slot holds.
        for slot in 0..comb.held.len() {
            comb.read_held(slot);
        }
        for assigned in &comb.assigned {
            let (read, replaced) = match assigned.replaced {
                Some(replaced) => (assigned.read.get(), replaced),
                None => (true, assigned.span),
            };
            let warning = unused_assignment(&assigned.name, assigned.span, replaced);
            self.elaborator.usage.add(warning, None, Reads::Known(read));
        }
        self.settle_lets(lets);
        lowered?;

        for (slot, value) in comb.slots.iter().zip(&comb.env) {
            match (slot.target, *value) {
                (target @ (Target::Output(_) | Target::Let(_)), Some(driver)) => {
                    let wire = self.signal(target).wire.node;
                    self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver };
                }
                (target @ (Target::Output(_) | Target::Let(_)), None) => {
                    let first = self
                        .signal(target)
                        .drivers
                        .whole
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

        for write in &comb.writes {
            let value = |slot: usize| comb.env[slot].expect("a write port keeps its values");
            let [enable, address, data] = write.slots.map(value);
            let mask = write.mask.map(value);
            self.add_write(write.memory, address, data, enable, mask, write.span);
        }
        Ok(())
    }

    /// A write port inside a `comb` block. It writes on the paths that run it.
    pub(super) fn comb_write(
        &mut self,
        memory: usize,
        address: NodeId,
        data: NodeId,
        mask: Option<NodeId>,
        span: Span,
    ) {
        let enable = self.push_const(Bits::from_bool(true), span);
        let width = |node: NodeId| Ty::U(self.nodes[node.0 as usize].width);
        let (address_ty, data_ty) = (width(address), width(data));
        let mask_ty = mask.map(width);

        let comb = self.comb();
        let port = comb.writes.len();
        let mut add = |part, ty, node| {
            let slot = comb.slots.len();
            comb.slots.push(Slot {
                target: Target::Write(port, part),
                name: Symbol::from("write"),
                ty,
                domain: None,
                tracked: None,
            });
            comb.set(slot, node);
            slot
        };
        let slots = [
            add(WritePart::Enable, Ty::Bool, enable),
            add(WritePart::Address, address_ty, address),
            add(WritePart::Data, data_ty, data),
        ];
        let mask = mask
            .zip(mask_ty)
            .map(|(mask, ty)| add(WritePart::Mask, ty, mask));
        comb.writes.push(CombWrite {
            memory,
            span,
            slots,
            mask,
        });
    }

    fn lower_comb_block(&mut self, block: &ast::Block) -> ElabResult<()> {
        self.lower_comb_scope(block, HashMap::new())
    }

    /// `lower_comb_block` with `scope` as the block's scope.
    fn lower_comb_scope(&mut self, block: &ast::Block, scope: Locals) -> ElabResult<()> {
        self.comb().scopes.push(scope);
        self.bind_block_constants(block, false)?;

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
        let attributes = &statement.attributes;
        let allowed = match &statement.kind {
            StmtKind::Assign { .. } | StmtKind::Let { .. } => {
                check_names(attributes, &["allow"])?;
                allows_unused(attributes)?
            }
            _ => {
                check_attributes(attributes, &[], &[])?;
                false
            }
        };
        match &statement.kind {
            // A block's constants are bound on entering it.
            StmtKind::Empty | StmtKind::Const(_) => Ok(()),
            StmtKind::Assign { target, value } => {
                self.lower_comb_assign(target, value, target.span.join(&value.span), allowed)
            }
            StmtKind::Let { pattern, ty, value } => {
                self.lower_comb_let(pattern, ty.as_ref(), value.as_ref(), allowed)
            }
            StmtKind::Expr(expr) => self.lower_comb_control(expr),
            StmtKind::For {
                variable,
                range,
                body,
            } => self.comb_loop(variable, range, &mut |lowerer, scope| {
                lowerer.lower_comb_scope(body, scope)
            }),
            StmtKind::Return(_) => Err(error(ElabErrorKind::ReturnOutsideFunction, statement.span)),
            StmtKind::Reg { .. } => Err(not_in_comb("declare a register", statement.span)),
            StmtKind::Mem { .. } => Err(not_in_comb("declare a memory", statement.span)),
            StmtKind::Connect { .. } => Err(not_in_comb("connect with `<>`", statement.span)),
            StmtKind::Assertion {
                kind,
                condition,
                message,
            } => self.lower_assertion(*kind, condition, message.as_ref()),
            StmtKind::Stage => Err(error(ElabErrorKind::StageOutsidePipeline, statement.span)),
        }
    }

    /// Runs `iteration` once per loop value, in order, each with a scope holding the variable.
    fn comb_loop(
        &mut self,
        variable: &Option<ast::Ident>,
        range: &ast::LoopRange,
        iteration: &mut dyn FnMut(&mut Self, Locals) -> ElabResult<()>,
    ) -> ElabResult<()> {
        let (variable, mut value, end) = loop_range(variable, range, self.names())?;
        if let Some(variable) = variable {
            self.check_local_name(variable)?;
        }

        while value < end {
            let mut scope = HashMap::new();
            if let Some(variable) = variable {
                let local = Local::Variable(Comptime::Int(value.clone()));
                scope.insert(variable.value.clone(), local);
            }
            iteration(self, scope)?;
            value += 1;
        }
        Ok(())
    }

    /// `ReservedName` if a block-local `name` is a reserved word, and
    /// `DuplicateName` if it repeats a name of the module body. A function
    /// body doesn't see those names, so its locals may.
    pub(super) fn check_local_name(&self, name: &ast::Ident) -> ElabResult<()> {
        check_reserved_word(name)?;
        if self.isolated() {
            return Ok(());
        }
        match self.definition(&name.value) {
            Some(previous) => Err(error(
                ElabErrorKind::DuplicateName(name.value.clone()),
                name.span,
            )
            .with_label(previous, "first defined here")),
            None => Ok(()),
        }
    }

    pub(super) fn lower_comb_control(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        match &expr.kind {
            ExprKind::Block(block) => self.lower_comb_block(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.lower_comb_if(expr.span, condition, then_branch, else_branch.as_deref()),
            ExprKind::Match { scrutinee, arms } => {
                self.lower_comb_match(scrutinee, arms, expr.span)
            }
            ExprKind::Call { callee, .. }
                if matches!(self.function_callee(callee), Ok(Some(_))) =>
            {
                self.lower_statement_expr(expr)
            }
            ExprKind::Call { .. } if self.is_memory_write(expr) => self.lower_memory_write(expr),
            ExprKind::Call { .. } if self.is_memory_read(expr) => {
                self.lower_expr(expr, None)?;
                Ok(())
            }
            ExprKind::Comb(_) => Err(not_in_comb("contain a `comb` block", expr.span)),
            _ => {
                check_expression_statement(expr)?;
                self.lower_statement_expr(expr)
            }
        }
    }

    /// `target = value`, which spans `span` and which `allowed` exempts from
    /// the check for reads.
    fn lower_comb_assign(
        &mut self,
        target: &ast::Expr,
        value: &ast::Expr,
        span: Span,
        allowed: bool,
    ) -> ElabResult<()> {
        let root = match &self.assigned_root(target).kind {
            ExprKind::Path(path) => path.as_single().map(|name| name.span),
            _ => None,
        };
        let outer = std::mem::replace(&mut self.store_root, root);
        let stored = self.store(target, Some((span, !allowed)), &mut |lowerer, ty| {
            let lowered = lowerer.lower_expr(value, Some(ty))?;
            lowerer.expect_type(lowered, ty, value.span)?;
            Ok(lowered)
        });
        self.store_root = outer;
        stored
    }

    /// Assigns the value `produce` makes for the target's type. A projection
    /// reads the whole target, replaces its part, and stores the result.
    /// `whole` is where the statement is and whether it is checked for
    /// reads, for an assignment to the whole of a target.
    fn store(
        &mut self,
        target: &ast::Expr,
        whole: Option<(Span, bool)>,
        produce: &mut dyn FnMut(&mut Self, Ty) -> ElabResult<Value>,
    ) -> ElabResult<()> {
        // Assigning part of something that can't be assigned is the same error as assigning all of it.
        if let Some((member, name, root)) = self.member_root(target)? {
            let slot = self.member_slot(member, name, root.span)?;
            if std::ptr::eq(root, target) {
                let ty = self.comb().slots[slot].ty;
                let value = produce(self, ty)?;
                self.set_slot(slot, value, target.span);
                if let Some((span, checked)) = whole {
                    self.comb().assign_whole(slot, span, checked);
                }
                return Ok(());
            }
        } else {
            let root = self.assigned_root(target);
            if !std::ptr::eq(root, target) {
                self.comb_target(root)?;
            }
        }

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
            ExprKind::Field { value: base, field }
                if !self.is_instance(base)
                    && !(is_next(&field.value) && self.is_register(base)) =>
            {
                let old = self.lower_expr(base, None)?;
                let part = self.part(old.ty, field)?;
                let new = produce(self, part.ty)?;
                (base, self.splice(old, part.lo, new, target.span))
            }
            _ => {
                let slot = self.comb_target(target)?;
                let ty = self.comb().slots[slot].ty;
                let value = produce(self, ty)?;
                self.set_slot(slot, value, target.span);
                if let Some((span, checked)) = whole {
                    self.comb().assign_whole(slot, span, checked);
                }
                return Ok(());
            }
        };
        self.store(base, None, &mut |_, _| Ok(whole))
    }

    /// Sets `slot` to `value`, assigned at `at`. A local annotated `T @ D`
    /// holds it on a wire in `D`.
    fn set_slot(&mut self, slot: usize, value: Value, at: Span) {
        let value = match self.comb().slots[slot].domain.clone() {
            Some((domain, name)) => self.pinned_wire(value, domain, &name, at),
            None => value,
        };
        self.comb().set(slot, value.node);
    }

    /// The slot an assignment inside a `comb` block writes.
    fn comb_target(&mut self, target: &ast::Expr) -> ElabResult<usize> {
        match &target.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                match self.comb().local(&name.value) {
                    Some(Local::Slot(slot)) => return Ok(slot),
                    Some(Local::Value(_) | Local::Let(..) | Local::Variable(_)) => {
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
                let target = self.driven(&name.value);
                if let Some(slot) = target.and_then(|target| self.comb().slot(target)) {
                    return Ok(slot);
                }
                Err(self.assignment_error(name))
            }
            ExprKind::Field {
                value: register,
                field,
            } if is_next(&field.value) && self.is_register(register) => Ok(self
                .next_slot(register)?
                .expect("every `.next` assigned in a block is claimed by it")),
            ExprKind::Field { .. } => Err(self.field_assignment_error(target)),
            _ => unreachable!("indexes and slices are stored through their base"),
        }
    }

    /// A `let` of a `comb` block, which `allowed` exempts from the check for reads.
    fn lower_comb_let(
        &mut self,
        pattern: &ast::Pattern,
        ty: Option<&ast::Type>,
        value: Option<&ast::Expr>,
        allowed: bool,
    ) -> ElabResult<()> {
        let name = match &pattern.kind {
            ast::PatternKind::Path(path) if path.as_single().is_some() => single_name(path)?,
            _ => {
                let value = value.expect("the parser requires a value");
                return self.lower_comb_destructuring(pattern, ty, value, allowed);
            }
        };
        let tracked = !allowed && checked_name(&name.value);
        self.check_local_name(name)?;

        // Without a type, a compile-time value binds that value.
        if ty.is_none()
            && let Some(value) = value
            && let Eval::Value(value) = evaluate(value, self.names())?
        {
            let scope = self.comb().scopes.last_mut().expect("a block is open");
            scope.insert(name.value.clone(), Local::Variable(value));
            return Ok(());
        }

        let (ty, domain) = match ty {
            Some(ty) => {
                let (ty, domain) = self.let_type(ty)?;
                (Some(ty), domain)
            }
            None => (None, None),
        };
        let local = match (ty, value) {
            (_, Some(value)) => {
                let mut lowered = self.lower_expr(value, ty)?;
                if let Some(ty) = ty {
                    self.expect_type(lowered, ty, value.span)?;
                }
                if let Some(domain) = domain {
                    lowered = self.pinned_wire(lowered, domain, name, value.span);
                }
                self.read_local(name.span, lowered);
                match tracked {
                    true => Local::Let(lowered, self.track_let(name)),
                    false => Local::Value(lowered),
                }
            }
            (Some(ty), None) => {
                if super::facts::recording() {
                    self.slot_types.push((name.span, ty));
                }
                let tracked = tracked.then(|| self.track_let(name));
                let comb = self.comb();
                comb.slots.push(Slot {
                    target: Target::Local,
                    name: name.value.clone(),
                    ty,
                    domain: domain.map(|domain| (domain, name.clone())),
                    tracked,
                });
                Local::Slot(comb.slots.len() - 1)
            }
            (None, None) => unreachable!("the parser requires a type or a value"),
        };
        self.comb()
            .scopes
            .last_mut()
            .expect("a block is open")
            .insert(name.value.clone(), local);
        Ok(())
    }

    /// `let pattern = value;` in a `comb` block: each bound name is a local
    /// holding its part. `allowed` exempts them from the check for reads.
    fn lower_comb_destructuring(
        &mut self,
        pattern: &ast::Pattern,
        ty: Option<&ast::Type>,
        value: &ast::Expr,
        allowed: bool,
    ) -> ElabResult<()> {
        let (ty, domain) = match ty {
            Some(ty) => {
                let (ty, domain) = self.let_type(ty)?;
                (Some(ty), domain)
            }
            None => (None, None),
        };
        let whole = self.lower_expr(value, ty)?;
        if let Some(ty) = ty {
            self.expect_type(whole, ty, value.span)?;
        }

        let checked = self.check_irrefutable(pattern, whole.ty)?;
        for (name, lo, ty) in checked.bindings {
            self.check_local_name(name)?;
            let mut part = self.slice(whole, lo, ty, name.span);
            if let Some(domain) = domain {
                part = self.pinned_wire(part, domain, name, value.span);
            }
            self.read_local(name.span, part);
            let local = match !allowed && checked_name(&name.value) {
                true => Local::Let(part, self.track_let(name)),
                false => Local::Value(part),
            };
            self.comb()
                .scopes
                .last_mut()
                .expect("a block is open")
                .insert(name.value.clone(), local);
        }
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
        if let Some(taken) = comptime_condition(condition, self.names())? {
            return match (taken, else_branch) {
                (true, _) => self.lower_comb_block(then_branch),
                (false, Some(otherwise)) => self.lower_comb_control(otherwise),
                (false, None) => Ok(()),
            };
        }

        let select = self.lower_expr(condition, Some(Ty::Bool))?;
        self.expect_type(select, Ty::Bool, condition.span)?;
        self.decide(
            select.node,
            ObservedKind::Condition,
            condition.span,
            Control::Statement,
        );

        let before = self.comb().env.clone();
        let held = self.comb().held.clone();
        self.on_path(select.node, true, |this| this.lower_comb_block(then_branch))?;
        let then_env = std::mem::replace(&mut self.comb().env, before);
        let then_held = std::mem::replace(&mut self.comb().held, held);
        if let Some(otherwise) = else_branch {
            self.on_path(select.node, false, |this| {
                this.lower_comb_control(otherwise)
            })?;
        }
        let else_env = std::mem::take(&mut self.comb().env);

        let merged = self.merge(select.node, &then_env, &else_env, span);
        let comb = self.comb();
        comb.env = merged;
        comb.held = Comb::join(&then_held, &comb.held);
        Ok(())
    }

    /// Joins the two paths of an `if`. A target with different values gets a
    /// mux. A target unassigned on either path stays unassigned, except that
    /// a write port's enable is 0 on a path that doesn't run it, and its
    /// address and data come from the path that does.
    pub(super) fn merge(
        &mut self,
        select: NodeId,
        then: &[Option<NodeId>],
        otherwise: &[Option<NodeId>],
        span: Span,
    ) -> Vec<Option<NodeId>> {
        let length = then.len().max(otherwise.len());
        let mut merged = Vec::with_capacity(length);
        for slot in 0..length {
            let mut then = then.get(slot).copied().flatten();
            let mut otherwise = otherwise.get(slot).copied().flatten();
            match self.comb().write_part(slot) {
                Some(WritePart::Enable) if then.is_none() != otherwise.is_none() => {
                    let zero = Some(self.push_const(Bits::from_bool(false), span));
                    then = then.or(zero);
                    otherwise = otherwise.or(zero);
                }
                Some(WritePart::Address | WritePart::Data | WritePart::Mask) => {
                    then = then.or(otherwise);
                    otherwise = otherwise.or(then);
                }
                _ => {}
            }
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

fn not_in_comb(what: &'static str, span: Span) -> ElabError {
    error(ElabErrorKind::NotInComb(what), span)
}
