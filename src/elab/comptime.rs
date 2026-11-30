//! Compile-time evaluation, and the `const` items it reads.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use num_bigint::{BigInt, Sign};

use crate::ast::{self, BinaryOperator, ExprKind, GenericArg, StmtKind, UnaryOperator};
use crate::lexer::Symbol;
use crate::source::Span;

use super::aggregate::{TypeItems, pattern_names};
use super::comb::{Comb, Local};
use super::domain::Domains;
use super::error::{ElabError, ElabErrorKind, ElabResult, Limit, error, unsupported};
use super::generics::{ConstType, NO_PARAMS, Params, argument_name};
use super::literal::comptime_bits;
use super::types::{MAX_WIDTH, Ty, lower_type};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Comptime {
    Int(BigInt),
    Bool(bool),
}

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
enum Mode {
    Hardware,
    CompileTime,
}

/// How deep constants may nest.
pub(super) const MAX_DEPTH: usize = 256;

/// A `const` item's value. `ty` is its hardware type, if it has one.
#[derive(Debug, Clone)]
pub(super) struct Constant {
    pub(super) value: Comptime,
    pub(super) ty: Option<Ty>,
}

enum State {
    Evaluating,
    Done(Constant),
}

/// The `const` items of one scope, each evaluated on first use.
#[derive(Default)]
pub(super) struct Constants<'a> {
    items: Vec<&'a ast::ConstItem>,
    indices: HashMap<Symbol, usize>,
    states: RefCell<HashMap<Symbol, State>>,
    /// How many evaluations of these items are nested right now.
    depth: Cell<usize>,
}

impl<'a> Constants<'a> {
    /// Adds `item`, unless the scope has an item of that name. The caller reports the duplicate.
    pub(super) fn insert(&mut self, item: &'a ast::ConstItem) {
        if self.contains(&item.name.value) {
            return;
        }
        self.indices
            .insert(item.name.value.clone(), self.items.len());
        self.items.push(item);
    }

    pub(super) fn get(&self, name: &Symbol) -> Option<&'a ast::ConstItem> {
        self.indices.get(name).map(|&index| self.items[index])
    }

    pub(super) fn contains(&self, name: &Symbol) -> bool {
        self.indices.contains_key(name)
    }

    /// Evaluates every item, so an unused one is still checked.
    pub(super) fn evaluate_all(&self, names: Names) -> ElabResult<()> {
        for item in &self.items {
            self.force(&item.name, names)?;
        }
        Ok(())
    }

    /// The item `name` refers to, evaluated with this scope's `names`.
    fn force(&self, name: &ast::Ident, names: Names) -> ElabResult<Option<Constant>> {
        let Some(item) = self.get(&name.value) else {
            return Ok(None);
        };

        match self.states.borrow().get(&name.value) {
            Some(State::Done(constant)) => return Ok(Some(constant.clone())),
            Some(State::Evaluating) => {
                let limit = Limit::Constant(name.value.clone());
                return Err(error(ElabErrorKind::ElaborationLimit(limit), name.span));
            }
            None => {}
        }

        let depth = self.depth.get();
        if depth == MAX_DEPTH {
            return Err(error(
                ElabErrorKind::ElaborationLimit(Limit::Depth),
                name.span,
            ));
        }

        self.states
            .borrow_mut()
            .insert(name.value.clone(), State::Evaluating);
        self.depth.set(depth + 1);
        let constant = evaluate_constant(item, names);
        self.depth.set(depth);

        let constant = constant?;
        self.states
            .borrow_mut()
            .insert(name.value.clone(), State::Done(constant.clone()));
        Ok(Some(constant))
    }
}

/// A `const` item's value, checked against its type.
fn evaluate_constant(item: &ast::ConstItem, names: Names) -> ElabResult<Constant> {
    let Some(ty) = &item.ty else {
        let value = require(&item.value, names)?;
        return Ok(Constant { value, ty: None });
    };

    if let Some(kind) = ConstType::of(ty) {
        let value = require(&item.value, names)?;
        if !kind.admits(&value) {
            let mismatch = ElabErrorKind::ComptimeTypeMismatch {
                name: item.name.value.clone(),
                expected: kind.expected(),
            };
            return Err(error(mismatch, item.value.span));
        }
        return Ok(Constant { value, ty: None });
    }

    let lowered = lower_type(ty, names)?;
    if matches!(
        lowered,
        Ty::Array { .. } | Ty::Tuple { .. } | Ty::Struct { .. } | Ty::Enum { .. }
    ) {
        return Err(unsupported(
            "`const` items of array, tuple, struct and enum type",
            ty.span,
        ));
    }

    let value = require(&item.value, names)?;
    comptime_bits(&value, lowered, item.value.span)?;
    Ok(Constant {
        value,
        ty: Some(lowered),
    })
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
    /// The name a generate `match` arm binds, and its value.
    binding: Option<(Symbol, Comptime)>,
    constants: Constants<'a>,
    signals: HashSet<Symbol>,
}

/// A module's `const` items, loop variables and signal names, per scope.
pub(super) struct ModuleNames<'a> {
    scopes: Vec<Scope<'a>>,
}

