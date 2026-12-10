//! Generate constructs: expanding compile-time `if`, `match` and `for`, and
//! driving arrays, tuples and structs one part at a time.

use num_bigint::BigInt;

use crate::ast::{self, ExprKind, StmtKind};
use crate::ir::{NodeId, NodeKind};
use crate::lexer::Symbol;
use crate::source::{Span, Spanned};

use super::array::Position;
use super::assertion::check_static_assertions;
use super::comb::Target;
use super::comptime::{
    BODY, Comptime, Eval, Mode, Names, ScopeId, comptime_condition, evaluate, integer, require,
    typed_constant_label,
};
use super::error::{ElabError, ElabErrorKind, ElabResult, Limit, error, unsupported};
use super::matching::MatchKind;
use super::types::{Part, Ty};
use super::{Lowerer, Scope, Value, check_attributes, single_name};

/// How many steps one module instance, its signature included, or the file's constants may take.
pub(super) const MAX_STEPS: u64 = 10_000_000;

/// A statement of the expanded module body.
#[derive(Debug, Clone, Copy)]
pub(super) enum Statement<'a> {
    Stmt(&'a ast::Stmt),
    /// A block's final expression, lowered like an expression statement.
    Tail(&'a ast::Expr),
}

/// A statement to elaborate, and the scope it is lowered in.
#[derive(Debug, Clone, Copy)]
pub(super) struct Expanded<'a> {
    pub(super) statement: Statement<'a>,
    pub(super) scope: ScopeId,
}

/// A part of a signal driven one part at a time: `name[index]`, `name.0` or `name.x`.
#[derive(Debug, Clone, Copy)]
pub(super) enum Projection<'e> {
    Index(&'e ast::Expr),
    Field(&'e Spanned<ast::FieldName>),
}

/// How messages name part `index` of `name`, a signal of type `ty`: `taps[1]`, `t.1` or `p.x`.
pub(super) fn part_name(name: &Symbol, ty: Ty, index: usize) -> Symbol {
    let part = match ty.parts() {
        Some(parts) => match &parts[index].name {
            Some(field) => format!("{name}.{field}"),
            None => format!("{name}.{index}"),
        },
        None => format!("{name}[{index}]"),
    };
    Symbol::from(part.as_str())
}

/// A `for` loop's variable, `None` for `_`, and its range with the end excluded.
pub(super) fn loop_range<'e>(
    variable: &'e Option<ast::Ident>,
    range: &ast::LoopRange,
    names: Names,
) -> ElabResult<(Option<&'e ast::Ident>, BigInt, BigInt)> {
    let bound = |expr: &ast::Expr| integer(require(expr, names)?, expr);
    let start = bound(&range.start)?;
    let mut end = bound(&range.end)?;
    if range.inclusive {
        end += 1;
    }
    Ok((variable.as_ref(), start, end))
}

