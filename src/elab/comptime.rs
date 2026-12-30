//! Compile-time evaluation, and the `const` items it reads.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use num_bigint::{BigInt, Sign};

use crate::ast::{
    self, BinaryOperator, ExprKind, GenericArg, PatternKind, StmtKind, UnaryOperator,
};
use crate::lexer::Symbol;
use crate::source::{Span, Spanned};

use super::aggregate::{TypeItems, enum_path, pattern_names};
use super::assertion::{check_static_assertions, static_failure};
use super::check_reserved_word;
use super::comb::{Comb, Local};
use super::domain::Domains;
use super::error::{
    ElabError, ElabErrorKind, ElabResult, GenericProblem, Limit, error, reported, unsupported,
};
use super::function::{
    Functions, body_end, call_label, check_expression_statement, not_assignable, order_arguments,
    split_callee,
};
use super::generate::{MAX_STEPS, loop_range};
use super::generics::{NO_PARAMS, Params, Partial, Unbound, argument_name};
use super::literal::{constant as typed_bits, literal_type};
use super::matching::{bind_comptime, generate_chain};
use super::types::{MAX_WIDTH, Ty};
pub(super) use super::value::Comptime;
use super::value::{
    self, Declared, Function, admit, convert, declared_type, describe, is_comptime_type, mismatch,
};
use super::{check_attributes, duplicate};
use crate::ir::{DomainId, ResetKind};
use crate::resolve::{FileId, Resolved, Resolver, Target};

/// What an expression is at elaboration time.
pub(super) enum Eval<'e> {
    Value(Comptime),
    /// Depends on something that isn't a compile-time value. `at` is the first such subexpression.
    Runtime {
        at: &'e ast::Expr,
    },
}

/// Whether a `const` with a hardware type evaluates as hardware or as its comptime value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Hardware,
    CompileTime,
}

/// How deep calls and constants may nest.
pub(super) const MAX_DEPTH: usize = 256;

/// Steps and call depth left for one module instance, its signature
/// included, or for the file's constants.
#[derive(Default)]
pub(super) struct Budget {
    steps: Cell<u64>,
    depth: Cell<usize>,
}

impl Budget {
    /// Counts one step at `span`.
    pub(super) fn step(&self, span: Span, owner: &Symbol) -> ElabResult<()> {
        let steps = self.steps.get() + 1;
        self.steps.set(steps);
        if steps <= MAX_STEPS {
            return Ok(());
        }
        Err(error(
            ElabErrorKind::ElaborationLimit(Limit::Steps(owner.clone())),
            span,
        ))
    }

    /// Enters a call at `span`.
    pub(super) fn enter(&self, span: Span) -> ElabResult<()> {
        let depth = self.depth.get();
        if depth == MAX_DEPTH {
            return Err(error(ElabErrorKind::ElaborationLimit(Limit::Depth), span));
        }
        self.depth.set(depth + 1);
        Ok(())
    }

    pub(super) fn leave(&self) {
        self.depth.set(self.depth.get() - 1);
    }

    /// How deep calls and constants nest now.
    pub(super) fn depth(&self) -> usize {
        self.depth.get()
    }

    /// Sets how deep calls and constants nest, as after leaving those an error cut short.
    pub(super) fn set_depth(&self, depth: usize) {
        self.depth.set(depth);
    }

    pub(super) fn remaining(&self) -> u64 {
        MAX_STEPS.saturating_sub(self.steps.get())
    }

    /// The steps taken so far.
    pub(super) fn steps(&self) -> u64 {
        self.steps.get()
    }

    /// Gives back the steps taken since `steps()` returned `steps`.
    pub(super) fn restore(&self, steps: u64) {
        self.steps.set(steps);
    }

    /// Counts `count` steps at `span`, for building a value of that many parts.
    pub(super) fn spend(&self, count: u64, span: Span, owner: &Symbol) -> ElabResult<()> {
        let steps = self.steps.get().saturating_add(count);
        self.steps.set(steps);
        if steps <= MAX_STEPS {
            return Ok(());
        }
        Err(error(
            ElabErrorKind::ElaborationLimit(Limit::Steps(owner.clone())),
            span,
        ))
    }
}

/// A `const` item's value. `ty` is its hardware type, if it has one.
#[derive(Debug, Clone)]
pub(super) struct Constant {
    pub(super) value: Comptime,
    pub(super) ty: Option<Ty>,
}

impl Constant {
    /// A generic argument's or local's value as it is read: a constant of a
    /// hardware type has that type.
    pub(super) fn read(value: Comptime) -> Self {
        match value {
            Comptime::Constant { ty, bits } => Self {
                value: value::from_bits(ty, bits),
                ty: Some(ty),
            },
            value => Self { value, ty: None },
        }
    }
}

enum State {
    Evaluating,
    Done(Constant),
    /// Its definition has an error.
    Failed,
}

/// The `const` items of one scope, each evaluated on first use.
#[derive(Default)]
pub(super) struct Constants<'a> {
    items: Vec<&'a ast::ConstItem>,
    /// The key of each item.
    keys: Vec<Symbol>,
    indices: HashMap<Symbol, usize>,
    states: RefCell<HashMap<Symbol, State>>,
}

impl<'a> Constants<'a> {
    /// Adds `item`, unless the scope has an item of that name. The caller reports the duplicate.
    pub(super) fn insert(&mut self, item: &'a ast::ConstItem) {
        self.insert_key(item.name.value.clone(), item);
    }

    /// Adds `item` under `key`, unless the scope has an item with that key.
    pub(super) fn insert_key(&mut self, key: Symbol, item: &'a ast::ConstItem) {
        if self.contains(&key) {
            return;
        }
        self.indices.insert(key.clone(), self.items.len());
        self.keys.push(key);
        self.items.push(item);
    }

    pub(super) fn get(&self, name: &Symbol) -> Option<&'a ast::ConstItem> {
        self.indices.get(name).map(|&index| self.items[index])
    }

    pub(super) fn contains(&self, name: &Symbol) -> bool {
        self.indices.contains_key(name)
    }

    /// Evaluates every item, so an unused one is still checked, and adds
    /// each error to `errors`. One that stops evaluation ends it.
    pub(super) fn evaluate_all(&self, names: Names, errors: &mut Vec<ElabError>) {
        for (key, item) in self.keys.iter().zip(&self.items) {
            match self.force_key(key, &item.name, names.in_file_of(key)) {
                Ok(_) => {}
                Err(failure) if failure.kind == ElabErrorKind::Reported => {}
                Err(failure) => {
                    let stops = failure.stops();
                    errors.push(failure);
                    if stops {
                        return;
                    }
                }
            }
        }
    }

    /// The item `name` refers to, evaluated with this scope's `names`.
    fn force(&self, name: &ast::Ident, names: Names) -> ElabResult<Option<Constant>> {
        self.force_key(&name.value, name, names)
    }

    /// The item with `key`, named by `name`, evaluated with `names`.
    pub(super) fn force_key(
        &self,
        key: &Symbol,
        name: &ast::Ident,
        names: Names,
    ) -> ElabResult<Option<Constant>> {
        let Some(item) = self.get(key) else {
            return Ok(None);
        };

        match self.states.borrow().get(key) {
            Some(State::Done(constant)) => return Ok(Some(constant.clone())),
            Some(State::Evaluating) => {
                let limit = Limit::Constant(name.value.clone());
                return Err(error(ElabErrorKind::ElaborationLimit(limit), name.span));
            }
            Some(State::Failed) => return Err(reported(name.span)),
            None => {}
        }

        names.budget.enter(name.span)?;
        self.states
            .borrow_mut()
            .insert(key.clone(), State::Evaluating);
        let constant = evaluate_constant(item, names);
        names.budget.leave();

        let Ok(constant) = constant else {
            self.states.borrow_mut().insert(key.clone(), State::Failed);
            return constant.map(Some);
        };
        if super::facts::recording() {
            super::facts::record(item.name.span, constant_fact(&constant, names));
        }
        self.states
            .borrow_mut()
            .insert(key.clone(), State::Done(constant.clone()));
        Ok(Some(constant))
    }
}

/// What hover shows of a constant: its hardware type, if it has one, and its value.
fn constant_fact(constant: &Constant, names: Names) -> super::facts::Fact {
    super::facts::Fact {
        instance: names.owner.clone(),
        ty: constant.ty.map(|ty| ty.to_string()).unwrap_or_default(),
        width: constant.ty.map(Ty::width),
        domain: None,
        item: None,
        element: None,
        methods: &[],
        value: Some(super::value::written(&constant.value, names.domains)),
    }
}

/// A `const` item's value, checked against its type.
pub(super) fn evaluate_constant(item: &ast::ConstItem, names: Names) -> ElabResult<Constant> {
    match &item.ty {
        Some(ty) => typed_value(&item.name.value, ty, &item.value, names),
        None => Ok(Constant {
            value: require(&item.value, names)?,
            ty: None,
        }),
    }
}

