//! Functions: the file's `fn` items, calls to them, and running the
//! statements of function bodies and value blocks.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use num_bigint::BigInt;

use crate::ast::{self, ExprKind, GenericArg, StmtKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::aggregate::pattern_names;
use super::assertion::check_static_assertions;
use super::comb::Local;
use super::comptime::{
    self, BODY, BlockConstants, Budget, Comptime, Eval, Mode, ModuleNames, Names, call_function,
    comptime_condition, evaluate, is_compile_time, no_value, run_compile_time, typed_argument,
};
use super::domain::SYS;
use super::error::{ElabError, ElabErrorKind, ElabResult, Limit, error};
use super::extern_module::check_names;
use super::generate::loop_range;
use super::generics::{NO_PARAMS, Params, Partial, Unbound};
use super::matching::MatchKind;
use super::types::{Ty, lower_type};
use super::unused::{Settled, allows_unused};
use super::value::{Function, Signature, convert, declared_type};
use super::{
    Elaborator, Lowerer, Value, check_attributes, check_reserved_word, duplicate, facts,
    single_name,
};

/// The `fn` items of every file, by key.
#[derive(Default)]
pub(super) struct Functions<'a> {
    items: HashMap<Symbol, &'a ast::FunctionItem>,
    /// The keys of the functions whose bodies have run.
    called: RefCell<HashSet<Symbol>>,
}

impl<'a> Functions<'a> {
    pub(super) fn insert(&mut self, key: Symbol, item: &'a ast::FunctionItem) {
        self.items.entry(key).or_insert(item);
    }

    pub(super) fn get(&self, key: &Symbol) -> Option<&'a ast::FunctionItem> {
        self.items.get(key).copied()
    }

    /// Records that a call runs the body of function `key`.
    pub(super) fn record_call(&self, key: &Symbol) {
        if !self.called.borrow().contains(key) {
            self.called.borrow_mut().insert(key.clone());
        }
    }

    pub(super) fn is_called(&self, key: &Symbol) -> bool {
        self.called.borrow().contains(key)
    }

    /// The keys of the functions called so far.
    pub(super) fn called(&self) -> HashSet<Symbol> {
        self.called.borrow().clone()
    }
}

/// `DuplicateName` if two of `function`'s parameters have the same name.
pub(super) fn check_parameters(function: &ast::FunctionItem) -> ElabResult<()> {
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for param in &function.parameters {
        check_reserved_word(&param.name)?;
        if let Some(first) = seen.insert(&param.name.value, param.name.span) {
            return Err(duplicate(&param.name.value, first, param.name.span));
        }
    }
    Ok(())
}

/// Function value `function` with its open generic arguments bound from
/// `expected`, then from defaults, and its type. Inference binds them from
/// each parameter type against the expected type's, then from the return types.
pub(super) fn resolve_function(
    function: &Function,
    expected: Option<&Signature>,
    span: Span,
    names: Names,
) -> ElabResult<(Function, Signature)> {
    let name = &Symbol::from(function.name());
    let item = names
        .functions
        .get(&function.key)
        .expect("a function value names a function");
    let mut partial = Partial::bound(name, &function.key, &item.generics, function, &[])?;
    if let Some(expected) = expected {
        for (param, declared) in item.parameters.iter().zip(&expected.params) {
            partial.infer_declared(&param.ty, declared, span, names.resolver)?;
        }
        if let (Some(returns), Some(declared)) = (&item.return_type, &expected.returns) {
            partial.infer_declared(returns, declared, span, names.resolver)?;
        }
    }

    let file = Names {
        params: &NO_PARAMS,
        module: None,
        comb: None,
        scope: BODY,
        locals: &[],
        block: None,
        ..names.in_file_of(&function.key)
    };
    let params = partial.finish(Some(span), Unbound::Call, false, file, &|failure| failure)?;
    let signature_names = Names {
        params: &params,
        ..file
    };
    let written = params.written(name, names.domains);
    let trace = |failure| call_label(failure, &written, span);
    let declared = |ty| declared_type(ty, signature_names).map_err(trace);
    let signature = Signature {
        params: item
            .parameters
            .iter()
            .map(|param| declared(&param.ty))
            .collect::<ElabResult<_>>()?,
        returns: match &item.return_type {
            Some(returns) => Some(Box::new(declared(returns)?)),
            None => None,
        },
    };
    let resolved = Function {
        key: function.key.clone(),
        arguments: params.bounds().cloned().map(Some).collect(),
    };
    Ok((resolved, signature))
}

