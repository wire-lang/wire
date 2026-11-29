//! Generate constructs: expanding compile-time `if` and `for`, and driving arrays per element.

use num_bigint::BigInt;

use crate::ast::{self, ExprKind, PatternKind, StmtKind};
use crate::ir::{NodeId, NodeKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::array::Position;
use super::comb::Target;
use super::comptime::{
    BODY, Comptime, Eval, Names, ScopeId, comptime_condition, evaluate, require,
    typed_constant_label,
};
use super::error::{ElabError, ElabErrorKind, ElabResult, Limit, error, unsupported};
use super::types::Ty;
use super::{Lowerer, Scope, Value, check_attributes};

/// How many steps elaborating one module instance may take.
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

/// A `for` loop's variable, `None` for `_`, and its range with the end excluded.
pub(super) fn loop_range<'e>(
    pattern: &'e ast::Pattern,
    iterable: &ast::Expr,
    names: Names,
) -> ElabResult<(Option<&'e ast::Ident>, BigInt, BigInt)> {
    let variable = match &pattern.kind {
        PatternKind::Wildcard => None,
        PatternKind::Path(path) => match path.as_single() {
            Some(name) => Some(name),
            None => return Err(unsupported("this `for` pattern", pattern.span)),
        },
        _ => return Err(unsupported("this `for` pattern", pattern.span)),
    };

    let ExprKind::Range {
        start,
        end,
        inclusive,
    } = &iterable.kind
    else {
        return Err(unsupported(
            "iterating over anything but a range",
            iterable.span,
        ));
    };

    let bound = |expr: &ast::Expr| match require(expr, names)? {
        Comptime::Int(value) => Ok(value),
        Comptime::Bool(_) => Err(error(ElabErrorKind::NotInteger(Ty::Bool), expr.span)),
    };
    let start = bound(start)?;
    let mut end = bound(end)?;
    if *inclusive {
        end += 1;
    }
    Ok((variable, start, end))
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
            match &statement.kind {
                StmtKind::For {
                    pattern,
                    iterable,
                    body,
                } => {
                    check_attributes(&statement.attributes, &[], &[])?;
                    self.expand_for(statement.span, pattern, iterable, body, scope, expanded)?;
                }
                StmtKind::Expr(expr) if matches!(expr.kind, ExprKind::If { .. }) => {
                    check_attributes(&statement.attributes, &[], &[])?;
                    self.expand_if(expr, scope, expanded)?;
                }
                _ => expanded.push(Expanded {
                    statement: Statement::Stmt(statement),
                    scope,
                }),
            }
        }

        if let Some(tail) = &block.tail {
            self.step(tail.span)?;
            match tail.kind {
                ExprKind::If { .. } => self.expand_if(tail, scope, expanded)?,
                _ => expanded.push(Expanded {
                    statement: Statement::Tail(tail),
                    scope,
                }),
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
        let inner = self.open_scope(scope, None, branch)?;
        self.expand_block(branch, inner, expanded)
    }

    /// `HardwareControlOutsideComb` at `span`, labelling a typed constant that makes `operand` hardware.
    fn outside_comb(&self, span: Span, operand: &ast::Expr) -> ElabError {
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
        pattern: &'a ast::Pattern,
        iterable: &ast::Expr,
        body: &'a ast::Block,
        scope: ScopeId,
        expanded: &mut Vec<Expanded<'a>>,
    ) -> ElabResult<()> {
        self.current = scope;
        let (variable, start, end) = loop_range(pattern, iterable, self.names())?;

        // Every iteration takes a step, so a range longer than the steps left fails before expanding.
        if &end - &start > BigInt::from(MAX_STEPS.saturating_sub(self.steps)) {
            return Err(self.step_limit(span));
        }

        let outer = self.loop_span.replace(span);
        let mut value = start;
        while value < end {
            self.step(span)?;
            let inner = self.open_scope(scope, Some((variable, value.clone())), body)?;
            self.expand_block(body, inner, expanded)?;
            value += 1;
        }
        self.loop_span = outer;
        Ok(())
    }

    /// Enters a scope for `block` inside `parent`, with its loop variable, and evaluates its constants.
    fn open_scope(
        &mut self,
        parent: ScopeId,
        iteration: Option<(Option<&ast::Ident>, BigInt)>,
        block: &'a ast::Block,
    ) -> ElabResult<ScopeId> {
        let variable = iteration.as_ref().and_then(|(variable, _)| *variable);
        let iteration =
            iteration.map(|(variable, value)| (variable.map(|name| name.value.clone()), value));

        self.current = self.module.open(Some(parent), iteration, block);
        self.scopes.push(Scope::default());

        if let Some(variable) = variable {
            self.reserve(variable)?;
        }
        self.declare_constants(block)?;
        self.module
            .constants(self.current)
            .evaluate_all(self.names())?;
        Ok(self.current)
    }

    /// Counts one step. Past the limit, reports at the innermost `for`, else at `span`.
    pub(super) fn step(&mut self, span: Span) -> ElabResult<()> {
        self.steps += 1;
        if self.steps <= MAX_STEPS {
            return Ok(());
        }
        Err(self.step_limit(self.loop_span.unwrap_or(span)))
    }

    fn step_limit(&self, span: Span) -> ElabError {
        let limit = Limit::Steps(self.written.clone());
        error(ElabErrorKind::ElaborationLimit(limit), span)
    }

    /// Records each name assigned element by element, with every scope enclosing such an assignment.
    pub(super) fn find_element_targets(&mut self, statements: &[Expanded<'a>]) {
        for expanded in statements {
            if let Statement::Stmt(statement) = expanded.statement
                && let StmtKind::Assign { target, .. } = &statement.kind
                && let ExprKind::Index { value, .. } = &target.kind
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

    /// Splits `target` into per-element placeholder wires if it is assigned element by element.
    pub(super) fn split_elements(&mut self, target: Target) {
        let signal = self.signal(target);
        let Some(array) = signal.wire.ty.as_array() else {
            return;
        };
        if !self
            .element_targets
            .contains(&(signal.name.clone(), self.current))
        {
            return;
        }

        let (wire, span) = (signal.wire, signal.span);
        let elements: Vec<Value> = (0..array.length)
            .map(|_| self.push_placeholder_wire(array.element, span))
            .collect();
        let value = elements[1..]
            .iter()
            .fold(elements[0], |low, &high| self.concat(high, low, span));
        self.nodes[wire.node.0 as usize].kind = NodeKind::Wire { driver: value.node };

        let elements = elements
            .iter()
            .map(|element| (element.node, None))
            .collect();
        self.signal_mut(target).drivers.elements = Some(elements);
    }

    /// The output or value-less `let` that `base` names, if it is driven element by element.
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
        let wire = elements.expect("driven element by element")[position as usize].0;
        Ok(Some(Value {
            node: wire,
            ty: element,
        }))
    }

    /// `name[index] = value;` for an array driven element by element.
    pub(super) fn lower_element_assign(
        &mut self,
        driven: Target,
        name: &ast::Ident,
        index: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> ElabResult<()> {
        let ty = self.signal(driven).wire.ty;
        let array = ty
            .as_array()
            .expect("only arrays are driven element by element");

        let position = match evaluate(index, self.names())? {
            Eval::Value(Comptime::Int(position)) => position,
            Eval::Value(Comptime::Bool(_)) => {
                return Err(error(ElabErrorKind::NotInteger(Ty::Bool), index.span));
            }
            Eval::Runtime { .. } => return Err(self.outside_comb(index.span, index)),
        };
        let position =
            i128::try_from(&position).map_err(|_| unsupported("indices this large", index.span))?;
        if !(0..i128::from(array.length)).contains(&position) {
            return Err(error(
                ElabErrorKind::IndexOutOfRange {
                    index: position,
                    ty,
                },
                index.span,
            ));
        }

        let wire = self.claim_element(driven, position as usize, name, span)?;
        let driver = self.lower_expr(value, Some(array.element))?;
        self.expect_type(driver, array.element, value.span)?;
        self.nodes[wire.0 as usize].kind = NodeKind::Wire {
            driver: driver.node,
        };
        Ok(())
    }

    /// Claims element `index` of `driven` for the assignment at `span`, and returns its wire.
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
            .expect("driven element by element");
        let (wire, driver) = &mut elements[index];
        if let Some(first) = driver.replace(span) {
            let element = Symbol::from(format!("{}[{index}]", name.value).as_str());
            return Err(error(ElabErrorKind::MultipleDrivers(element), span)
                .with_label(first, "first driven here"));
        }

        // Domain errors and loops through this element then point at its assignment.
        let wire = *wire;
        self.nodes[wire.0 as usize].span = span;
        Ok(wire)
    }
}