/// `value`, converted to `ty`, the type `name` is declared with.
fn typed_value(
    name: &Symbol,
    ty: &ast::Type,
    value: &ast::Expr,
    names: Names,
) -> ElabResult<Constant> {
    match declared_type(ty, names)? {
        Declared::Comptime(kind) => {
            let evaluated = require(value, names)?;
            Ok(Constant {
                value: admit(evaluated, &kind, Some(name), value.span, names)?,
                ty: None,
            })
        }
        Declared::Hardware(lowered) => {
            let bits = typed_bits(value, lowered, names)?;
            Ok(Constant::read(Comptime::Constant { ty: lowered, bits }))
        }
    }
}

/// The `const` items of a block being entered. They may refer to each
/// other in any order, and see the names visible at the block's start.
pub(super) struct BlockConstants<'a> {
    constants: Constants<'a>,
    /// The names visible at the block's start.
    names: Names<'a>,
}

impl<'a> BlockConstants<'a> {
    /// The constants of `block`, entered with `names`, or `None` if it has
    /// none. `DuplicateName` if two have the same name.
    pub(super) fn new(block: &'a ast::Block, names: Names<'a>) -> ElabResult<Option<Self>> {
        let is_constant = |statement: &ast::Stmt| matches!(statement.kind, StmtKind::Const(_));
        if !block.statements.iter().any(is_constant) {
            return Ok(None);
        }

        let mut constants = Constants::default();
        for statement in &block.statements {
            let StmtKind::Const(item) = &statement.kind else {
                continue;
            };
            if let Some(first) = constants.get(&item.name.value) {
                return Err(duplicate(&item.name.value, first.name.span, item.name.span));
            }
            constants.insert(item);
        }
        Ok(Some(Self { constants, names }))
    }

    /// The constants, in the order the block has them.
    pub(super) fn items(&self) -> &[&'a ast::ConstItem] {
        &self.constants.items
    }

    /// The names visible in the block's constants: those at its start, and the constants.
    pub(super) fn names(&self) -> Names<'_> {
        Names {
            block: Some(self),
            ..self.names
        }
    }

    /// The value of constant `name` of the block.
    pub(super) fn value(&self, name: &ast::Ident) -> ElabResult<Constant> {
        let names = self.names();
        let constant = self.constants.force(name, names)?;
        Ok(constant.expect("the block has the constant"))
    }
}

/// A scope of a module body: the body itself, a taken branch, a taken `match` arm or an iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ScopeId(pub(super) usize);

/// The module body's scope, which encloses every other.
pub(super) const BODY: ScopeId = ScopeId(0);

/// The compile-time names of one scope.
struct Scope<'a> {
    parent: Option<ScopeId>,
    /// An iteration's loop variable, `None` for `_`, and its value.
    iteration: Option<(Option<Symbol>, BigInt)>,
    /// The names a generate `match` arm binds, and their values.
    bindings: Vec<(Symbol, Comptime)>,
    constants: Constants<'a>,
    signals: HashSet<Symbol>,
}

/// A module's `const` items, loop variables and signal names, per scope.
pub(super) struct ModuleNames<'a> {
    scopes: Vec<Scope<'a>>,
    /// The module's body.
    pub(super) body: &'a ast::Block,
}

impl<'a> ModuleNames<'a> {
    /// The names of a module without any, for a function checked without a
    /// call, whose body is `body`.
    pub(super) fn empty(body: &'a ast::Block) -> Self {
        let mut names = Self {
            scopes: Vec::new(),
            body,
        };
        names.open(None, None, &[]);
        names
    }

    pub(super) fn new(item: &'a ast::ModuleItem) -> Self {
        let mut names = Self {
            scopes: Vec::new(),
            body: &item.body,
        };
        names.open(None, None, &item.body.statements);

        let ports = item.signature.inputs.iter().chain(&item.signature.outputs);
        names.scopes[BODY.0]
            .signals
            .extend(ports.map(|port| port.name.value.clone()));
        names
    }

    /// Adds a scope for `block`, inside `parent`, with the block's own constants and signals.
    pub(super) fn open(
        &mut self,
        parent: Option<ScopeId>,
        iteration: Option<(Option<Symbol>, BigInt)>,
        statements: &'a [ast::Stmt],
    ) -> ScopeId {
        let mut constants = Constants::default();
        let mut signals = HashSet::new();

        for statement in statements {
            match &statement.kind {
                StmtKind::Const(constant) => {
                    constants.insert(constant);
                }
                StmtKind::Reg { name, .. } | StmtKind::Mem { name, .. } => {
                    signals.insert(name.value.clone());
                }
                StmtKind::Let { pattern, .. } => {
                    let mut bound = Vec::new();
                    pattern_names(pattern, &mut bound);
                    signals.extend(bound.into_iter().map(|name| name.value.clone()));
                }
                _ => {}
            }
        }

        self.scopes.push(Scope {
            parent,
            iteration,
            bindings: Vec::new(),
            constants,
            signals,
        });
        ScopeId(self.scopes.len() - 1)
    }

    /// Binds `name` to `value` in `scope`, the scope of a generate `match` arm.
    pub(super) fn bind(&mut self, scope: ScopeId, name: Symbol, value: Comptime) {
        self.scopes[scope.0].bindings.push((name, value));
    }

    /// `scope` and the scopes enclosing it, innermost first.
    pub(super) fn chain(&self, scope: ScopeId) -> impl Iterator<Item = ScopeId> + '_ {
        std::iter::successors(Some(scope), |&scope| self.scopes[scope.0].parent)
    }

    pub(super) fn constants(&self, scope: ScopeId) -> &Constants<'a> {
        &self.scopes[scope.0].constants
    }

    /// The values of the loops enclosing `scope`, outermost first.
    pub(super) fn iteration(&self, scope: ScopeId) -> Vec<BigInt> {
        let mut values: Vec<BigInt> = self
            .chain(scope)
            .filter_map(|scope| Some(self.scopes[scope.0].iteration.as_ref()?.1.clone()))
            .collect();
        values.reverse();
        values
    }

    /// The value of the loop variable or `match` binding `name` visible in `scope`, if there is one.
    fn variable(&self, scope: ScopeId, name: &Symbol) -> Option<Comptime> {
        self.chain(scope).find_map(|scope| {
            let scope = &self.scopes[scope.0];
            if let Some((Some(variable), value)) = &scope.iteration
                && variable == name
            {
                return Some(Comptime::Int(value.clone()));
            }
            scope
                .bindings
                .iter()
                .find(|(binding, _)| binding == name)
                .map(|(_, value)| value.clone())
        })
    }

    /// Whether a `const`, loop variable or `match` binding named `name` is visible in `scope`.
    pub(super) fn is_comptime(&self, scope: ScopeId, name: &Symbol) -> bool {
        self.variable(scope, name).is_some()
            || self
                .chain(scope)
                .any(|scope| self.scopes[scope.0].constants.contains(name))
    }

    fn is_signal(&self, scope: ScopeId, name: &Symbol) -> bool {
        self.chain(scope)
            .any(|scope| self.scopes[scope.0].signals.contains(name))
    }
}

/// The compile-time names visible at a position.
#[derive(Clone, Copy)]
pub(super) struct Names<'n> {
    pub(super) params: &'n Params,
    pub(super) domains: &'n Domains,
    /// The `const` items of every file, by key.
    pub(super) constants: &'n Constants<'n>,
    /// The packages, items and imports, which say what a name in a file's scope names.
    pub(super) resolver: &'n Resolver,
    /// The file whose scope names are looked up in.
    pub(super) file: FileId,
    /// The structs, enums, aliases and interfaces of every file, by key.
    pub(super) types: &'n TypeItems<'n>,
    /// The `fn` items of every file, by key.
    pub(super) functions: &'n Functions<'n>,
    /// `None` for file constants, generic parameter defaults and function bodies.
    pub(super) module: Option<&'n ModuleNames<'n>>,
    /// The scope of `module` that names are looked up from.
    pub(super) scope: ScopeId,
    /// The `comb` block being lowered, whose locals hide file constants.
    pub(super) comb: Option<&'n Comb>,
    /// The locals outside a `comb` block, innermost last: `match` bindings, a
    /// function's parameters, and the `let`s of function bodies and value blocks.
    pub(super) locals: &'n [(Symbol, Local)],
    /// The constants of the block whose constant is being evaluated. Those
    /// of the blocks around it are found through it.
    pub(super) block: Option<&'n BlockConstants<'n>>,
    /// The steps and call depth left.
    pub(super) budget: &'n Budget,
    /// Whose steps `budget` counts, as `Limit::Steps` names it.
    pub(super) owner: &'n Symbol,
}

/// What a path names: an item, by key, the segment naming it, and the
/// segments after it, which name a variant or a function of the item.
pub(super) struct PathItem<'p> {
    pub(super) key: Symbol,
    pub(super) name: &'p ast::Ident,
    pub(super) rest: &'p [ast::Ident],
}