/// The arguments of the call to `callee`, with `parameters`, at `span`, in
/// parameter order: all positional or all named, each parameter exactly once.
pub(super) fn order_arguments<'e>(
    callee: &Symbol,
    parameters: &[ast::Param],
    arguments: &'e [ast::Argument],
    span: Span,
) -> ElabResult<Vec<&'e ast::Argument>> {
    let count = || {
        let count = ElabErrorKind::ArgumentCount {
            callee: callee.clone(),
            expected: parameters.len(),
            found: arguments.len(),
        };
        error(count, span)
    };

    let Some(first) = arguments.first() else {
        return match parameters.is_empty() {
            true => Ok(Vec::new()),
            false => Err(count()),
        };
    };
    if let Some(mixed) = arguments
        .iter()
        .find(|argument| argument.name.is_some() != first.name.is_some())
    {
        return Err(error(ElabErrorKind::MixedArguments, mixed.span));
    }
    if first.name.is_none() {
        return match arguments.len() == parameters.len() {
            true => Ok(arguments.iter().collect()),
            false => Err(count()),
        };
    }

    let mut ordered: Vec<Option<&ast::Argument>> = vec![None; parameters.len()];
    for argument in arguments {
        let name = argument.name.as_ref().expect("every argument is named");
        let Some(index) = parameters
            .iter()
            .position(|param| param.name.value == name.value)
        else {
            return Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            ));
        };
        if let Some(previous) = ordered[index].replace(argument) {
            let first = previous.name.as_ref().expect("every argument is named");
            return Err(duplicate(&name.value, first.span, name.span));
        }
    }
    ordered.into_iter().collect::<Option<_>>().ok_or_else(count)
}

/// The closing brace of `body`, where a path through it ends.
pub(super) fn body_end(body: &ast::Block) -> Span {
    Span::new(
        body.span.source,
        body.span.end.saturating_sub(1),
        body.span.end,
    )
}

/// `UnusedValue` unless `expr` can be an expression statement: a call of
/// a function, module or pipeline, a memory `read` or `write`, or a
/// block-like expression, whose tails are checked as statements in turn.
pub(super) fn check_expression_statement(expr: &ast::Expr) -> ElabResult<()> {
    match &expr.kind {
        ExprKind::Block(_) | ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Comb(_) => {
            Ok(())
        }
        ExprKind::Call { callee, .. } => match &callee.kind {
            ExprKind::Field { field, .. } if !matches!(&field.value, ast::FieldName::Named(name) if matches!(name.as_str(), "read" | "write")) => {
                Err(error(ElabErrorKind::UnusedValue, expr.span))
            }
            _ => Ok(()),
        },
        _ => Err(error(ElabErrorKind::UnusedValue, expr.span)),
    }
}

/// `NotAssignable` for assigning to `target` in a function or value block,
/// where nothing can be assigned.
pub(super) fn not_assignable(target: &ast::Expr) -> ElabError {
    let mut root = target;
    while let ExprKind::Field { value, .. }
    | ExprKind::Index { value, .. }
    | ExprKind::Slice { value, .. } = &root.kind
    {
        root = value;
    }
    let ExprKind::Path(path) = &root.kind else {
        unreachable!("an assignment target is a path with projections");
    };
    match single_name(path) {
        Ok(name) => error(
            ElabErrorKind::NotAssignable(name.value.clone()),
            target.span,
        ),
        Err(failure) => failure,
    }
}

/// `failure`, an error in the call at `site` to `function` as written,
/// labelled with the call. A depth limit keeps only the outermost call's label.
pub(super) fn call_label(mut failure: ElabError, function: &Symbol, site: Span) -> ElabError {
    if failure.kind == ElabErrorKind::ElaborationLimit(Limit::Depth) {
        failure
            .labels
            .retain(|(_, label)| !label.ends_with(", called here"));
    }
    failure.with_label(site, format!("in `{function}`, called here"))
}

/// A call's callee without its generic arguments, and those arguments.
pub(super) fn split_callee(callee: &ast::Expr) -> (&ast::Expr, &[GenericArg]) {
    match &callee.kind {
        ExprKind::Generic { target, arguments } => (target, arguments),
        _ => (callee, &[]),
    }
}

/// The function whose body is being lowered.
#[derive(Debug, Clone)]
pub(super) struct Called {
    /// As written, with its generic arguments.
    name: Symbol,
    /// Its return type, or `None` without `-> T`.
    returns: Option<Ty>,
    pub(super) params: Params,
}