impl<'a> Lowerer<'a, '_> {
    /// The statements of `body` to elaborate, with every generate construct expanded.
    pub(super) fn expand(&mut self, body: &'a ast::Block) -> ElabResult<Vec<Expanded<'a>>> {
        let mut expanded = Vec::new();
        self.expand_block(body, BODY, &mut expanded)?;
        self.current = BODY;
        Ok(expanded)
    }

    fn expand_block(
        &mut self,
        block: &'a ast::Block,
        scope: ScopeId,
        expanded: &mut Vec<Expanded<'a>>,
    ) -> ElabResult<()> {
        for statement in &block.statements {
            self.step(statement.span)?;
            let generate = match &statement.kind {
                StmtKind::For { .. } => true,
                StmtKind::Expr(expr) => {
                    matches!(expr.kind, ExprKind::If { .. } | ExprKind::Match { .. })
                }
                _ => false,
            };
            if !generate {
                expanded.push(Expanded {
                    statement: Statement::Stmt(statement),
                    scope,
                });
                continue;
            }
            let start = expanded.len();
            let done = self.recover(|lowerer| {
                check_attributes(&statement.attributes, &[], &[])?;
                match &statement.kind {
                    StmtKind::For {
                        variable,
                        range,
                        body,
                    } => lowerer.expand_for(statement.span, variable, range, body, scope, expanded),
                    StmtKind::Expr(expr) if matches!(expr.kind, ExprKind::If { .. }) => {
                        lowerer.expand_if(expr, scope, expanded)
                    }
                    StmtKind::Expr(expr) => lowerer.expand_match(expr, scope, expanded),
                    _ => unreachable!("only generate constructs are expanded"),
                }
            })?;
            if done.is_none() {
                expanded.truncate(start);
                self.fail_statement(Statement::Stmt(statement));
            }
        }

        if let Some(tail) = &block.tail {
            self.step(tail.span)?;
            if !matches!(tail.kind, ExprKind::If { .. } | ExprKind::Match { .. }) {
                expanded.push(Expanded {
                    statement: Statement::Tail(tail),
                    scope,
                });
                return Ok(());
            }
            let start = expanded.len();
            let done = self.recover(|lowerer| match tail.kind {
                ExprKind::If { .. } => lowerer.expand_if(tail, scope, expanded),
                _ => lowerer.expand_match(tail, scope, expanded),
            })?;
            if done.is_none() {
                expanded.truncate(start);
                self.fail_statement(Statement::Tail(tail));
            }
        }
        Ok(())
    }

    /// Expands the branch a compile-time condition takes.
    fn expand_if(
        &mut self,
        expr: &'a ast::Expr,
        scope: ScopeId,
        expanded: &mut Vec<Expanded<'a>>,
    ) -> ElabResult<()> {
        let ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } = &expr.kind
        else {
            unreachable!("only `if` expressions are expanded");
        };

        self.current = scope;
        let Some(taken) = comptime_condition(condition, self.names())? else {
            return Err(self.outside_comb(expr.span, condition));
        };

        let branch = match (taken, else_branch.as_deref()) {
            (true, _) => then_branch,
            (false, None) => return Ok(()),
            (false, Some(otherwise)) => match &otherwise.kind {
                ExprKind::Block(block) => block,
                ExprKind::If { .. } => return self.expand_if(otherwise, scope, expanded),
                _ => unreachable!("an `else` is a block or another `if`"),
            },
        };
        let inner = self.open_scope(scope, None, Vec::new(), &branch.statements)?;
        self.expand_block(branch, inner, expanded)
    }

    /// Expands the arm a generate `match` takes, with its binding a
    /// compile-time value in its scope. A guard that reads hardware is
    /// hardware control, which needs a `comb` block.
    fn expand_match(
        &mut self,
        expr: &'a ast::Expr,
        scope: ScopeId,
        expanded: &mut Vec<Expanded<'a>>,
    ) -> ElabResult<()> {
        let ExprKind::Match { scrutinee, arms } = &expr.kind else {
            unreachable!("only `match` expressions are expanded");
        };

        self.current = scope;
        let (alternatives, last) = match self.match_kind(scrutinee, arms, expr.span)? {
            MatchKind::Generate { alternatives, last } => (alternatives, last),
            MatchKind::Hardware => return Err(self.outside_comb(expr.span, scrutinee)),
        };
        if let Some(alternative) = alternatives.first() {
            let guard = alternative.arm.guard.as_ref();
            let guard = guard.expect("an alternative's guard reads hardware");
            return Err(self.outside_comb(expr.span, guard));
        }

        // An arm whose body is an expression is that expression as a statement.
        let body = &last.arm.body;
        let ExprKind::Block(block) = &body.kind else {
            let inner = self.open_scope(scope, None, last.bindings, &[])?;
            match body.kind {
                ExprKind::If { .. } => self.expand_if(body, inner, expanded)?,
                ExprKind::Match { .. } => self.expand_match(body, inner, expanded)?,
                _ => expanded.push(Expanded {
                    statement: Statement::Tail(body),
                    scope: inner,
                }),
            }
            return Ok(());
        };
        let inner = self.open_scope(scope, None, last.bindings, &block.statements)?;
        self.expand_block(block, inner, expanded)
    }

    /// `HardwareControlOutsideComb` at `span`, labelling a typed constant that makes `operand` hardware.
    pub(super) fn outside_comb(&self, span: Span, operand: &ast::Expr) -> ElabError {
        let failure = error(ElabErrorKind::HardwareControlOutsideComb, span);
        match typed_constant_label(operand, self.names()) {
            Some((at, label)) => failure.with_label(at, label),
            None => failure,
        }
    }

    /// Repeats `body` once per value of the loop's range, each in its own scope.
    fn expand_for(
        &mut self,
        span: Span,
        variable: &'a Option<ast::Ident>,
        range: &ast::LoopRange,
        body: &'a ast::Block,
        scope: ScopeId,
        expanded: &mut Vec<Expanded<'a>>,
    ) -> ElabResult<()> {
        self.current = scope;
        let (variable, start, end) = loop_range(variable, range, self.names())?;

        // Every iteration takes a step, so a range longer than the steps left fails before expanding.
        if &end - &start > BigInt::from(self.budget.remaining()) {
            return Err(self.step_limit(span));
        }

        let outer = self.loop_span.replace(span);
        let mut value = start;
        while value < end {
            self.step(span)?;
            let inner = self.open_scope(
                scope,
                Some((variable, value.clone())),
                Vec::new(),
                &body.statements,
            )?;
            self.expand_block(body, inner, expanded)?;
            value += 1;
        }
        self.loop_span = outer;
        Ok(())
    }

    /// Enters a scope for `block` inside `parent`, with its loop variable or
    /// `match` bindings, and evaluates its constants.
    fn open_scope(
        &mut self,
        parent: ScopeId,
        iteration: Option<(Option<&ast::Ident>, BigInt)>,
        bindings: Vec<(&ast::Ident, Comptime)>,
        statements: &'a [ast::Stmt],
    ) -> ElabResult<ScopeId> {
        let variable = iteration.as_ref().and_then(|(variable, _)| *variable);
        let iteration =
            iteration.map(|(variable, value)| (variable.map(|name| name.value.clone()), value));

        self.current = self.module.open(Some(parent), iteration, statements);
        self.scopes.push(Scope::default());

        if let Some(variable) = variable {
            self.reserve(variable)?;
        }
        for (name, value) in bindings {
            self.reserve(name)?;
            self.module.bind(self.current, name.value.clone(), value);
        }
        self.declare_constants(statements)?;
        check_static_assertions(statements, self.names(), Mode::Hardware, false)?;
        let mut errors = Vec::new();
        self.module
            .constants(self.current)
            .evaluate_all(self.names(), &mut errors);
        for failure in errors {
            if failure.stops() {
                return Err(failure);
            }
            self.record(failure);
        }
        Ok(self.current)
    }

    /// Counts one step. Past the limit, reports at the innermost `for`, else at `span`.
    pub(super) fn step(&self, span: Span) -> ElabResult<()> {
        self.budget
            .step(self.loop_span.unwrap_or(span), &self.written)
    }

    pub(super) fn step_limit(&self, span: Span) -> ElabError {
        let limit = Limit::Steps(self.written.clone());
        error(ElabErrorKind::ElaborationLimit(limit), span)
    }

    /// Records each name assigned one part at a time, with every scope enclosing such an assignment.
    /// A register's `.next` is recorded too, which is harmless: only outputs and value-less `let`s are split.
    pub(super) fn find_element_targets(&mut self, statements: &[Expanded<'a>]) {
        for expanded in statements {
            if let Statement::Stmt(statement) = expanded.statement
                && let StmtKind::Assign { target, .. } = &statement.kind
                && let ExprKind::Index { value, .. } | ExprKind::Field { value, .. } = &target.kind
                && let ExprKind::Path(path) = &value.kind
                && let Some(name) = path.as_single()
            {
                for scope in self.module.chain(expanded.scope) {
                    // A scope already recorded has its enclosing scopes recorded too.
                    if !self.element_targets.insert((name.value.clone(), scope)) {
                        break;
                    }
                }
            }
        }
    }

    /// Splits `target` into per-part placeholder wires if it is assigned one part at a time.
    pub(super) fn split_elements(&mut self, target: Target) {
        let signal = self.signal(target);
        let ty = signal.wire.ty;
        let parts: Vec<Ty> = match (ty.as_array(), ty.parts()) {
            (Some(array), _) => vec![array.element; array.length as usize],
            (None, Some(parts)) => parts.into_iter().map(|part| part.ty).collect(),
            (None, None) => return,
        };
        if !self
            .element_targets
            .contains(&(signal.name.clone(), self.current))
        {
            return;
        }

        let (wire, span) = (signal.wire, signal.span);
        let elements: Vec<Value> = parts
            .into_iter()
            .map(|part| self.push_placeholder_wire(part, span))
            .collect();
        let value = self.join_parts(ty, &elements, span);
        self.nodes[wire.node.0 as usize].kind = NodeKind::Wire { driver: value.node };

        let elements = elements
            .iter()
            .map(|element| (element.node, None))
            .collect();
        self.signal_mut(target).drivers.elements = Some(elements);
    }

    /// A value of `ty` made of its parts, in the order `Ty::parts` or the
    /// array's indices give them.
    fn join_parts(&mut self, ty: Ty, parts: &[Value], span: Span) -> Value {
        // Array element 0 is lowest, but the first part of a tuple or struct is highest.
        if ty.as_array().is_some() {
            parts[1..]
                .iter()
                .fold(parts[0], |low, &high| self.concat(high, low, span))
        } else {
            parts[1..]
                .iter()
                .fold(parts[0], |high, &low| self.concat(high, low, span))
        }
    }

    /// `register.next[index] = value;`, `register.next.0 = value;` or
    /// `register.next.x = value;` outside a `comb` block, which drive the
    /// register's next value one part at a time. A part nothing drives holds.
    pub(super) fn lower_next_part_assign(
        &mut self,
        target: &ast::Expr,
        name: &ast::Ident,
        projection: Projection,
        value: &ast::Expr,
    ) -> ElabResult<()> {
        let register = self.lookup(name)?;
        let ty = register.ty;
        let parts: Vec<(Ty, u32)> = match (ty.as_array(), ty.parts()) {
            (Some(array), _) => (0..array.length)
                .map(|index| (array.element, index * array.element.width()))
                .collect(),
            (None, Some(parts)) => parts.iter().map(|part| (part.ty, part.lo)).collect(),
            (None, None) => {
                let written = Symbol::from(self.written_target(target)?.as_str());
                return Err(error(ElabErrorKind::NotAssignable(written), target.span));
            }
        };
        let index = match projection {
            Projection::Index(index) => {
                let Some(array) = ty.as_array() else {
                    return Err(error(ElabErrorKind::NotInteger(ty), target.span));
                };
                let position = self.fixed_index(index)?;
                match usize::try_from(&position) {
                    Ok(position) if position < array.length as usize => position,
                    _ => {
                        let index_value = i128::try_from(&position).unwrap_or(i128::MAX);
                        return Err(error(
                            ElabErrorKind::IndexOutOfRange {
                                index: index_value,
                                of: Symbol::from(ty.to_string().as_str()),
                            },
                            index.span,
                        ));
                    }
                }
            }
            Projection::Field(field) => self.indexed_part(ty, field)?.0,
        };
        let span = target.span;

        if !self.next_parts.contains_key(&register.node) {
            if let Some(&first) = self.assigned_next.get(&register.node) {
                let next = Symbol::from(format!("{}.next", name.value).as_str());
                return Err(error(ElabErrorKind::MultipleDrivers(next), span)
                    .with_label(first, "first driven here"));
            }
            let holds: Vec<Value> = parts
                .iter()
                .map(|&(part, lo)| {
                    let held = self.slice(register, lo, part, name.span);
                    self.push_value(NodeKind::Wire { driver: held.node }, part, name.span)
                })
                .collect();
            let whole = self.join_parts(ty, &holds, name.span);
            self.set_next(register.node, whole.node);
            self.assigned_next.insert(register.node, span);
            let wires = holds.iter().map(|wire| (wire.node, None)).collect();
            self.next_parts.insert(register.node, wires);
        }

        let parts = self
            .next_parts
            .get_mut(&register.node)
            .expect("its parts were just made");
        let (wire, driven) = &mut parts[index];
        let wire = *wire;
        if let Some(first) = driven.replace(span) {
            let next = Symbol::from(format!("{}.next", name.value).as_str());
            let part = part_name(&next, ty, index);
            return Err(error(ElabErrorKind::MultipleDrivers(part), span)
                .with_label(first, "first driven here"));
        }

        let part_ty = parts_type(ty, index);
        let driver = self.lower_expr(value, Some(part_ty))?;
        self.expect_type(driver, part_ty, value.span)?;
        self.nodes[wire.0 as usize].kind = NodeKind::Wire {
            driver: driver.node,
        };
        self.nodes[wire.0 as usize].span = span;
        Ok(())
    }

    /// The output or value-less `let` that `base` names, if it is driven one part at a time.
    pub(super) fn element_target<'e>(
        &self,
        base: &'e ast::Expr,
    ) -> Option<(Target, &'e ast::Ident)> {
        let ExprKind::Path(path) = &base.kind else {
            return None;
        };
        let name = path.as_single()?;
        let driven = self.driven(&name.value)?;
        self.signal(driven)
            .drivers
            .elements
            .is_some()
            .then_some((driven, name))
    }

    /// `base[index]` of an element-driven array. A compile-time index reads that element's wire alone.
    pub(super) fn lower_element_read(
        &mut self,
        base: &ast::Expr,
        index: &ast::Expr,
        span: Span,
    ) -> ElabResult<Option<Value>> {
        let Some((driven, _)) = self.element_target(base) else {
            return Ok(None);
        };
        let array = self.signal(driven).wire;
        let (element, position) = self.lower_position(array, index, span)?;
        let Position::Fixed(position) = position else {
            return Ok(Some(self.element_at(array, element, position, span)));
        };
        let elements = self.signal(driven).drivers.elements.as_ref();
        let wire = elements.expect("driven one part at a time")[position as usize].0;
        Ok(Some(Value {
            node: wire,
            ty: element,
        }))
    }

    /// `base.x` or `base.0` of a tuple or struct driven one part at a time, read from that part's wire alone.
    pub(super) fn lower_part_read(
        &mut self,
        base: &ast::Expr,
        field: &Spanned<ast::FieldName>,
    ) -> ElabResult<Option<Value>> {
        let Some((driven, _)) = self.element_target(base) else {
            return Ok(None);
        };
        let ty = self.signal(driven).wire.ty;
        let (index, part) = self.indexed_part(ty, field)?;
        let elements = self.signal(driven).drivers.elements.as_ref();
        let wire = elements.expect("driven one part at a time")[index].0;
        Ok(Some(Value {
            node: wire,
            ty: part.ty,
        }))
    }

    /// The part of `ty` that `field` names, with its position among the parts.
    fn indexed_part(&self, ty: Ty, field: &Spanned<ast::FieldName>) -> ElabResult<(usize, Part)> {
        let part = self.part(ty, field)?;
        let parts = ty.parts().expect("only tuples and structs have parts");
        let index = parts
            .iter()
            .position(|other| *other == part)
            .expect("a part is one of its type's parts");
        Ok((index, part))
    }

    /// `name[index] = value;`, `name.0 = value;` or `name.x = value;` for a signal driven one part at a time.
    pub(super) fn lower_element_assign(
        &mut self,
        driven: Target,
        name: &ast::Ident,
        projection: Projection,
        value: &ast::Expr,
        span: Span,
    ) -> ElabResult<()> {
        let ty = self.signal(driven).wire.ty;
        let (index, part) = match projection {
            Projection::Index(index) => {
                let Some(array) = ty.as_array() else {
                    return Err(error(ElabErrorKind::NotInteger(ty), span));
                };
                let position = self.fixed_index(index)?;
                let position = i128::try_from(&position)
                    .map_err(|_| unsupported("indices this large", index.span))?;
                if !(0..i128::from(array.length)).contains(&position) {
                    return Err(error(
                        ElabErrorKind::IndexOutOfRange {
                            index: position,
                            of: Symbol::from(ty.to_string().as_str()),
                        },
                        index.span,
                    ));
                }
                (position as usize, array.element)
            }
            Projection::Field(field) => {
                let (index, part) = self.indexed_part(ty, field)?;
                (index, part.ty)
            }
        };

        let wire = self.claim_element(driven, index, name, span)?;
        let driver = self.lower_expr(value, Some(part))?;
        self.expect_type(driver, part, value.span)?;
        self.nodes[wire.0 as usize].kind = NodeKind::Wire {
            driver: driver.node,
        };
        Ok(())
    }

    /// The value of an index into a signal outside a `comb` block, which must be compile-time.
    fn fixed_index(&self, index: &ast::Expr) -> ElabResult<BigInt> {
        match evaluate(index, self.names())? {
            Eval::Value(value) => integer(value, index),
            Eval::Runtime { .. } => Err(self.outside_comb(index.span, index)),
        }
    }

    /// `NotAssignable` for a module-level assignment to a part of a part of
    /// an output or value-less `let`: `q.inner.x = a;` or `taps[0].x = a;`.
    pub(super) fn check_nested_part(&self, target: &ast::Expr) -> ElabResult<()> {
        let mut depth = 0;
        let mut root = target;
        while let ExprKind::Field { value, .. }
        | ExprKind::Index { value, .. }
        | ExprKind::Slice { value, .. } = &root.kind
        {
            root = value;
            depth += 1;
        }

        let ExprKind::Path(path) = &root.kind else {
            return Ok(());
        };
        let Some(driven) = path.as_single().and_then(|name| self.driven(&name.value)) else {
            return Ok(());
        };
        let ty = self.signal(driven).wire.ty;
        if depth < 2 || !matches!(ty, Ty::Array { .. } | Ty::Tuple { .. } | Ty::Struct { .. }) {
            return Ok(());
        }

        let written = Symbol::from(self.written_target(target)?.as_str());
        Err(error(ElabErrorKind::NotAssignable(written), target.span))
    }

    /// `target` as messages name it: `q.inner.x`, `taps[2].x`.
    pub(super) fn written_target(&self, target: &ast::Expr) -> ElabResult<String> {
        Ok(match &target.kind {
            ExprKind::Path(path) => single_name(path)?.value.to_string(),
            ExprKind::Field { value, field } => match &field.value {
                ast::FieldName::Named(name) => format!("{}.{name}", self.written_target(value)?),
                ast::FieldName::Index(index) => format!("{}.{index}", self.written_target(value)?),
            },
            ExprKind::Index { value, index } => {
                let index = self.fixed_index(index)?;
                format!("{}[{index}]", self.written_target(value)?)
            }
            ExprKind::Slice { value, high, low } => {
                let (high, low) = (self.fixed_index(high)?, self.fixed_index(low)?);
                format!("{}[{high}:{low}]", self.written_target(value)?)
            }
            _ => unreachable!("a target is a path with projections"),
        })
    }

    /// Claims part `index` of `driven` for the assignment at `span`, and returns its wire.
    fn claim_element(
        &mut self,
        driven: Target,
        index: usize,
        name: &ast::Ident,
        span: Span,
    ) -> ElabResult<NodeId> {
        let drivers = &mut self.signal_mut(driven).drivers;
        if let Some(whole) = drivers.whole {
            return Err(
                error(ElabErrorKind::MultipleDrivers(name.value.clone()), span)
                    .with_label(whole, "first driven here"),
            );
        }

        let elements = drivers
            .elements
            .as_mut()
            .expect("driven one part at a time");
        let (wire, driver) = &mut elements[index];
        if let Some(first) = driver.replace(span) {
            let ty = self.signal(driven).wire.ty;
            let part = part_name(&name.value, ty, index);
            return Err(error(ElabErrorKind::MultipleDrivers(part), span)
                .with_label(first, "first driven here"));
        }

        // Domain errors and loops through this part then point at its assignment.
        let wire = *wire;
        self.nodes[wire.0 as usize].span = span;
        Ok(wire)
    }
}

/// The type of part `index` of `ty`, an array, tuple or struct.
fn parts_type(ty: Ty, index: usize) -> Ty {
    match (ty.as_array(), ty.parts()) {
        (Some(array), _) => array.element,
        (None, Some(parts)) => parts[index].ty,
        (None, None) => unreachable!("only arrays, tuples and structs have parts"),
    }
}