/// What `Names::find` finds.
enum Found<'n> {
    Local(Local),
    Constant(&'n BlockConstants<'n>),
}

impl<'n> Names<'n> {
    /// What `name` refers to among the locals and the constants of the
    /// blocks being entered, innermost first.
    fn find(&self, name: &Symbol) -> Option<Found<'n>> {
        let mut end = self.locals.len();
        let mut block = self.block;
        loop {
            // The locals bound since the block's start hide its constants.
            let start = block.map_or(0, |block| block.names.locals.len()).min(end);
            let local = self.locals[start..end]
                .iter()
                .rev()
                .find(|(bound, _)| bound == name);
            if let Some((_, local)) = local {
                return Some(Found::Local(local.clone()));
            }
            let Some(constants) = block else {
                break;
            };
            if constants.constants.contains(name) {
                return Some(Found::Constant(constants));
            }
            end = start;
            block = constants.names.block;
        }
        self.comb
            .and_then(|comb| comb.local(name))
            .map(Found::Local)
    }

    /// Whether `name` is a signal here, which hides file constants and domains.
    pub(super) fn is_signal(&self, name: &Symbol) -> bool {
        match self.find(name) {
            Some(Found::Local(local)) => return !matches!(local, Local::Variable(_)),
            Some(Found::Constant(_)) => return false,
            None => {}
        }
        self.module
            .is_some_and(|module| module.is_signal(self.scope, name))
    }

    /// Whether `name` is a generic parameter, a constant, a loop variable,
    /// a `match` binding or another compile-time local here.
    pub(super) fn is_comptime(&self, name: &Symbol) -> bool {
        match self.find(name) {
            Some(Found::Local(local)) => return matches!(local, Local::Variable(_)),
            Some(Found::Constant(_)) => return true,
            None => {}
        }
        !self.is_signal(name)
            && (self.params.contains(name)
                || self
                    .module
                    .is_some_and(|module| module.is_comptime(self.scope, name))
                || self
                    .item_key(name)
                    .is_some_and(|key| self.constants.contains(&key)))
    }

    /// Whether `name` names a `fn` item in the file's scope.
    pub(super) fn is_function(&self, name: &Symbol) -> bool {
        self.item_key(name)
            .is_some_and(|key| self.functions.get(&key).is_some())
    }

    /// The generic parameters of the interface `path` names, or `None` if
    /// it names none. Generic parameters don't hide it here.
    pub(super) fn interface_generics(&self, path: &ast::Path) -> Option<&'n [ast::GenericParam]> {
        let item = self.path_item(path).ok()??;
        if !item.rest.is_empty() {
            return None;
        }
        self.types.interface_generics(&item.key)
    }

    pub(super) fn is_domain(&self, name: &Symbol) -> bool {
        !self.is_signal(name)
            && (self.params.is_domain(name)
                || self
                    .item_key(name)
                    .is_some_and(|key| self.domains.find(&key).is_some()))
    }

    /// The domain `name` refers to: a domain parameter, else a domain item.
    pub(super) fn domain(&self, name: &ast::Ident) -> ElabResult<DomainId> {
        if let Some(id) = self.params.domain(&name.value) {
            return Ok(id);
        }
        match self.item(name)? {
            Some(key) => self.domains.find(&key),
            None => None,
        }
        .ok_or_else(|| error(ElabErrorKind::UnknownName(name.value.clone()), name.span))
    }

    /// The key of the item `name` names in the file's scope, or `None` if it
    /// names none. Locals, parameters and signals don't hide it here.
    pub(super) fn item(&self, name: &ast::Ident) -> ElabResult<Option<Symbol>> {
        match self.resolver.lookup(self.file, name)? {
            Some(Target::Item(item)) => Ok(Some(self.resolver.item(item).key.clone())),
            Some(Target::Package(_)) | None => Ok(None),
        }
    }

    /// `item` without its errors: `None` where looking `name` up fails too.
    fn item_key(&self, name: &Symbol) -> Option<Symbol> {
        match self.resolver.find(self.file, name)? {
            Target::Item(item) => Some(self.resolver.item(item).key.clone()),
            Target::Package(_) => None,
        }
    }

    /// The item `path` names: the key of the item, the segment that names
    /// it, and the segments after it. `None` if its first segment names
    /// nothing in the file's scope, or if the path names a package.
    pub(super) fn path_item<'p>(&self, path: &'p ast::Path) -> ElabResult<Option<PathItem<'p>>> {
        self.segments_item(&path.segments)
    }

    /// `path_item` for the path made of `segments`.
    pub(super) fn segments_item<'p>(
        &self,
        segments: &'p [ast::Ident],
    ) -> ElabResult<Option<PathItem<'p>>> {
        let Some(resolved) = self.resolver.resolve(self.file, segments)? else {
            return Ok(None);
        };
        let Target::Item(item) = resolved.target else {
            return Ok(None);
        };
        let named = segments.len() - resolved.rest.len() - 1;
        Ok(Some(PathItem {
            key: self.resolver.item(item).key.clone(),
            name: &segments[named],
            rest: resolved.rest,
        }))
    }

    /// Whether `path` names a package.
    pub(super) fn is_package(&self, path: &ast::Path) -> ElabResult<bool> {
        Ok(matches!(
            self.resolver.resolve(self.file, &path.segments)?,
            Some(Resolved {
                target: Target::Package(_),
                ..
            })
        ))
    }

    /// These names, looked up in the file that declares the item `key`.
    pub(super) fn in_file_of(self, key: &Symbol) -> Self {
        match self.resolver.file_of_key(key) {
            Some(file) => Names { file, ..self },
            None => self,
        }
    }

    /// The constant `name` stands for: a generic parameter's value, a `const`
    /// item, a loop variable, a generate `match` binding or another compile-time local.
    pub(super) fn constant(self, name: &ast::Ident) -> ElabResult<Option<Constant>> {
        match self.find(&name.value) {
            Some(Found::Local(Local::Variable(value))) => return Ok(Some(Constant::read(value))),
            Some(Found::Local(_)) => return Ok(None),
            Some(Found::Constant(constants)) => return constants.value(name).map(Some),
            None => {}
        }

        if self.is_signal(&name.value) {
            return Ok(None);
        }

        if let Some(value) = self.params.value(&name.value) {
            return Ok(Some(Constant::read(value.clone())));
        }

        if let Some(module) = self.module {
            if let Some(value) = module.variable(self.scope, &name.value) {
                return Ok(Some(Constant::read(value)));
            }
            for scope in module.chain(self.scope) {
                let names = Names {
                    comb: None,
                    scope,
                    locals: &[],
                    block: None,
                    ..self
                };
                if let Some(constant) = module.constants(scope).force(name, names)? {
                    return Ok(Some(constant));
                }
            }
        }

        let Some(key) = self.item(name)? else {
            return Ok(None);
        };
        let scope = Names {
            params: &NO_PARAMS,
            module: None,
            comb: None,
            locals: &[],
            block: None,
            ..self.in_file_of(&key)
        };
        self.constants.force_key(&key, name, scope)
    }

    /// The constant a qualified `path` names, or `None` if it names no `const` item.
    pub(super) fn path_constant(self, path: &ast::Path) -> ElabResult<Option<Constant>> {
        let Some(named) = self.path_item(path)? else {
            return Ok(None);
        };
        if !named.rest.is_empty() || !self.constants.contains(&named.key) {
            return Ok(None);
        }
        let scope = Names {
            params: &NO_PARAMS,
            module: None,
            comb: None,
            locals: &[],
            block: None,
            ..self.in_file_of(&named.key)
        };
        self.constants.force_key(&named.key, named.name, scope)
    }
}

/// The value of an operand. Returns `Runtime` from the caller if it has none.
macro_rules! operand {
    ($expr:expr, $names:expr, $mode:expr) => {
        match eval($expr, $names, $mode)? {
            Eval::Value(value) => value,
            runtime => return Ok(runtime),
        }
    };
}

/// What `expr` is in a hardware expression, where a `const` with a hardware type stays hardware.
pub(super) fn evaluate<'e>(expr: &'e ast::Expr, names: Names) -> ElabResult<Eval<'e>> {
    eval(expr, names, Mode::Hardware)
}

/// `expr` in `mode`. An attempt that needs hardware gives back its steps,
/// since lowering spends them again. One that fails keeps them.
fn eval<'e>(expr: &'e ast::Expr, names: Names, mode: Mode) -> ElabResult<Eval<'e>> {
    let steps = names.budget.steps();
    let evaluated = attempt(expr, names, mode)?;
    if let Eval::Runtime { .. } = evaluated {
        names.budget.restore(steps);
    }
    Ok(evaluated)
}