/// How running statements ends.
pub(super) enum Flow {
    /// Every statement ran.
    Next,
    /// A `return` left the function, with its value.
    Return(Option<Value>),
}

/// The function a call names: its item, its key, and the function value
/// it is called through, if any.
pub(super) struct FunctionCallee<'a> {
    pub(super) item: &'a ast::FunctionItem,
    pub(super) key: Symbol,
    pub(super) bound: Option<Function>,
}

impl Elaborator<'_> {
    /// Checks function `key`, whose generic parameters all have defaults,
    /// without a call, and records its error. Its body is lowered with
    /// parameters that have no domain, unless one is `const`: such a
    /// parameter has no value, so only the types of the signature are checked.
    pub(super) fn check_function(&mut self, key: &Symbol) {
        let mark = self.usage.mark();
        let checked = self.lower_uncalled(key);
        let settled = match checked {
            Ok(()) => Settled::Function,
            Err(_) => Settled::Failed,
        };
        self.usage.settle(mark, settled);
        if let Err(failure) = checked
            && failure.kind != ElabErrorKind::Reported
        {
            self.errors.push(failure);
        }
    }

    fn lower_uncalled(&mut self, key: &Symbol) -> ElabResult<()> {
        let function = self.functions.get(key).expect("a function's key");
        let name = &function.name;
        let untraced = |failure| failure;

        let budget = Budget::default();
        let base = self.signature_names(key, &NO_PARAMS, &budget, &name.value);
        let partial = Partial::explicit(&name.value, key, &function.generics, &[], base)?;
        let params = partial.finish(None, Unbound::Missing, true, base, &untraced)?;
        let written = params.written(&name.value, &self.domains);
        let names = self.signature_names(key, &params, &budget, &written);

        let mut types = Vec::new();
        for param in &function.parameters {
            match param.is_const {
                true => drop(declared_type(&param.ty, names)?),
                false => types.push(lower_type(&param.ty, names)?),
            }
        }
        let compile_time = is_compile_time(function);
        match &function.return_type {
            Some(returns) if compile_time => drop(declared_type(returns, names)?),
            Some(returns) => drop(lower_type(returns, names)?),
            None => {}
        }
        if types.len() < function.parameters.len() {
            return Ok(());
        }
        if compile_time {
            let locals = Vec::new();
            return run_compile_time(key, function, locals, name.span, names, &untraced).map(drop);
        }

        let module = ModuleNames::empty(&function.body);
        let mut lowerer = Lowerer::new(self, key, SYS, params.clone(), written, module, budget);
        lowerer.uncalled = true;
        let mut locals = Vec::new();
        for (param, ty) in function.parameters.iter().zip(types) {
            // A wire that nothing drives has no domain.
            let value = lowerer.push_placeholder_wire(ty, param.name.span);
            lowerer.read_local(param.name.span, value);
            locals.push((param.name.value.clone(), Local::Value(value)));
        }
        let lowered = lowerer
            .run_function(key, function, params, locals, name.span, &untraced)
            .and_then(|_| lowerer.unify_domains(&[], &[], &[], &[], &[]))
            .map(|unified| {
                for (node, domain) in lowerer.nodes.iter_mut().zip(unified.nodes) {
                    node.domain = domain;
                }
            });
        if facts::recording() {
            lowerer.record_facts();
        }
        lowered
    }
}