impl<'a> ModuleNames<'a> {
    pub(super) fn new(item: &'a ast::ModuleItem) -> Self {
        let mut names = Self { scopes: Vec::new() };
        names.open(None, None, &item.body);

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
        block: &'a ast::Block,
    ) -> ScopeId {
        let mut constants = Constants::default();
        let mut signals = HashSet::new();

        for statement in &block.statements {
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
            binding: None,
            constants,
            signals,
        });
        ScopeId(self.scopes.len() - 1)
    }

    /// Binds `name` to `value` in `scope`, the scope of a generate `match` arm.
    pub(super) fn bind(&mut self, scope: ScopeId, name: Symbol, value: Comptime) {
        self.scopes[scope.0].binding = Some((name, value));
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
            match (&scope.iteration, &scope.binding) {
                (Some((Some(variable), value)), _) if variable == name => {
                    Some(Comptime::Int(value.clone()))
                }
                (_, Some((binding, value))) if binding == name => Some(value.clone()),
                _ => None,
            }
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
    pub(super) file: &'n Constants<'n>,
    /// The file's structs and type aliases.
    pub(super) types: &'n TypeItems<'n>,
    /// `None` for file constants and generic parameter defaults.
    pub(super) module: Option<&'n ModuleNames<'n>>,
    /// The scope of `module` that names are looked up from.
    pub(super) scope: ScopeId,
    /// The `comb` block being lowered, whose locals hide file constants.
    pub(super) comb: Option<&'n Comb>,
    /// The names bound by the generate `match` arms being lowered, innermost last.
    pub(super) matched: &'n [(Symbol, Comptime)],
}

impl<'n> Names<'n> {
    /// The value a generate `match` arm being lowered binds to `name`.
    fn matched(&self, name: &Symbol) -> Option<&Comptime> {
        self.matched
            .iter()
            .rev()
            .find_map(|(bound, value)| (bound == name).then_some(value))
    }

    /// Whether `name` is a signal here, which hides file constants and domains.
    pub(super) fn is_signal(&self, name: &Symbol) -> bool {
        if self.matched(name).is_some() {
            return false;
        }
        if let Some(local) = self.comb.and_then(|comb| comb.local(name)) {
            return !matches!(local, Local::Variable(_));
        }
        self.module
            .is_some_and(|module| module.is_signal(self.scope, name))
    }

    /// Whether `name` is a generic parameter, a constant, a loop variable or a `match` binding here.
    pub(super) fn is_comptime(&self, name: &Symbol) -> bool {
        if self.matched(name).is_some() {
            return true;
        }
        if let Some(local) = self.comb.and_then(|comb| comb.local(name)) {
            return matches!(local, Local::Variable(_));
        }
        !self.is_signal(name)
            && (self.params.contains(name)
                || self
                    .module
                    .is_some_and(|module| module.is_comptime(self.scope, name))
                || self.file.contains(name))
    }

    pub(super) fn is_domain(&self, name: &Symbol) -> bool {
        !self.is_signal(name) && (self.params.is_domain(name) || self.domains.find(name).is_some())
    }

    /// The constant `name` stands for: a generic parameter's value, a `const`
    /// item, a loop variable or a generate `match` binding.
    pub(super) fn constant(self, name: &ast::Ident) -> ElabResult<Option<Constant>> {
        let variable = |value: Comptime| Constant { value, ty: None };
        if let Some(value) = self.matched(&name.value) {
            return Ok(Some(variable(value.clone())));
        }

        if self.is_signal(&name.value) {
            return Ok(None);
        }

        if let Some(Local::Variable(value)) = self.comb.and_then(|comb| comb.local(&name.value)) {
            return Ok(Some(variable(value)));
        }

        if let Some(value) = self.params.value(&name.value) {
            let value = value.clone();
            return Ok(Some(Constant { value, ty: None }));
        }

        if let Some(module) = self.module {
            if let Some(value) = module.variable(self.scope, &name.value) {
                return Ok(Some(variable(value)));
            }
            for scope in module.chain(self.scope) {
                let names = Names {
                    comb: None,
                    scope,
                    matched: &[],
                    ..self
                };
                if let Some(constant) = module.constants(scope).force(name, names)? {
                    return Ok(Some(constant));
                }
            }
        }

        let scope = Names {
            params: &NO_PARAMS,
            module: None,
            comb: None,
            matched: &[],
            ..self
        };
        self.file.force(name, scope)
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

fn eval<'e>(expr: &'e ast::Expr, names: Names, mode: Mode) -> ElabResult<Eval<'e>> {
    let runtime = Eval::Runtime { at: expr };
    let value = match &expr.kind {
        ExprKind::Int(literal) => Comptime::Int(BigInt::from(literal.value.clone())),
        ExprKind::Bool(value) => Comptime::Bool(*value),
        ExprKind::Parenthesized(inner) => return eval(inner, names, mode),
        ExprKind::Block(block) if block.statements.is_empty() => match &block.tail {
            Some(tail) => return eval(tail, names, mode),
            None => return Ok(runtime),
        },
        ExprKind::Path(path) => {
            let Some(name) = path.as_single() else {
                return Ok(runtime);
            };
            match names.constant(name)? {
                Some(constant) if constant.ty.is_none() || mode == Mode::CompileTime => {
                    constant.value
                }
                _ => return Ok(runtime),
            }
        }
        ExprKind::Unary { operator, operand } => {
            let value = operand!(operand, names, mode);
            match (operator, value) {
                (UnaryOperator::Negate, value) => Comptime::Int(-integer(value, operand)?),
                (UnaryOperator::Not, Comptime::Bool(value)) => Comptime::Bool(!value),
                (UnaryOperator::Not, Comptime::Int(value)) => Comptime::Int(-value - 1),
            }
        }
        ExprKind::Binary {
            left,
            operator,
            right,
        } => return binary(expr, left, *operator, right, names, mode),
        _ => return Ok(runtime),
    };
    Ok(Eval::Value(value))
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