fn attempt<'e>(expr: &'e ast::Expr, names: Names, mode: Mode) -> ElabResult<Eval<'e>> {
    let runtime = Eval::Runtime { at: expr };
    let value = match &expr.kind {
        ExprKind::Int(literal) => Comptime::Int(BigInt::from(literal.value.clone())),
        ExprKind::Bool(value) => Comptime::Bool(*value),
        ExprKind::String(text) => Comptime::Str(Symbol::from(&**text)),
        ExprKind::Parenthesized(inner) => return eval(inner, names, mode),
        ExprKind::Block(block) if block.statements.is_empty() => match &block.tail {
            Some(tail) => return eval(tail, names, mode),
            None => return Ok(runtime),
        },
        ExprKind::Block(_) | ExprKind::If { .. } | ExprKind::Match { .. } => {
            return value_of(expr, names, mode);
        }
        ExprKind::Call { callee, arguments } => {
            return call(expr, callee, arguments, names, mode);
        }
        ExprKind::Path(path) => {
            let Some(name) = path.as_single() else {
                if let Some(constant) = names.path_constant(path)? {
                    if constant.ty.is_some() && mode == Mode::Hardware {
                        return Ok(runtime);
                    }
                    return Ok(Eval::Value(constant.value));
                }
                if let Some(function) = path_function_value(path, &[], names)? {
                    return Ok(Eval::Value(function));
                }
                return literal(expr, names, mode);
            };
            match names.constant(name)? {
                Some(constant) if constant.ty.is_none() || mode == Mode::CompileTime => {
                    constant.value
                }
                Some(_) => return Ok(runtime),
                None if names.is_signal(&name.value) => return Ok(runtime),
                None => match function_value(name, &[], names)? {
                    Some(function) => function,
                    None => return Ok(runtime),
                },
            }
        }
        ExprKind::Generic { target, arguments } => {
            let ExprKind::Path(path) = &target.kind else {
                return Ok(runtime);
            };
            let Some(name) = path.as_single() else {
                return match path_function_value(path, arguments, names)? {
                    Some(function) => Ok(Eval::Value(function)),
                    None => Ok(runtime),
                };
            };
            if names.constant(name)?.is_some() || names.is_signal(&name.value) {
                return Ok(runtime);
            }
            match function_value(name, arguments, names)? {
                Some(function) => function,
                None => return Ok(runtime),
            }
        }
        ExprKind::Struct { .. } => return literal(expr, names, mode),
        ExprKind::Unary { operator, operand } => {
            let value = operand!(operand, names, mode);
            match (operator, value) {
                (UnaryOperator::Negate, value) => Comptime::Int(-integer(value, operand)?),
                (UnaryOperator::Not, Comptime::Bool(value)) => Comptime::Bool(!value),
                (UnaryOperator::Not, value) => Comptime::Int(-integer(value, operand)? - 1),
            }
        }
        ExprKind::Binary {
            left,
            operator,
            right,
        } => return binary(expr, left, *operator, right, names, mode),
        ExprKind::Tuple(elements) if !elements.is_empty() => {
            let mut values = Vec::new();
            for element in elements {
                values.push(operand!(element, names, mode));
            }
            Comptime::Tuple(values)
        }
        ExprKind::Array(elements) => {
            let mut values = Vec::new();
            for element in elements {
                values.push(operand!(element, names, mode));
            }
            Comptime::Array(values)
        }
        ExprKind::ArrayRepeat { value, length } => {
            let element = operand!(value, names, mode);
            let count = comptime_length(length, names)?;
            let size = value::size(&element).saturating_mul(u64::from(count));
            names.budget.spend(size, expr.span, names.owner)?;
            Comptime::Array(vec![element; count as usize])
        }
        ExprKind::Field { value, field } => match domain_field(value, field, names)? {
            Some((_, DomainField::Asserted)) => return Ok(runtime),
            Some((domain, asked)) => {
                let reset = names.domains.get(domain).reset.as_ref();
                Comptime::Bool(match asked {
                    DomainField::Exists => reset.is_some(),
                    _ => reset.is_some_and(|reset| reset.kind == ResetKind::Async),
                })
            }
            None => {
                let base = operand!(value, names, mode);
                value::field(&base, field)?
            }
        },
        ExprKind::Index { value, index } => {
            let base = operand!(value, names, mode);
            let position = operand!(index, names, mode);
            if let Comptime::Str(_) | Comptime::Tuple(_) | Comptime::Function(_) = base {
                let expected = Symbol::from("an array");
                return Err(value::mismatch(None, expected, describe(&base), value.span));
            }
            if value::elements(&base).is_none() {
                return Ok(runtime);
            }
            let position = integer(position, index)?;
            value::element(&base, &position, index.span)?.expect("an array")
        }
        _ => return Ok(runtime),
    };
    Ok(Eval::Value(value))
}

/// The domain and the field that `D.has_reset`, `D.async_reset` or
/// `D.in_reset` reads, for a domain or domain parameter `D` or a path to a
/// domain, or `None` if `value` names no domain. Any other field of a
/// domain is `UnknownName`. An inferred `D` is not known yet:
/// `InvalidGenericArgument`.
pub(super) fn domain_field(
    value: &ast::Expr,
    field: &Spanned<ast::FieldName>,
    names: Names,
) -> ElabResult<Option<(DomainId, DomainField)>> {
    let ExprKind::Path(path) = &value.kind else {
        return Ok(None);
    };
    let (domain, asked) = match path.as_single() {
        Some(name) => {
            if !names.is_domain(&name.value) || names.constant(name)?.is_some() {
                return Ok(None);
            }
            let asked = domain_field_kind(field)?;
            if names.params.is_domain(&name.value) && names.params.domain(&name.value).is_none() {
                let problem = GenericProblem::InferredDomain(name.value.clone());
                return Err(error(
                    ElabErrorKind::InvalidGenericArgument(problem),
                    name.span,
                ));
            }
            (names.domain(name)?, asked)
        }
        // A path that fails to resolve is left to the general evaluation,
        // which reports it.
        None => match names.path_item(path).ok().flatten() {
            Some(item) if item.rest.is_empty() => match names.domains.find(&item.key) {
                Some(domain) => (domain, domain_field_kind(field)?),
                None => return Ok(None),
            },
            _ => return Ok(None),
        },
    };
    Ok(Some((domain, asked)))
}

/// The fields of a domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DomainField {
    /// `has_reset`.
    Exists,
    /// `async_reset`.
    IsAsync,
    /// `in_reset`, a hardware value: whether the domain's reset is asserted.
    Asserted,
}

/// Which field of a domain `field` names: `has_reset`, `async_reset` or
/// `in_reset`.
fn domain_field_kind(field: &Spanned<ast::FieldName>) -> ElabResult<DomainField> {
    let name = match &field.value {
        ast::FieldName::Named(name) if name.as_str() == "has_reset" => {
            return Ok(DomainField::Exists);
        }
        ast::FieldName::Named(name) if name.as_str() == "async_reset" => {
            return Ok(DomainField::IsAsync);
        }
        ast::FieldName::Named(name) if name.as_str() == "in_reset" => {
            return Ok(DomainField::Asserted);
        }
        ast::FieldName::Named(name) => name.clone(),
        ast::FieldName::Index(index) => Symbol::from(index.to_string().as_str()),
    };
    Err(error(ElabErrorKind::UnknownName(name), field.span))
}

/// The length `[x; N]` gives a comptime array.
fn comptime_length(length: &ast::Expr, names: Names) -> ElabResult<u32> {
    match require(length, names)? {
        Comptime::Int(value) if value.sign() != Sign::Minus => {
            u32::try_from(&value).map_err(|_| unsupported("this array length", length.span))
        }
        value => Err(mismatch(
            Some(&Symbol::from("length")),
            Symbol::from("a `uint`"),
            describe(&value),
            length.span,
        )),
    }
}

/// A struct literal or enum value in compile-time code: a constant of its
/// type. In a hardware expression it is lowered as hardware.
fn literal<'e>(expr: &'e ast::Expr, names: Names, mode: Mode) -> ElabResult<Eval<'e>> {
    if mode == Mode::Hardware {
        return Ok(Eval::Runtime { at: expr });
    }
    let Some(ty) = literal_type(expr, names)? else {
        return Ok(Eval::Runtime { at: expr });
    };
    let bits = typed_bits(expr, ty, names)?;
    Ok(Eval::Value(value::from_bits(ty, bits)))
}

/// Function `name` as a value, with explicit generic `arguments`, or
/// `None` if the file has no function of that name.
fn function_value(
    name: &ast::Ident,
    arguments: &[GenericArg],
    names: Names,
) -> ElabResult<Option<Comptime>> {
    match names.item(name)? {
        Some(key) => keyed_function_value(&key, name, arguments, names),
        None => Ok(None),
    }
}