impl<'a> Lowerer<'a, '_> {
    /// The function `callee` names, without generic arguments or with them,
    /// and the value it is if it is a function value.
    pub(super) fn function_callee(
        &self,
        callee: &ast::Expr,
    ) -> ElabResult<Option<FunctionCallee<'a>>> {
        let Some((key, bound)) = comptime::callee(split_callee(callee).0, self.names())? else {
            return Ok(None);
        };
        let function = self.elaborator.functions.get(&key);
        Ok(Some(FunctionCallee {
            item: function.expect("a callee names a function"),
            key,
            bound,
        }))
    }

    /// Whether `expr` calls a function that returns nothing.
    fn is_void_call(&self, expr: &ast::Expr) -> bool {
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return false;
        };
        matches!(
            self.function_callee(callee),
            Ok(Some(function)) if function.item.return_type.is_none()
        )
    }

    /// Whether a function body is being lowered, which sees none of the module's names.
    pub(super) fn isolated(&self) -> bool {
        self.function.is_some()
    }

    /// `NotInFunction` or `NotInPipeline` for instantiating a module at
    /// `span` inside a function or a pipeline.
    pub(super) fn check_instantiation(&self, span: Span) -> ElabResult<()> {
        if self.isolated() || self.in_pipeline() {
            return Err(self.hardware_statement("instantiate a module", span));
        }
        Ok(())
    }

    /// A call to `function`: its value, or `None` if it returns nothing. A
    /// compile-time function runs at elaboration time and its value is a
    /// constant of `expected`. Any other function's hardware is inlined.
    pub(super) fn lower_function_call(
        &mut self,
        called: FunctionCallee<'a>,
        callee: &ast::Expr,
        arguments: &[ast::Argument],
        span: Span,
        expected: Option<Ty>,
    ) -> ElabResult<Option<Value>> {
        let FunctionCallee {
            item: function,
            key,
            bound,
        } = called;
        let (_, generic_arguments) = split_callee(callee);
        if is_compile_time(function) {
            let names = self.names();
            let value = call_function(
                &key,
                function,
                bound.as_ref(),
                generic_arguments,
                arguments,
                span,
                names,
            )?;
            return self.lower_comptime(&value, expected, span).map(Some);
        }

        let ordered = order_arguments(&function.name.value, &function.parameters, arguments, span)?;

        // Generic arguments: explicit, then from the arguments, then from `expected`.
        let name = &function.name.value;
        let label = |failure| call_label(failure, name, span);
        let mut partial = match &bound {
            Some(bound) => {
                Partial::bound(name, &key, &function.generics, bound, generic_arguments)?
            }
            None => Partial::explicit(
                name,
                &key,
                &function.generics,
                generic_arguments,
                self.names(),
            )?,
        };
        let mut constants = Vec::new();
        for (param, argument) in function.parameters.iter().zip(&ordered) {
            if !param.is_const {
                continue;
            }
            let (value, ty) = typed_argument(&argument.value, self.names())?;
            partial.infer_comptime(
                &param.ty,
                &value,
                ty,
                argument.value.span,
                self.elaborator.resolver,
            )?;
            constants.push(value);
        }
        let mut constants = constants.into_iter();
        let parts: Vec<(&ast::Type, &ast::Expr)> = function
            .parameters
            .iter()
            .zip(&ordered)
            .filter(|(param, _)| !param.is_const)
            .map(|(param, argument)| (&param.ty, &argument.value))
            .collect();
        let params_and_locals = self.with_inferred(|lowerer| {
            let returns = &function.return_type;
            let resolver = lowerer.elaborator.resolver;
            lowerer.infer_parts(&mut partial, &parts, false, |partial| {
                match (expected, returns) {
                    (Some(expected), Some(returns)) => {
                        partial.infer(returns, expected, span, resolver)
                    }
                    _ => Ok(()),
                }
            })?;
            let file = lowerer.file_names(&key);
            let params = partial.finish(Some(callee.span), Unbound::Call, false, file, &label)?;
            let written = params.written(name, &lowerer.elaborator.domains);
            let trace = |failure| call_label(failure, &written, span);

            let mut locals = Vec::new();
            for (param, argument) in function.parameters.iter().zip(ordered) {
                let names = Names {
                    params: &params,
                    ..lowerer.file_names(&key)
                };
                let local = if param.is_const {
                    let value = constants.next().expect("a value per const parameter");
                    let declared = declared_type(&param.ty, names).map_err(trace)?;
                    let span = argument.value.span;
                    let name = Some(&param.name.value);
                    Local::Variable(convert(value, &declared, name, span, names)?)
                } else {
                    let ty = lower_type(&param.ty, names).map_err(trace)?;
                    let value = lowerer.lower_part(&argument.value, ty)?;
                    lowerer.read_local(param.name.span, value);
                    Local::Value(value)
                };
                locals.push((param.name.value.clone(), local));
            }
            Ok((params, locals))
        });
        let (params, locals) = params_and_locals?;
        let written = params.written(name, &self.elaborator.domains);
        let trace = |failure| call_label(failure, &written, span);
        self.run_function(&key, function, params, locals, span, &trace)
    }

    /// The value of `function`, the item `key`, called at `span` with generic
    /// arguments `params` and its parameters in `locals`, or `None` if it
    /// returns nothing. `trace` labels its errors.
    fn run_function(
        &mut self,
        key: &Symbol,
        function: &ast::FunctionItem,
        params: Params,
        locals: Vec<(Symbol, Local)>,
        span: Span,
        trace: &dyn Fn(ElabError) -> ElabError,
    ) -> ElabResult<Option<Value>> {
        let written = params.written(&function.name.value, &self.elaborator.domains);
        let names = Names {
            params: &params,
            ..self.file_names(key)
        };
        let returns = match &function.return_type {
            Some(ty) => Some(lower_type(ty, names).map_err(trace)?),
            None => None,
        };

        // The body sees its parameters, its locals and the file's items.
        self.budget.enter(span)?;
        self.elaborator.functions.record_call(key);
        let called = Called {
            name: written.clone(),
            returns,
            params,
        };
        let comb = self.comb.take();
        let locals = std::mem::replace(&mut self.locals, locals);
        let current = std::mem::replace(&mut self.current, BODY);
        let outer = self.function.replace(called);
        let loop_span = self.loop_span.take();
        let file = self.file;
        self.file = self.elaborator.resolver.file_of_key(key).unwrap_or(file);
        let value = self.run_body(&function.body);
        self.file = file;
        self.comb = comb;
        self.locals = locals;
        self.current = current;
        self.function = outer;
        self.loop_span = loop_span;
        self.budget.leave();

        let value = value.map_err(trace)?;
        if returns.is_some() && value.is_none() {
            let mismatch = ElabErrorKind::ReturnMismatch {
                function: written,
                returns: true,
            };
            return Err(trace(error(mismatch, body_end(&function.body))));
        }
        Ok(value)
    }

    /// The names of the file of function `key` alone, which its signature sees.
    fn file_names(&self, key: &Symbol) -> Names<'_> {
        Names {
            params: &NO_PARAMS,
            module: None,
            comb: None,
            scope: BODY,
            locals: &[],
            ..self.names().in_file_of(key)
        }
    }

    /// Runs `block`, the body of the function being called or of a generate
    /// construct at its end, in a local scope of its own: the function's value.
    fn run_body(&mut self, block: &ast::Block) -> ElabResult<Option<Value>> {
        let mark = self.open_locals();
        let value = self.run_body_in_scope(block);
        self.close_locals(mark);
        value
    }

    pub(super) fn run_body_in_scope(&mut self, block: &ast::Block) -> ElabResult<Option<Value>> {
        if let Flow::Return(value) = self.run_statements(block, true)? {
            return Ok(value);
        }
        let Some(tail) = &block.tail else {
            return Ok(None);
        };
        self.step(tail.span)?;
        self.run_tail(tail)
    }

    /// The end of a function body: a generate `if` or `match` runs the branch
    /// it takes, anything else is the function's value. In a function that
    /// returns nothing, a nested block runs, and a hardware `if` or `match`,
    /// which would be a multiplexer of values, is an error.
    fn run_tail(&mut self, tail: &ast::Expr) -> ElabResult<Option<Value>> {
        let void = self
            .function
            .as_ref()
            .is_some_and(|called| called.returns.is_none());
        match &tail.kind {
            ExprKind::Block(block) if void => {
                self.run_branch(block, false)?;
                return Ok(None);
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => match (comptime_condition(condition, self.names())?, else_branch) {
                (Some(true), _) => return self.run_body(then_branch),
                (Some(false), None) => return Ok(None),
                (Some(false), Some(otherwise)) => {
                    return match &otherwise.kind {
                        ExprKind::Block(block) => self.run_body(block),
                        _ => self.run_tail(otherwise),
                    };
                }
                (None, Some(_)) if !void => {}
                (None, _) => return Err(self.outside_comb(tail.span, condition)),
            },
            ExprKind::Match { scrutinee, arms } => {
                match self.match_kind(scrutinee, arms, tail.span)? {
                    MatchKind::Generate { alternatives, last } if alternatives.is_empty() => {
                        for (name, _) in &last.bindings {
                            self.check_local_name(name)?;
                        }
                        let mark = self.open_locals();
                        for (name, value) in last.bindings {
                            self.bind_local(name.value.clone(), Local::Variable(value));
                        }
                        let value = match &last.arm.body.kind {
                            ExprKind::Block(block) => self.run_body_in_scope(block),
                            _ => self.run_tail(&last.arm.body),
                        };
                        self.close_locals(mark);
                        return value;
                    }
                    // In a function with a value, any other `match` is lowered as that value.
                    _ if !void => {}
                    MatchKind::Generate { alternatives, .. } => {
                        let guard = alternatives[0].arm.guard.as_ref();
                        let guard = guard.expect("an alternative's guard reads hardware");
                        return Err(self.outside_comb(tail.span, guard));
                    }
                    MatchKind::Hardware => return Err(self.outside_comb(tail.span, scrutinee)),
                }
            }
            _ => {}
        }
        self.returned(tail)
    }

    /// What `expr` gives the function being called, or the pipeline whose
    /// body is being lowered, lowered with its result type expected.
    fn returned(&mut self, expr: &ast::Expr) -> ElabResult<Option<Value>> {
        let (name, returns) = match (&self.function, &self.pipeline) {
            (Some(called), _) => (called.name.clone(), called.returns),
            (None, Some(pipeline)) => (self.written.clone(), Some(pipeline.returns)),
            (None, None) => unreachable!("only a function or a pipeline returns"),
        };
        let mismatch = |returns| {
            let mismatch = ElabErrorKind::ReturnMismatch {
                function: name.clone(),
                returns,
            };
            error(mismatch, expr.span)
        };
        match (returns, self.is_void_call(expr)) {
            (None, true) => {
                self.lower_statement_expr(expr)?;
                Ok(None)
            }
            (None, false) => Err(mismatch(false)),
            (Some(_), true) => Err(mismatch(true)),
            (Some(ty), false) => {
                let value = self.lower_expr(expr, Some(ty))?;
                self.expect_type(value, ty, expr.span)?;
                Ok(Some(value))
            }
        }
    }

    /// Runs `block`'s statements, but not its tail. `in_body` tells whether
    /// they are in a function's or pipeline's body or a generate construct
    /// in it: `return` leaves a function only there, and `stage;` is
    /// allowed only there in a pipeline.
    pub(super) fn run_statements(&mut self, block: &ast::Block, in_body: bool) -> ElabResult<Flow> {
        self.bind_block_constants(block, false)?;
        for statement in &block.statements {
            self.step(statement.span)?;
            let attributes = &statement.attributes;
            let allowed = match &statement.kind {
                StmtKind::Let { .. } if self.tracks_lets() => {
                    check_names(attributes, &["allow"])?;
                    allows_unused(attributes)?
                }
                _ => {
                    check_attributes(attributes, &[], &[])?;
                    false
                }
            };
            let flow = match &statement.kind {
                // A block's constants are bound on entering it.
                StmtKind::Empty | StmtKind::Const(_) => Flow::Next,
                StmtKind::Let { pattern, ty, value } => {
                    let Some(value) = value else {
                        let what = "declare a `let` without a value";
                        return Err(self.hardware_statement(what, statement.span));
                    };
                    self.run_let(pattern, ty.as_ref(), value, in_body, allowed)?;
                    Flow::Next
                }
                StmtKind::For {
                    variable,
                    range,
                    body,
                } => self.run_for(statement.span, variable, range, body, in_body)?,
                StmtKind::Expr(expr) if self.is_memory_write(expr) => {
                    return Err(error(
                        ElabErrorKind::NotInValueBlock("write a memory"),
                        expr.span,
                    ));
                }
                StmtKind::Expr(expr) => self.run_expr_statement(expr, in_body)?,
                StmtKind::Return(value) => {
                    if !(in_body && self.isolated()) {
                        return Err(error(ElabErrorKind::ReturnOutsideFunction, statement.span));
                    }
                    let value = match value {
                        Some(value) => self.returned(value)?,
                        None => {
                            let called = self.function.as_ref().expect("in a function");
                            if called.returns.is_some() {
                                let mismatch = ElabErrorKind::ReturnMismatch {
                                    function: called.name.clone(),
                                    returns: true,
                                };
                                return Err(error(mismatch, statement.span));
                            }
                            None
                        }
                    };
                    Flow::Return(value)
                }
                StmtKind::Reg { .. } => {
                    return Err(self.hardware_statement("declare a register", statement.span));
                }
                StmtKind::Mem { .. } => {
                    return Err(self.hardware_statement("declare a memory", statement.span));
                }
                StmtKind::Assign { .. } if self.in_pipeline() => {
                    return Err(self.hardware_statement("assign a signal", statement.span));
                }
                StmtKind::Assign { target, .. } => return Err(not_assignable(target)),
                StmtKind::Assertion {
                    kind,
                    condition,
                    message,
                } => {
                    self.lower_assertion(*kind, condition, message.as_ref())?;
                    Flow::Next
                }
                StmtKind::Connect { .. } => {
                    return Err(self.hardware_statement("connect with `<>`", statement.span));
                }
                StmtKind::Stage => {
                    self.run_stage(statement.span, in_body)?;
                    Flow::Next
                }
            };
            if let Flow::Return(value) = flow {
                return Ok(Flow::Return(value));
            }
        }
        Ok(Flow::Next)
    }

    /// `NotInFunction` for `what` at `span` inside a function, `NotInPipeline`
    /// inside a pipeline, else `NotInValueBlock`.
    fn hardware_statement(&self, what: &'static str, span: Span) -> ElabError {
        if self.isolated() {
            error(ElabErrorKind::NotInFunction(what), span)
        } else if self.in_pipeline() {
            error(ElabErrorKind::NotInPipeline(what), span)
        } else {
            error(ElabErrorKind::NotInValueBlock(what), span)
        }
    }

    /// `let pattern: ty = value;`: a compile-time value binds that value,
    /// else each name binds its part of the lowered value. In a pipeline's
    /// body, which `in_body` tells, each part is a named signal. `allowed`
    /// exempts the names from the check for reads.
    fn run_let(
        &mut self,
        pattern: &ast::Pattern,
        ty: Option<&ast::Type>,
        value: &ast::Expr,
        in_body: bool,
        allowed: bool,
    ) -> ElabResult<()> {
        let mut bound = Vec::new();
        pattern_names(pattern, &mut bound);
        for name in &bound {
            self.check_local_name(name)?;
        }

        if ty.is_none()
            && let ast::PatternKind::Path(path) = &pattern.kind
            && let Some(name) = path.as_single()
            && let Eval::Value(value) = evaluate(value, self.names())?
        {
            self.bind_local(name.value.clone(), Local::Variable(value));
            return Ok(());
        }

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
        let named = in_body && self.in_pipeline();
        for (name, lo, ty) in checked.bindings {
            let mut part = self.slice(whole, lo, ty, name.span);
            if let Some(domain) = domain {
                part = self.pinned_wire(part, domain, name, value.span);
            }
            if named {
                part = self.name_in_pipeline(part, &name.value, name.span);
            }
            self.read_local(name.span, part);
            self.bind_let(name, part, allowed);
        }
        Ok(())
    }

    /// Binds `block`'s constants on entering it, in the scope just opened for
    /// it. One with a hardware type is a constant node, but while `claiming` a
    /// `comb` block's targets, it is only a name that isn't compile-time.
    pub(super) fn bind_block_constants(
        &mut self,
        block: &ast::Block,
        claiming: bool,
    ) -> ElabResult<()> {
        let evaluated = {
            let Some(constants) = BlockConstants::new(block, self.names())? else {
                return Ok(());
            };
            check_static_assertions(&block.statements, constants.names(), Mode::Hardware, true)?;
            let mut evaluated = Vec::new();
            for item in constants.items() {
                self.check_local_name(&item.name)?;
                let constant = constants.value(&item.name)?;
                evaluated.push((item.name.value.clone(), item.value.span, constant));
            }
            evaluated
        };

        for (name, span, constant) in evaluated {
            let local = match constant.ty {
                None => Local::Variable(constant.value),
                Some(_) if claiming => Local::Declared,
                Some(ty) => Local::Value(self.lower_comptime(&constant.value, Some(ty), span)?),
            };
            self.bind_local(name, local);
        }
        Ok(())
    }

    /// A `for` loop: its body once per value of the range, each in its own
    /// scope with the loop variable.
    fn run_for(
        &mut self,
        span: Span,
        variable: &Option<ast::Ident>,
        range: &ast::LoopRange,
        body: &ast::Block,
        in_body: bool,
    ) -> ElabResult<Flow> {
        let (variable, mut value, end) = loop_range(variable, range, self.names())?;
        if let Some(variable) = variable {
            self.check_local_name(variable)?;
        }

        // Every iteration takes a step, so a range longer than the steps left fails before running.
        if &end - &value > BigInt::from(self.budget.remaining()) {
            return Err(self.step_limit(span));
        }

        let outer = self.loop_span.replace(span);
        let mut flow = Ok(Flow::Next);
        while value < end {
            if let Err(failure) = self.step(span) {
                flow = Err(failure);
                break;
            }
            let mark = self.open_locals();
            if let Some(variable) = variable {
                let local = Local::Variable(Comptime::Int(value.clone()));
                self.bind_local(variable.value.clone(), local);
            }
            let named = self.in_pipeline();
            if let Some(pipeline) = self.pipeline.as_mut().filter(|_| named) {
                pipeline.iteration.push(value.clone());
            }
            flow = self.run_branch_in_scope(body, in_body);
            if let Some(pipeline) = self.pipeline.as_mut().filter(|_| named) {
                pipeline.iteration.pop();
            }
            self.close_locals(mark);
            if !matches!(flow, Ok(Flow::Next)) {
                break;
            }
            value += 1;
        }
        self.loop_span = outer;
        flow
    }

    /// An expression statement: a generate `if` or `match` runs the branch
    /// it takes, and anything else is lowered and its value dropped.
    fn run_expr_statement(&mut self, expr: &ast::Expr, in_body: bool) -> ElabResult<Flow> {
        match &expr.kind {
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let Some(taken) = comptime_condition(condition, self.names())? else {
                    return Err(self.outside_comb(expr.span, condition));
                };
                match (taken, else_branch.as_deref()) {
                    (true, _) => self.run_branch(then_branch, in_body),
                    (false, None) => Ok(Flow::Next),
                    (false, Some(otherwise)) => match &otherwise.kind {
                        ExprKind::Block(block) => self.run_branch(block, in_body),
                        _ => self.run_expr_statement(otherwise, in_body),
                    },
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let (alternatives, last) = match self.match_kind(scrutinee, arms, expr.span)? {
                    MatchKind::Generate { alternatives, last } => (alternatives, last),
                    MatchKind::Hardware => return Err(self.outside_comb(expr.span, scrutinee)),
                };
                if let Some(alternative) = alternatives.first() {
                    let guard = alternative.arm.guard.as_ref();
                    let guard = guard.expect("an alternative's guard reads hardware");
                    return Err(self.outside_comb(expr.span, guard));
                }

                for (name, _) in &last.bindings {
                    self.check_local_name(name)?;
                }
                let mark = self.open_locals();
                for (name, value) in last.bindings {
                    self.bind_local(name.value.clone(), Local::Variable(value));
                }
                let flow = match &last.arm.body.kind {
                    ExprKind::Block(block) => self.run_branch_in_scope(block, in_body),
                    _ => self.run_expr_statement(&last.arm.body, in_body),
                };
                self.close_locals(mark);
                flow
            }
            // A nested block isn't a generate construct, so `return` doesn't leave the function from it.
            ExprKind::Block(block) => self.run_branch(block, false),
            ExprKind::Comb(_) => Err(self.hardware_statement("contain a `comb` block", expr.span)),
            _ => {
                check_expression_statement(expr)?;
                self.lower_statement_expr(expr)?;
                Ok(Flow::Next)
            }
        }
    }

    /// Runs `block`, a generate construct's body or a nested block in
    /// statement position, in a local scope of its own.
    pub(super) fn run_branch(&mut self, block: &ast::Block, in_body: bool) -> ElabResult<Flow> {
        let mark = self.open_locals();
        let flow = self.run_branch_in_scope(block, in_body);
        self.close_locals(mark);
        flow
    }

    /// `block`'s statements, then its tail as an expression statement.
    fn run_branch_in_scope(&mut self, block: &ast::Block, in_body: bool) -> ElabResult<Flow> {
        if let Flow::Return(value) = self.run_statements(block, in_body)? {
            return Ok(Flow::Return(value));
        }
        let Some(tail) = &block.tail else {
            return Ok(Flow::Next);
        };
        self.step(tail.span)?;
        self.run_expr_statement(tail, in_body)
    }

    /// An expression used as a statement, such as a call to a function that
    /// returns nothing: lowered for its checks, and its value dropped.
    pub(super) fn lower_statement_expr(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        if let Eval::Value(_) = evaluate(expr, self.names())? {
            return Ok(());
        }
        if let ExprKind::Call { callee, arguments } = &expr.kind
            && let Some(called) = self.function_callee(callee)?
        {
            self.lower_function_call(called, callee, arguments, expr.span, None)?;
            return Ok(());
        }
        self.lower_expr(expr, None)?;
        Ok(())
    }

    /// A block used as a value: its statements in a local scope of their
    /// own, then its tail. The same at module level, in `comb` blocks and in functions.
    pub(super) fn lower_value_block(
        &mut self,
        block: &ast::Block,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let mark = self.open_locals();
        let value = self.lower_value_block_in_scope(block, expected);
        self.close_locals(mark);
        value
    }

    fn lower_value_block_in_scope(
        &mut self,
        block: &ast::Block,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        // A `return` here is an error, so the statements always run to the end.
        self.run_statements(block, false)?;
        let Some(tail) = &block.tail else {
            return Err(
                no_value(block.span).with_label(block.span, "a block without a tail has no value")
            );
        };
        self.step(tail.span)?;
        self.lower_expr(tail, expected)
    }
}