    if operator == Op::Concat {
        return Ok(Eval::Runtime { at: expr });
    }

    let left_value = operand!(left, names, mode);
    let right_value = operand!(right, names, mode);

    let value = match (operator, left_value) {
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
            return Err(error(ElabErrorKind::NegativeShiftAmount, right.span));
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

fn integer(value: Comptime, operand: &ast::Expr) -> ElabResult<BigInt> {
    match value {
        Comptime::Int(value) => Ok(value),
        Comptime::Bool(_) => Err(error(ElabErrorKind::NotInteger(Ty::Bool), operand.span)),
    }
}

fn boolean(value: Comptime, operand: &ast::Expr) -> ElabResult<bool> {
    match value {
        Comptime::Bool(value) => Ok(value),
        Comptime::Int(_) => Err(error(ElabErrorKind::IntegerAsBool, operand.span)),
    }
}

/// An `if` condition's value if it reads no hardware value. A typed constant is one.
pub(super) fn comptime_condition(expr: &ast::Expr, names: Names) -> ElabResult<Option<bool>> {
    match eval(expr, names, Mode::Hardware)? {
        Eval::Value(Comptime::Bool(taken)) => Ok(Some(taken)),
        Eval::Value(Comptime::Int(_)) => Err(error(ElabErrorKind::IntegerAsBool, expr.span)),
        Eval::Runtime { .. } => Ok(None),
    }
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
        GenericArg::Type(_) => {
            let Some(name) = argument_name(argument) else {
                return Ok(None);
            };
            match names.constant(name)? {
                Some(constant) => Ok(Some(constant.value)),
                None if names.is_domain(&name.value) => Ok(None),
                None => Err(name_error(name, names)),
            }
        }
    }
}

/// The error for requiring `expr`, which isn't compile-time.
fn not_comptime(expr: &ast::Expr, names: Names) -> ElabError {
    let ExprKind::Path(path) = &expr.kind else {
        return unsupported(construct(expr), expr.span);
    };
    match path.as_single() {
        Some(name) => name_error(name, names),
        None => unsupported("qualified names", path.span),
    }
}

/// `UnknownName`, labelled if `name` is a signal or a domain.
fn name_error(name: &ast::Ident, names: Names) -> ElabError {
    let unknown = error(ElabErrorKind::UnknownName(name.value.clone()), name.span);
    let what = if names.is_signal(&name.value) {
        "a signal, not a compile-time value"
    } else if names.is_domain(&name.value) {
        "a domain, not a value"
    } else {
        return unknown;
    };
    unknown.with_label(name.span, format!("`{}` is {what}", name.value))
}

/// What `expr` is, as an unsupported compile-time construct.
fn construct(expr: &ast::Expr) -> &'static str {
    match &expr.kind {
        ExprKind::Binary { .. } => "`++` in compile-time expressions",
        ExprKind::Block(block) if block.tail.is_none() => "empty blocks as values",
        ExprKind::Block(_) => "statements inside a compile-time block",
        ExprKind::Cast { .. } => "casts in compile-time expressions",
        ExprKind::Call { .. } => "calls in compile-time expressions",
        ExprKind::Generic { .. } => "generic arguments in compile-time expressions",
        ExprKind::Field { .. } => "fields in compile-time expressions",
        ExprKind::Index { .. } => "indexing in compile-time expressions",
        ExprKind::Slice { .. } => "bit ranges in compile-time expressions",
        ExprKind::If { .. } => "`if` in compile-time expressions",
        ExprKind::Match { .. } => "`match` in compile-time expressions",
        ExprKind::Comb(_) => "`comb` blocks in compile-time expressions",
        ExprKind::String(_) => "strings in compile-time expressions",
        ExprKind::Dontcare => "`dontcare` in compile-time expressions",
        ExprKind::Range { .. } => "ranges in compile-time expressions",
        ExprKind::Tuple(_) => "tuples in compile-time expressions",
        ExprKind::Array(_) | ExprKind::ArrayRepeat { .. } => "arrays in compile-time expressions",
        ExprKind::Struct { .. } => "struct literals in compile-time expressions",
        _ => "this compile-time expression",
    }
}