/// The function a qualified `path` names as a value, with explicit generic
/// `arguments`, or `None` if it names no function.
fn path_function_value(
    path: &ast::Path,
    arguments: &[GenericArg],
    names: Names,
) -> ElabResult<Option<Comptime>> {
    match names.path_item(path)? {
        Some(item) if item.rest.is_empty() => {
            keyed_function_value(&item.key, item.name, arguments, names)
        }
        _ => Ok(None),
    }
}

/// Function `key`, named by `name`, as a value, or `None` if `key` is no function.
fn keyed_function_value(
    key: &Symbol,
    name: &ast::Ident,
    arguments: &[GenericArg],
    names: Names,
) -> ElabResult<Option<Comptime>> {
    let Some(function) = names.functions.get(key) else {
        return Ok(None);
    };
    let partial = Partial::explicit(&name.value, key, &function.generics, arguments, names)?;
    let function = Function {
        key: key.clone(),
        arguments: partial.slots(),
    };
    Ok(Some(Comptime::Function(Box::new(function))))
}

fn binary<'e>(
    expr: &'e ast::Expr,
    left: &'e ast::Expr,
    operator: BinaryOperator,
    right: &'e ast::Expr,
    names: Names,
    mode: Mode,
) -> ElabResult<Eval<'e>> {
    use BinaryOperator as Op;

    let left_value = operand!(left, names, mode);
    let right_value = operand!(right, names, mode);

    // Integers and `bool`s compare below.
    let scalar = |value: &Comptime| matches!(value, Comptime::Int(_) | Comptime::Bool(_));
    let value = match (operator, left_value) {
        (Op::Concat, left_value) => {
            match value::concat(&left_value, &right_value, right.span)? {
                Some(value) => {
                    names
                        .budget
                        .spend(value::size(&value), expr.span, names.owner)?;
                    value
                }
                // Integers keep their written widths in hardware.
                None => return Ok(Eval::Runtime { at: expr }),
            }
        }
        (Op::Equal | Op::NotEqual, left_value) if !scalar(&left_value) || !scalar(&right_value) => {
            let equal = value::equal(&left_value, &right_value, right.span)?;
            Comptime::Bool(equal == (operator == Op::Equal))
        }
        (Op::And | Op::Or, left_value) => {
            let a = boolean(left_value, left)?;
            let b = boolean(right_value, right)?;
            Comptime::Bool(if operator == Op::And { a && b } else { a || b })
        }
        (Op::Equal | Op::NotEqual | Op::BitAnd | Op::BitOr | Op::BitXor, Comptime::Bool(a)) => {
            let b = boolean(right_value, right)?;
            Comptime::Bool(match operator {
                Op::Equal => a == b,
                Op::NotEqual => a != b,
                Op::BitAnd => a & b,
                Op::BitOr => a | b,
                _ => a ^ b,
            })
        }
        (_, left_value) => {
            let a = integer(left_value, left)?;
            let b = integer(right_value, right)?;
            arithmetic(operator, a, b, expr, right)?
        }
    };
    Ok(Eval::Value(value))
}

fn arithmetic(
    operator: BinaryOperator,
    a: BigInt,
    b: BigInt,
    expr: &ast::Expr,
    right: &ast::Expr,
) -> ElabResult<Comptime> {
    use BinaryOperator as Op;
    use Comptime::{Bool, Int};

    Ok(match operator {
        Op::Equal => Bool(a == b),
        Op::NotEqual => Bool(a != b),
        Op::Less => Bool(a < b),
        Op::LessEqual => Bool(a <= b),
        Op::Greater => Bool(a > b),
        Op::GreaterEqual => Bool(a >= b),

        Op::BitAnd => Int(a & b),
        Op::BitOr => Int(a | b),
        Op::BitXor => Int(a ^ b),

        Op::Add => Int(a + b),
        Op::Subtract => Int(a - b),
        Op::Multiply => Int(a * b),

        Op::Divide | Op::Remainder if b.sign() == Sign::NoSign => {
            return Err(error(ElabErrorKind::DivisionByZero, right.span));
        }
        Op::Divide => Int(a / b),
        Op::Remainder => Int(a % b),

        Op::ShiftLeft | Op::ShiftRight if b.sign() == Sign::Minus => {
            let kind = ElabErrorKind::ShiftOutOfRange {
                amount: b,
                ty: None,
            };
            return Err(error(kind, right.span));
        }
        Op::ShiftLeft => match u32::try_from(&b) {
            Ok(amount) if amount <= MAX_WIDTH => Int(a << amount),
            _ => return Err(unsupported("shift amounts above 65536", right.span)),
        },
        Op::ShiftRight => Int(shift_right(a, &b)),

        Op::WrappingAdd | Op::WrappingSubtract | Op::WrappingMultiply => {
            return Err(error(ElabErrorKind::UnsizedValue, expr.span));
        }

        Op::And | Op::Or | Op::Concat => unreachable!("handled before the operands are integers"),
    })
}

/// `value >> amount`, rounding toward negative infinity.
fn shift_right(value: BigInt, amount: &BigInt) -> BigInt {
    match u64::try_from(amount) {
        Ok(amount) if amount < value.bits() => value >> amount,
        _ if value.sign() == Sign::Minus => BigInt::from(-1),
        _ => BigInt::ZERO,
    }
}

pub(super) fn integer(value: Comptime, operand: &ast::Expr) -> ElabResult<BigInt> {
    match value {
        Comptime::Int(value) => Ok(value),
        Comptime::Bool(_) => Err(error(ElabErrorKind::NotInteger(Ty::Bool), operand.span)),
        Comptime::Constant { ty, .. } => Err(error(ElabErrorKind::NotInteger(ty), operand.span)),
        value => Err(mismatch(
            None,
            Symbol::from("an integer"),
            describe(&value),
            operand.span,
        )),
    }
}

pub(super) fn boolean(value: Comptime, operand: &ast::Expr) -> ElabResult<bool> {
    match value {
        Comptime::Bool(value) => Ok(value),
        Comptime::Int(_) => Err(error(ElabErrorKind::IntegerAsBool, operand.span)),
        Comptime::Constant { ty, .. } => Err(error(
            ElabErrorKind::TypeMismatch {
                expected: Ty::Bool,
                actual: ty,
            },
            operand.span,
        )),
        value => Err(mismatch(
            None,
            Symbol::from("a `bool`"),
            describe(&value),
            operand.span,
        )),
    }
}

/// The name of the function a call's callee names, without its generic
/// arguments, and the value it is if it is a function value. `None` if it
/// names no function.
pub(super) fn callee(
    target: &ast::Expr,
    names: Names,
) -> ElabResult<Option<(Symbol, Option<Function>)>> {
    let ExprKind::Path(path) = &target.kind else {
        return Ok(None);
    };
    let Some(name) = path.as_single() else {
        return Ok(names
            .path_item(path)?
            .filter(|item| item.rest.is_empty() && names.functions.get(&item.key).is_some())
            .map(|item| (item.key, None)));
    };
    match names.constant(name)? {
        Some(Constant {
            value: Comptime::Function(function),
            ..
        }) => Ok(Some((function.key.clone(), Some(*function)))),
        Some(_) => Ok(None),
        None if names.is_signal(&name.value) => Ok(None),
        None => Ok(names
            .item(name)?
            .filter(|key| names.functions.get(key).is_some())
            .map(|key| (key, None))),
    }
}

/// A call: `x.len()`, a built-in method or a struct-like enum value in
/// compile-time code, or a call to a compile-time function, which has a
/// value. A call to any other function is `Runtime`.
fn call<'e>(
    expr: &'e ast::Expr,
    callee_expr: &'e ast::Expr,
    arguments: &'e [ast::Argument],
    names: Names,
    mode: Mode,
) -> ElabResult<Eval<'e>> {
    let runtime = Eval::Runtime { at: expr };
    let (target, generic_arguments) = split_callee(callee_expr);

    if let ExprKind::Field { value, field } = &target.kind
        && field.value == ast::FieldName::Named(Symbol::from("len"))
        && arguments.is_empty()
        && generic_arguments.is_empty()
    {
        let receiver = operand!(value, names, mode);
        return match value::length(&receiver) {
            Some(length) => Ok(Eval::Value(Comptime::Int(length))),
            None if mode == Mode::Hardware => Ok(runtime),
            None => Err(mismatch(
                None,
                Symbol::from("a comptime array, string or array constant"),
                describe(&receiver),
                value.span,
            )),
        };
    }
    if mode == Mode::CompileTime
        && let Some((ty, bits)) = super::method::evaluate(expr, names, None)?
    {
        return Ok(Eval::Value(value::from_bits(ty, bits)));
    }
    let callee = callee(target, names)?;
    if let ExprKind::Path(path) = &target.kind
        && path.as_single().is_none()
        && callee.is_none()
    {
        return literal(expr, names, mode);
    }

    let Some((key, bound)) = callee else {
        return Ok(runtime);
    };
    let function = names
        .functions
        .get(&key)
        .expect("a callee names a function");
    if !is_compile_time(function) {
        return Ok(runtime);
    }
    let value = call_function(
        &key,
        function,
        bound.as_ref(),
        generic_arguments,
        arguments,
        expr.span,
        names,
    )?;
    Ok(Eval::Value(value))
}

/// The value of the call at `span` to `function`, a compile-time function,
/// or to `bound`, a value of it, with `arguments` evaluated with the
/// caller's `names`. Its body runs at elaboration time, where everything
/// must be compile-time.
pub(super) fn call_function(
    key: &Symbol,
    function: &ast::FunctionItem,
    bound: Option<&Function>,
    generic_arguments: &[GenericArg],
    arguments: &[ast::Argument],
    span: Span,
    names: Names,
) -> ElabResult<Comptime> {
    let ordered = order_arguments(&function.name.value, &function.parameters, arguments, span)?;
    let name = &function.name.value;
    let label = |failure| call_label(failure, name, span);
    let mut partial = match bound {
        Some(bound) => Partial::bound(name, key, &function.generics, bound, generic_arguments)?,
        None => Partial::explicit(name, key, &function.generics, generic_arguments, names)?,
    };

    // Each argument binds what its parameter's type leaves unbound.
    let mut values = Vec::new();
    for (param, argument) in function.parameters.iter().zip(&ordered) {
        let (value, ty) = typed_argument(&argument.value, names)?;
        partial.infer_comptime(&param.ty, &value, ty, argument.value.span, names.resolver)?;
        values.push(value);
    }

    let file = Names {
        params: &NO_PARAMS,
        module: None,
        comb: None,
        scope: BODY,
        locals: &[],
        block: None,
        ..names.in_file_of(key)
    };
    let params = partial.finish(Some(span), Unbound::Call, false, file, &label)?;
    let written = params.written(name, names.domains);
    let trace = |failure| call_label(failure, &written, span);
    let signature = Names {
        params: &params,
        ..file
    };

    let mut locals = Vec::new();
    for ((param, argument), value) in function.parameters.iter().zip(&ordered).zip(values) {
        let declared = declared_type(&param.ty, signature).map_err(trace)?;
        let span = argument.value.span;
        let value = convert(value, &declared, Some(&param.name.value), span, names)?;
        locals.push((param.name.value.clone(), Local::Variable(value)));
    }
    run_compile_time(key, function, locals, span, signature, &trace)
}

/// The value of `function`, the compile-time function `key`, called at
/// `span` with its parameters in `locals`. `names` are its file's, with its
/// generic arguments. `trace` labels its errors.
pub(super) fn run_compile_time(
    key: &Symbol,
    function: &ast::FunctionItem,
    locals: Vec<(Symbol, Local)>,
    span: Span,
    names: Names,
    trace: &dyn Fn(ElabError) -> ElabError,
) -> ElabResult<Comptime> {
    let name = &function.name.value;
    let written = names.params.written(name, names.domains);
    let returns = function
        .return_type
        .as_ref()
        .expect("a compile-time function returns a value");
    let returns = declared_type(returns, names).map_err(trace)?;

    // The body sees its parameters, its locals and the file's items.
    names.budget.enter(span)?;
    names.functions.record_call(key);
    let mut runner = Runner {
        names,
        mode: Mode::CompileTime,
        in_function: true,
        may_return: true,
        locals,
    };
    let ran = runner.block_in_scope(&function.body);
    names.budget.leave();

    let mismatch = |at| {
        let returns = ElabErrorKind::ReturnMismatch {
            function: written.clone(),
            returns: true,
        };
        trace(error(returns, at))
    };
    let (value, at) = match ran.map_err(trace)? {
        Ran::End(Some(result)) => result,
        Ran::Return(Some(value), at) => (value, at),
        Ran::End(None) | Ran::Empty(_) => return Err(mismatch(body_end(&function.body))),
        Ran::Return(None, at) => return Err(mismatch(at)),
        Ran::Runtime(_) => unreachable!("a function body reports what isn't compile-time"),
    };
    convert(value, &returns, Some(name), at, names).map_err(trace)
}

/// A compile-time argument's value, and its type if it names a constant with one.
pub(super) fn typed_argument(expr: &ast::Expr, names: Names) -> ElabResult<(Comptime, Option<Ty>)> {
    match &expr.kind {
        ExprKind::Parenthesized(inner) => return typed_argument(inner, names),
        ExprKind::Path(path) => {
            let constant = match path.as_single() {
                Some(name) => names.constant(name)?,
                None => names.path_constant(path)?,
            };
            if let Some(constant) = constant {
                return Ok((constant.value, constant.ty));
            }
        }
        // A part of a tuple, struct or array constant has the part's type.
        ExprKind::Field { value, field } => {
            let (base, _) = typed_argument(value, names)?;
            let part = value::field(&base, field)?;
            let ty = match (&base, &field.value) {
                (Comptime::Constant { ty, .. }, ast::FieldName::Index(index)) => ty
                    .parts()
                    .and_then(|parts| parts.into_iter().nth(*index as usize))
                    .map(|part| part.ty),
                (Comptime::Constant { ty, .. }, ast::FieldName::Named(name)) => ty
                    .parts()
                    .and_then(|parts| {
                        parts
                            .into_iter()
                            .find(|part| part.name.as_ref() == Some(name))
                    })
                    .map(|part| part.ty),
                _ => None,
            };
            return Ok((part, ty));
        }
        ExprKind::Index { value, index } => {
            let (base, _) = typed_argument(value, names)?;
            if value::elements(&base).is_some() {
                let position = integer(require(index, names)?, index)?;
                let element = value::element(&base, &position, index.span)?;
                let ty = match &base {
                    Comptime::Constant { ty, .. } => ty.as_array().map(|array| array.element),
                    _ => None,
                };
                return Ok((element.expect("an array"), ty));
            }
        }
        _ => {}
    }
    Ok((require(expr, names)?, None))
}

/// Whether `function` is compile-time: every parameter is `const` with a
/// comptime type, and it returns a comptime type.
pub(super) fn is_compile_time(function: &ast::FunctionItem) -> bool {
    function.return_type.as_ref().is_some_and(is_comptime_type)
        && function
            .parameters
            .iter()
            .all(|param| param.is_const && is_comptime_type(&param.ty))
}

/// The value of a block, `if` or `match` expression outside any function body.
fn value_of<'e>(expr: &'e ast::Expr, names: Names, mode: Mode) -> ElabResult<Eval<'e>> {
    let mut runner = Runner {
        names,
        mode,
        in_function: false,
        may_return: false,
        locals: names.locals.to_vec(),
    };
    Ok(match runner.tail(expr)? {
        Ran::End(Some((value, _))) => Eval::Value(value),
        // The hardware path reports a block without a tail.
        Ran::End(None) if matches!(expr.kind, ExprKind::Block(_)) => Eval::Runtime { at: expr },
        // A branch that ends without a value leaves the `if` or `match` without one.
        Ran::End(None) => return Err(no_value(expr.span)),
        Ran::Empty(at) => return Err(no_value(at)),
        Ran::Runtime(at) => Eval::Runtime {
            at: at.unwrap_or(expr),
        },
        Ran::Return(..) => unreachable!("`return` outside a function body is an error"),
    })
}

/// The value of `block` if it is a comptime value, its statements run in `mode`.
/// `None` if it reads hardware or has no value.
pub(super) fn block_value(
    block: &ast::Block,
    names: Names,
    mode: Mode,
) -> ElabResult<Option<Comptime>> {
    let mut runner = Runner {
        names,
        mode,
        in_function: false,
        may_return: false,
        locals: names.locals.to_vec(),
    };
    Ok(match runner.nested(block)? {
        Ran::End(Some((value, _))) => Some(value),
        _ => None,
    })
}

/// `NotPackable` for the value of the expression at `span`, which has none.
pub(super) fn no_value(span: Span) -> ElabError {
    error(ElabErrorKind::NotPackable(Symbol::from("()")), span)
}

/// How running a block at compile time ends.
enum Ran<'b> {
    /// It ran to its end, with its tail's value and span if it has a tail with a value.
    End(Option<(Comptime, Span)>),
    /// It ended in an `if` without `else` whose condition is false, at this
    /// span, so it has no value.
    Empty(Span),
    /// A `return` left the function, with its value and where that is.
    Return(Option<Comptime>, Span),
    /// It needs hardware, at the expression that does if a single one does.
    Runtime(Option<&'b ast::Expr>),
}

/// Runs statements at compile time, for a function body or a value block.
struct Runner<'n> {
    /// The names the statements see, apart from `locals`.
    names: Names<'n>,
    mode: Mode,
    /// Whether this is a compile-time function's body, where everything must
    /// be compile-time.
    in_function: bool,
    /// Whether `return` leaves the function here: in its body and its
    /// generate constructs, but not in a block nested in them.
    may_return: bool,
    /// Every local in scope, innermost last.
    locals: Vec<(Symbol, Local)>,
}

impl Runner<'_> {
    fn names(&self) -> Names<'_> {
        Names {
            locals: &self.locals,
            ..self.names
        }
    }

    fn step(&self, span: Span) -> ElabResult<()> {
        self.names.budget.step(span, self.names.owner)
    }

    /// `Runtime` at `at`. In a compile-time function's body, it is the error
    /// that `at` isn't compile-time.
    fn runtime<'b>(&self, at: &'b ast::Expr) -> ElabResult<Ran<'b>> {
        match self.in_function {
            true => Err(not_comptime(at, self.names())),
            false => Ok(Ran::Runtime(Some(at))),
        }
    }

    /// Runs `block` in a scope of its own.
    fn block<'b>(&mut self, block: &'b ast::Block) -> ElabResult<Ran<'b>> {
        let depth = self.locals.len();
        let ran = self.block_in_scope(block);
        self.locals.truncate(depth);
        ran
    }

    /// Runs `block`, nested in another block: not a generate construct, so
    /// `return` doesn't leave the function from it.
    fn nested<'b>(&mut self, block: &'b ast::Block) -> ElabResult<Ran<'b>> {
        let may_return = std::mem::replace(&mut self.may_return, false);
        let ran = self.block(block);
        self.may_return = may_return;
        ran
    }

    /// Runs `block`'s statements, then its tail.
    fn block_in_scope<'b>(&mut self, block: &'b ast::Block) -> ElabResult<Ran<'b>> {
        if let Some(ran) = self.constants(block)? {
            return Ok(ran);
        }
        for statement in &block.statements {
            match self.statement(statement)? {
                Ran::End(_) => {}
                ran => return Ok(ran),
            }
        }
        let Some(tail) = &block.tail else {
            return Ok(Ran::End(None));
        };
        self.step(tail.span)?;
        self.tail(tail)
    }

    /// Binds `block`'s constants on entering it. In a hardware expression,
    /// one with a hardware type is hardware, which makes the block `Runtime`.
    fn constants<'b>(&mut self, block: &'b ast::Block) -> ElabResult<Option<Ran<'b>>> {
        let mut bound = Vec::new();
        {
            let Some(constants) = BlockConstants::new(block, self.names())? else {
                return Ok(None);
            };
            check_static_assertions(&block.statements, constants.names(), self.mode, true)?;
            for item in constants.items() {
                self.check_name(&item.name)?;
                let constant = constants.value(&item.name)?;
                if constant.ty.is_some() && self.mode == Mode::Hardware {
                    return Ok(Some(Ran::Runtime(None)));
                }
                let value = value::held(constant.value, constant.ty);
                bound.push((item.name.value.clone(), Local::Variable(value)));
            }
        }
        self.locals.extend(bound);
        Ok(None)
    }

    /// `expr` at the end of a block: a nested block runs, a generate `if` or
    /// `match` runs the branch it takes, and anything else is the block's value.
    fn tail<'b>(&mut self, expr: &'b ast::Expr) -> ElabResult<Ran<'b>> {
        match &expr.kind {
            ExprKind::Block(block) => self.nested(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let taken = match eval(condition, self.names(), self.mode)? {
                    Eval::Value(value) => boolean(value, condition)?,
                    Eval::Runtime { at } => return self.runtime(at),
                };
                match (taken, else_branch.as_deref()) {
                    (true, _) => self.block(then_branch),
                    (false, None) => Ok(Ran::Empty(expr.span)),
                    (false, Some(otherwise)) => match &otherwise.kind {
                        ExprKind::Block(block) => self.block(block),
                        _ => self.tail(otherwise),
                    },
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let value = match eval(scrutinee, self.names(), self.mode)? {
                    Eval::Value(value) => value,
                    Eval::Runtime { at } => return self.runtime(at),
                };
                let (alternatives, last) =
                    generate_chain(value, arms, expr.span, self.names(), self.mode)?;
                if let Some(alternative) = alternatives.first() {
                    let guard = alternative.arm.guard.as_ref();
                    return self.runtime(guard.expect("an alternative's guard reads hardware"));
                }

                let depth = self.locals.len();
                for (name, value) in last.bindings {
                    self.check_name(name)?;
                    self.locals
                        .push((name.value.clone(), Local::Variable(value)));
                }
                let ran = match &last.arm.body.kind {
                    ExprKind::Block(block) => self.block(block),
                    _ => self.tail(&last.arm.body),
                };
                self.locals.truncate(depth);
                ran
            }
            _ => match eval(expr, self.names(), self.mode)? {
                Eval::Value(value) => Ok(Ran::End(Some((value, expr.span)))),
                Eval::Runtime { at } => self.runtime(at),
            },
        }
    }

    fn statement<'b>(&mut self, statement: &'b ast::Stmt) -> ElabResult<Ran<'b>> {
        self.step(statement.span)?;
        check_attributes(&statement.attributes, &[], &[])?;

        // A hardware statement is an error in a function, and left to the hardware path elsewhere.
        let in_function = self.in_function;
        let hardware = |failure| match in_function {
            true => Err(failure),
            false => Ok(Ran::Runtime(None)),
        };
        match &statement.kind {
            // A block's constants are bound on entering it.
            StmtKind::Empty | StmtKind::Const(_) => Ok(Ran::End(None)),
            StmtKind::Let {
                pattern,
                ty,
                value: Some(value),
            } => self.bind(pattern, ty.as_ref(), value),
            StmtKind::Let { value: None, .. } => hardware(error(
                ElabErrorKind::NotInFunction("declare a `let` without a value"),
                statement.span,
            )),
            StmtKind::For {
                variable,
                range,
                body,
            } => self.repeat(statement.span, variable, range, body),
            StmtKind::Return(value) => {
                if !self.may_return {
                    return Err(error(ElabErrorKind::ReturnOutsideFunction, statement.span));
                }
                let Some(value) = value else {
                    return Ok(Ran::Return(None, statement.span));
                };
                match eval(value, self.names(), self.mode)? {
                    Eval::Value(result) => Ok(Ran::Return(Some(result), value.span)),
                    Eval::Runtime { at } => self.runtime(at),
                }
            }
            StmtKind::Expr(expr) => {
                // A nested block's or generate construct's value, if it has one, is dropped.
                let ran = match &expr.kind {
                    ExprKind::Block(block) => self.nested(block)?,
                    ExprKind::If { .. } | ExprKind::Match { .. } => self.tail(expr)?,
                    ExprKind::Comb(_) => {
                        let what = ElabErrorKind::NotInFunction("contain a `comb` block");
                        return hardware(error(what, expr.span));
                    }
                    _ => {
                        check_expression_statement(expr)?;
                        match eval(expr, self.names(), self.mode)? {
                            Eval::Value(_) => Ran::End(None),
                            Eval::Runtime { at } => return self.runtime(at),
                        }
                    }
                };
                Ok(match ran {
                    Ran::End(_) | Ran::Empty(_) => Ran::End(None),
                    ran => ran,
                })
            }
            StmtKind::Reg { .. } => hardware(error(
                ElabErrorKind::NotInFunction("declare a register"),
                statement.span,
            )),
            StmtKind::Mem { .. } => hardware(error(
                ElabErrorKind::NotInFunction("declare a memory"),
                statement.span,
            )),
            StmtKind::Assign { target, .. } => hardware(not_assignable(target)),
            // A `cover` is hardware even with a compile-time condition.
            StmtKind::Assertion {
                kind: ast::AssertionKind::Cover,
                ..
            } => hardware(error(
                ElabErrorKind::NotInFunction("contain a `cover` when it runs at compile time"),
                statement.span,
            )),
            StmtKind::Assertion {
                kind,
                condition,
                message,
            } => match eval(condition, self.names(), self.mode)? {
                Eval::Value(value) => match boolean(value, condition)? {
                    true => Ok(Ran::End(None)),
                    false => Err(static_failure(*kind, message.as_ref(), condition.span)),
                },
                Eval::Runtime { at } => self.runtime(at),
            },
            StmtKind::Connect { .. } => hardware(error(
                ElabErrorKind::NotInFunction("connect with `<>`"),
                statement.span,
            )),
            StmtKind::Stage => hardware(error(ElabErrorKind::StageOutsidePipeline, statement.span)),
        }
    }

    /// `let pattern: ty = value;`. Each name of the pattern binds its part
    /// of the value, `_` drops it.
    fn bind<'b>(
        &mut self,
        pattern: &'b ast::Pattern,
        ty: Option<&'b ast::Type>,
        value: &'b ast::Expr,
    ) -> ElabResult<Ran<'b>> {
        let value = match ty {
            None => match eval(value, self.names(), self.mode)? {
                Eval::Value(value) => value,
                Eval::Runtime { at } => return self.runtime(at),
            },
            // In a hardware expression, a typed `let` binds a hardware value.
            Some(_) if self.mode == Mode::Hardware => return Ok(Ran::Runtime(None)),
            Some(ty) => {
                let held = match &pattern.kind {
                    PatternKind::Path(path) => path.as_single().map(|name| name.value.clone()),
                    _ => None,
                };
                let held = held.unwrap_or_else(|| Symbol::from("_"));
                let constant = typed_value(&held, ty, value, self.names())?;
                value::held(constant.value, constant.ty)
            }
        };

        let Some(bindings) = bind_comptime(pattern, &value, self.names())? else {
            let ty = super::matching::type_name(&value);
            let kind = ElabErrorKind::NonExhaustiveMatch { ty };
            return Err(error(kind, pattern.span));
        };
        let mut bound: Vec<(Symbol, Local)> = Vec::new();
        for (name, value) in bindings {
            self.check_name(name)?;
            if bound.iter().any(|(other, _)| *other == name.value) {
                return Err(error(
                    ElabErrorKind::DuplicateName(name.value.clone()),
                    name.span,
                ));
            }
            bound.push((name.value.clone(), Local::Variable(value)));
        }
        self.locals.extend(bound);
        Ok(Ran::End(None))
    }

    /// A `for` loop: its body once per value of the range, each with the loop variable in scope.
    fn repeat<'b>(
        &mut self,
        span: Span,
        variable: &'b Option<ast::Ident>,
        range: &'b ast::LoopRange,
        body: &'b ast::Block,
    ) -> ElabResult<Ran<'b>> {
        let (variable, mut value, end) = loop_range(variable, range, self.names())?;
        if let Some(variable) = variable {
            self.check_name(variable)?;
        }

        // Every iteration takes a step, so a range longer than the steps left fails before running.
        if &end - &value > BigInt::from(self.names.budget.remaining()) {
            let limit = Limit::Steps(self.names.owner.clone());
            return Err(error(ElabErrorKind::ElaborationLimit(limit), span));
        }

        while value < end {
            self.step(span)?;
            let depth = self.locals.len();
            if let Some(variable) = variable {
                let local = Local::Variable(Comptime::Int(value.clone()));
                self.locals.push((variable.value.clone(), local));
            }
            let ran = self.block(body);
            self.locals.truncate(depth);
            match ran? {
                Ran::End(_) | Ran::Empty(_) => {}
                ran => return Ok(ran),
            }
            value += 1;
        }
        Ok(Ran::End(None))
    }

    /// `ReservedName` if local `name` is a reserved word, and `DuplicateName`
    /// if it repeats a name of the module body. It may shadow other locals.
    fn check_name(&self, name: &ast::Ident) -> ElabResult<()> {
        check_reserved_word(name)?;
        let names = self.names;
        let Some(module) = names.module else {
            return Ok(());
        };
        if module.is_signal(names.scope, &name.value)
            || module.is_comptime(names.scope, &name.value)
            || names.params.contains(&name.value)
        {
            return Err(error(
                ElabErrorKind::DuplicateName(name.value.clone()),
                name.span,
            ));
        }
        Ok(())
    }
}

/// A condition's value in `mode`, `None` if it reads a hardware value.
pub(super) fn condition(expr: &ast::Expr, names: Names, mode: Mode) -> ElabResult<Option<bool>> {
    match eval(expr, names, mode)? {
        Eval::Value(value) => boolean(value, expr).map(Some),
        Eval::Runtime { .. } => Ok(None),
    }
}

/// An `if` condition's value, or `None` if it reads a hardware value, such as a typed constant.
pub(super) fn comptime_condition(expr: &ast::Expr, names: Names) -> ElabResult<Option<bool>> {
    condition(expr, names, Mode::Hardware)
}

/// A label for the typed constant that makes `expr` a hardware value, if one does.
pub(super) fn typed_constant_label(expr: &ast::Expr, names: Names) -> Option<(Span, String)> {
    let Ok(Eval::Runtime { at }) = eval(expr, names, Mode::Hardware) else {
        return None;
    };
    let ExprKind::Path(path) = &at.kind else {
        return None;
    };
    let name = path.as_single()?;
    let ty = names.constant(name).ok()??.ty?;
    Some((
        at.span,
        format!(
            "`{}` has type `{ty}`, so it is a hardware value",
            name.value
        ),
    ))
}

/// The value of `expr`, which must be compile-time.
pub(super) fn require(expr: &ast::Expr, names: Names) -> ElabResult<Comptime> {
    match eval(expr, names, Mode::CompileTime)? {
        Eval::Value(value) => Ok(value),
        Eval::Runtime { at } => Err(not_comptime(at, names)),
    }
}

/// `require`, except that a bare domain name is `None`.
pub(super) fn require_value(expr: &ast::Expr, names: Names) -> ElabResult<Option<Comptime>> {
    if let ExprKind::Path(path) = &expr.kind
        && let Some(name) = path.as_single()
        && names.is_domain(&name.value)
    {
        return Ok(None);
    }
    require(expr, names).map(Some)
}

/// A generic argument's value, or `None` if it is a domain, a type or `_`.
pub(super) fn require_argument(
    argument: &GenericArg,
    names: Names,
) -> ElabResult<Option<Comptime>> {
    match argument {
        GenericArg::Const(expr) => require_value(expr, names),
        GenericArg::Infer(_) => Ok(None),
        GenericArg::Type(ty) => {
            let Some(name) = argument_name(argument) else {
                if let ast::TypeKind::Path { path, arguments } = &ty.kind
                    && arguments.is_empty()
                    && path.segments.len() > 1
                {
                    if let Some(constant) = names.path_constant(path)? {
                        return Ok(Some(constant.value));
                    }
                    if let Some((named, variant)) = enum_path(path, names.types, names)?
                        && named.has_unit_variant(&variant.value)
                    {
                        let expr = ast::Expr::new(ExprKind::Path(path.clone()), ty.span);
                        return require(&expr, names).map(Some);
                    }
                    return path_function_value(path, &[], names);
                }
                return Ok(None);
            };
            if let Some(constant) = names.constant(name)? {
                return Ok(Some(constant.value));
            }
            if let Some(function) = function_value(name, &[], names)? {
                return Ok(Some(function));
            }
            match names.is_domain(&name.value) {
                true => Ok(None),
                false => Err(name_error(name, names)),
            }
        }
    }
}

/// The error for `expr`, which needs hardware, in a compile-time position.
fn not_comptime(expr: &ast::Expr, names: Names) -> ElabError {
    let what = match &expr.kind {
        ExprKind::Path(path) => {
            return match path.as_single() {
                Some(name) => name_error(name, names),
                None => super::aggregate::not_a_value_path(path, names),
            };
        }
        // An operator that takes only hardware values, with compile-time operands.
        ExprKind::Cast { value, .. } | ExprKind::Slice { value, .. } => {
            return operand_mismatch(value, "a hardware value", names);
        }
        ExprKind::Index { value, .. } => return operand_mismatch(value, "an array", names),
        ExprKind::Binary { left, .. } => {
            return operand_mismatch(left, "an array or a string", names);
        }
        ExprKind::Tuple(_) => return no_value(expr.span),
        ExprKind::Block(block) if block.tail.is_none() => {
            return no_value(expr.span)
                .with_label(expr.span, "a block without a tail has no value");
        }
        ExprKind::Dontcare => "`dontcare`",
        ExprKind::Comb(_) => "a `comb` block",
        ExprKind::Call { .. } => "this call",
        ExprKind::Block(_) => "this block",
        ExprKind::If { .. } => "this `if`",
        ExprKind::Match { .. } => "this `match`",
        ExprKind::Struct { .. } => "this struct literal",
        _ => "this expression",
    };
    error(ElabErrorKind::NotComptime(Symbol::from(what)), expr.span)
}

/// `ComptimeTypeMismatch` for `operand` of an operator that takes
/// `expected`, or the error that `operand` needs hardware.
fn operand_mismatch(operand: &ast::Expr, expected: &str, names: Names) -> ElabError {
    match eval(operand, names, Mode::CompileTime) {
        Ok(Eval::Value(value)) => {
            mismatch(None, Symbol::from(expected), describe(&value), operand.span)
        }
        Ok(Eval::Runtime { at }) => not_comptime(at, names),
        Err(failure) => failure,
    }
}

/// `NotComptime` for a signal, else `UnknownName`, labelled if `name` is a domain.
fn name_error(name: &ast::Ident, names: Names) -> ElabError {
    if names.is_signal(&name.value) {
        let what = Symbol::from(format!("`{}`", name.value).as_str());
        return error(ElabErrorKind::NotComptime(what), name.span)
            .with_label(name.span, format!("`{}` is a signal", name.value));
    }
    let unknown = error(ElabErrorKind::UnknownName(name.value.clone()), name.span);
    if names.is_domain(&name.value) {
        return unknown.with_label(
            name.span,
            format!("`{}` is a domain, not a value", name.value),
        );
    }
    unknown
}
