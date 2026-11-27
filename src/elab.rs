use std::cell::RefCell;
use std::collections::HashMap;

use num_bigint::{BigInt, Sign};

use crate::ast::{self, BinaryOperator, ExprKind, GenericArg, StmtKind, TypeKind, UnaryOperator};
use crate::bits::Bits;
use crate::ir::{self, BinaryOp, ConstId, Module, Node, NodeId, NodeKind, Output, Port, ShiftKind};
use crate::lexer::{IntLiteral, Symbol};
use crate::source::Span;

pub const MAX_WIDTH: u32 = 1 << 16;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{message}")]
pub struct ElabError {
    pub kind: ElabErrorKind,
    pub span: Span,
    pub labels: Vec<(Span, String)>,
    pub message: String,
}

impl ElabError {
    fn with_label(mut self, span: Span, label: impl Into<String>) -> Self {
        self.labels.push((span, label.into()));
        self
    }

    /// Writes the message while the array types it names still exist.
    fn rendered(mut self) -> Self {
        self.message = self.kind.to_string();
        self
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq, strum::IntoStaticStr)]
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
    #[error("expected an integer, found {}{}", .0, .index_hint(*.0))]
    NotInteger(Ty),
    #[error("logical operators need bool operands, found {0}")]
    NotBool(Ty),
    #[error("cannot cast {from} to {to}")]
    InvalidCast { from: Ty, to: Ty },
    #[error("cannot truncate {from} to {width} bits")]
    InvalidTruncation { from: Ty, width: u32 },
    #[error("an integer literal cannot be a bool; use true or false")]
    IntegerAsBool,
    #[error("cannot mix {left} and {right}{}", widen_hint(*.left, *.right))]
    SignednessMismatch { left: Ty, right: Ty },
    #[error("literal does not fit in {ty}")]
    LiteralOutOfRange { ty: Ty },
    #[error("cannot infer the width of this literal")]
    UnsizedLiteral,
    #[error("`{0}` is defined more than once")]
    DuplicateName(Symbol),
    #[error("combinational loop through {} nodes", path.len())]
    CombinationalLoop { path: Vec<Span> },
    #[error("cannot take bits of {0}")]
    NotBits(Ty),
    #[error("bit {index} is out of range for {ty}")]
    BitOutOfRange { index: i128, ty: Ty },
    #[error("bit range [{high}:{low}] is invalid for {ty}")]
    InvalidBitRange { high: i128, low: i128, ty: Ty },
    #[error("an index into {ty} must be Index<{width}> or u<M> with 2^M <= {width}, found {index}")]
    InvalidIndexType { ty: Ty, width: u32, index: Ty },
    #[error("`++` takes u or bool operands, found {0}; use `.bits()` first")]
    NotConcatenable(Ty),
    #[error("shift amounts must be unsigned, found {0}")]
    InvalidShiftAmount(Ty),
    #[error("shift amounts cannot be negative")]
    NegativeShiftAmount,
    #[error("a shift by {amount} is not less than the width of {ty}")]
    ShiftOutOfRange { amount: u64, ty: Ty },
    #[error("Index<{0}> needs at least two values")]
    InvalidIndexBound(u32),
    #[error("`{0}` is reserved for the clock and reset of a module with registers")]
    ReservedPortName(Symbol),
    #[error("`{0}` is not assigned on every path through its `comb` block")]
    IncompleteAssignment(Symbol),
    #[error("`{0}` is read before it is assigned on every path")]
    ReadBeforeAssignment(Symbol),
    #[error("`if` and `match` statements are only allowed inside `comb` blocks")]
    HardwareControlOutsideComb,
    #[error("an integer literal cannot be an array, write `[value; N]`")]
    IntegerAsArray,
    #[error("an array needs at least one element")]
    EmptyArray,
    #[error("index {index} is out of range for {ty}")]
    IndexOutOfRange { index: i128, ty: Ty },
}

pub type ElabResult<T> = Result<T, ElabError>;

fn error(kind: ElabErrorKind, span: Span) -> ElabError {
    ElabError {
        kind,
        span,
        labels: Vec::new(),
        message: String::new(),
    }
}

fn loop_error(path: Vec<Span>) -> ElabError {
    let mut result = error(
        ElabErrorKind::CombinationalLoop { path: path.clone() },
        path[0],
    );
    for (step, span) in path.iter().enumerate().skip(1) {
        result = result.with_label(*span, format!("step {} of the loop", step + 1));
    }
    result
}

fn unsupported(what: &'static str, span: Span) -> ElabError {
    error(ElabErrorKind::Unsupported(what), span)
}

/// Signed can't be cast to unsigned, so suggest widening the unsigned side.
/// The widest `u` has no wider signed type.
fn widen_hint(left: Ty, right: Ty) -> String {
    match (left, right) {
        (Ty::U(width), _) | (_, Ty::U(width)) if width < MAX_WIDTH => {
            format!("; widen the unsigned side with `as s<{}>`", width + 1)
        }
        _ => String::new(),
    }
}

/// An `Index` becomes an integer once converted.
fn index_hint(ty: Ty) -> String {
    match ty {
        Ty::Index(_) => format!("; convert it with `as u<{}>` first", ty.width()),
        _ => String::new(),
    }
}

/// Bitwise operators work on bool, u and s only. On an `Index` they could
/// leave `0..N`, and arrays aren't integers.
fn require_bitwise(value: Value, span: Span) -> ElabResult<()> {
    match value.ty {
        Ty::Index(_) | Ty::Array { .. } => Err(error(ElabErrorKind::NotInteger(value.ty), span)),
        _ => Ok(()),
    }
}

struct OutputSlot {
    name: Symbol,
    ty: Ty,
    node: NodeId,
    driven_at: Option<Span>,
    span: Span,
}

/// Where an index points.
#[derive(Debug, Clone, Copy)]
enum Position {
    /// Known at compile time.
    Fixed(u32),
    /// Computed in hardware.
    Dynamic(Value),
}

/// Something a `comb` block assigns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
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
enum Local {
    Value(Value),
    Slot(usize),
}

struct Comb {
    slots: Vec<Slot>,
    env: Vec<Option<NodeId>>,
    scopes: Vec<HashMap<Symbol, Local>>,
}

impl Comb {
    fn slot(&self, target: Target) -> Option<usize> {
        self.slots.iter().position(|slot| slot.target == target)
    }

    fn local(&self, name: &Symbol) -> Option<Local> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ty {
    Bool,
    U(u32),
    S(u32),
    Index(u32),
    Array { id: TypeId, width: u32 },
}

thread_local! {
    /// The array types of the elaboration running on this thread.
    static TYPES: RefCell<Option<Types>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(u32);

/// `[element; length]`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Array {
    pub element: Ty,
    pub length: u32,
}

impl Ty {
    /// `[element; length]`. Equal array types share an id, so comparing `Ty`s
    /// compares structure.
    pub fn array(element: Ty, length: u32) -> Self {
        let array = Array { element, length };
        let id = Types::with(|types| match types.ids.get(&array) {
            Some(&id) => id,
            None => {
                let id = TypeId(types.arrays.len() as u32);
                types.arrays.push(array);
                types.ids.insert(array, id);
                id
            }
        });
        Self::Array {
            id,
            width: element.width().saturating_mul(length),
        }
    }

    pub fn as_array(self) -> Option<Array> {
        match self {
            Self::Array { id, .. } => Some(Types::with(|types| types.arrays[id.0 as usize])),
            _ => None,
        }
    }

    pub fn width(self) -> u32 {
        match self {
            Self::Bool => 1,
            Self::U(width) | Self::S(width) => width,
            Self::Index(bound) => u32::BITS - (bound - 1).leading_zeros(),
            Self::Array { width, .. } => width,
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Self::S(_))
    }

    /// Whether `value` is one of this type's values.
    pub fn fits(self, value: &BigInt) -> bool {
        match self {
            Self::Bool => crate::bits::fits(value, 1, false),
            Self::U(width) => crate::bits::fits(value, width, false),
            Self::S(width) => crate::bits::fits(value, width, true),
            Self::Index(bound) => value.sign() != Sign::Minus && *value < BigInt::from(bound),
            Self::Array { .. } => false,
        }
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bool => f.write_str("bool"),
            Self::U(width) => write!(f, "u<{width}>"),
            Self::S(width) => write!(f, "s<{width}>"),
            Self::Index(bound) => write!(f, "Index<{bound}>"),
            Self::Array { .. } => {
                let array = self.as_array().expect("an array type");
                write!(f, "[{}; {}]", array.element, array.length)
            }
        }
    }
}

/// The array types of one elaboration.
#[derive(Debug, Default)]
struct Types {
    arrays: Vec<Array>,
    ids: HashMap<Array, TypeId>,
}

impl Types {
    /// Runs `f` with a fresh table installed for this thread.
    fn scope<R>(f: impl FnOnce() -> R) -> R {
        struct Uninstall;
        impl Drop for Uninstall {
            fn drop(&mut self) {
                TYPES.set(None);
            }
        }

        let previous = TYPES.replace(Some(Types::default()));
        assert!(previous.is_none(), "elaboration is already running");
        let _uninstall = Uninstall;
        f()
    }

    fn with<R>(f: impl FnOnce(&mut Types) -> R) -> R {
        TYPES.with_borrow_mut(|types| {
            f(types
                .as_mut()
                .expect("array types only exist during elaboration"))
        })
    }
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

fn lower_type(ty: &ast::Type) -> ElabResult<Ty> {
    let (path, arguments) = match &ty.kind {
        TypeKind::Path { path, arguments } => (path, arguments),
        TypeKind::Array { element, length } => {
            let element = lower_type(element)?;
            return array_type(element, array_length(length)?, ty.span);
        }
        _ => return Err(unsupported("this kind of type", ty.span)),
    };
    let Some(name) = path.as_single() else {
        return Err(unsupported("qualified type names", ty.span));
    };

    match (name.value.as_str(), arguments.as_slice()) {
        ("bool", []) => Ok(Ty::Bool),
        (
            prefix @ ("u" | "s"),
            [
                GenericArg::Const(ast::Expr {
                    kind: ExprKind::Int(literal),
                    ..
                }),
            ],
        ) => integer(prefix == "s", literal_width(literal, ty.span)?, ty.span),
        (
            "Index",
            [
                GenericArg::Const(ast::Expr {
                    kind: ExprKind::Int(literal),
                    ..
                }),
            ],
        ) => {
            let bound = literal_width(literal, ty.span)?;
            if bound < 2 {
                return Err(error(ElabErrorKind::InvalidIndexBound(bound), ty.span));
            }
            Ok(Ty::Index(bound))
        }
        _ => Err(unsupported(
            "types other than bool, u<N>, s<N>, Index<N> and arrays",
            ty.span,
        )),
    }
}

fn constant(expr: &ast::Expr, ty: Ty) -> ElabResult<Bits> {
    if let Some(array) = ty.as_array() {
        return array_constant(expr, array);
    }

    if let ExprKind::Bool(value) = &expr.kind {
        return if ty == Ty::Bool {
            Ok(Bits::from_bool(*value))
        } else {
            Err(error(
                ElabErrorKind::TypeMismatch {
                    expected: ty,
                    actual: Ty::Bool,
                },
                expr.span,
            ))
        };
    }

    let Some((literal, negative)) = integer_literal(expr) else {
        return Err(unsupported("non-literal reset values", expr.span));
    };
    literal_bits(literal, negative, ty, expr.span)
}

/// An array reset value: `[a, b, ...]` or `[v; N]` of constants.
fn array_constant(expr: &ast::Expr, array: Array) -> ElabResult<Bits> {
    let mismatch = |length: usize| {
        error(
            ElabErrorKind::TypeMismatch {
                expected: Ty::array(array.element, array.length),
                actual: Ty::array(array.element, length as u32),
            },
            expr.span,
        )
    };

    let elements: Vec<Bits> = match &expr.kind {
        ExprKind::Array(elements) => {
            if elements.len() != array.length as usize {
                return Err(mismatch(elements.len()));
            }
            elements
                .iter()
                .map(|element| constant(element, array.element))
                .collect::<ElabResult<_>>()?
        }
        ExprKind::ArrayRepeat { value, length } => {
            let count = array_length(length)?;
            if count != array.length {
                return Err(mismatch(count as usize));
            }
            vec![constant(value, array.element)?; count as usize]
        }
        _ => return Err(unsupported("non-literal reset values", expr.span)),
    };

    Ok(elements
        .into_iter()
        .reduce(|low, high| Bits::concat(&high, &low))
        .expect("an array has at least one element"))
}

fn literal_u64(literal: &IntLiteral) -> Option<u64> {
    match literal.value.to_u64_digits().as_slice() {
        [] => Some(0),
        [value] => Some(*value),
        _ => None,
    }
}

fn literal_width(literal: &IntLiteral, span: Span) -> ElabResult<u32> {
    literal_u64(literal)
        .and_then(|width| u32::try_from(width).ok())
        .ok_or_else(|| unsupported("this width", span))
}

/// `5` or `-5`.
fn integer_literal(expr: &ast::Expr) -> Option<(&IntLiteral, bool)> {
    match &expr.kind {
        ExprKind::Int(literal) => Some((literal, false)),
        ExprKind::Unary {
            operator: UnaryOperator::Negate,
            operand,
        } => match &operand.kind {
            ExprKind::Int(literal) => Some((literal, true)),
            _ => None,
        },
        _ => None,
    }
}

/// The bits of a literal in `ty`, if its value is in range.
fn literal_bits(literal: &IntLiteral, negative: bool, ty: Ty, span: Span) -> ElabResult<Bits> {
    match ty {
        Ty::Bool => return Err(error(ElabErrorKind::IntegerAsBool, span)),
        Ty::Array { .. } => return Err(error(ElabErrorKind::IntegerAsArray, span)),
        _ => {}
    }

    let sign = if negative { Sign::Minus } else { Sign::Plus };
    let value = BigInt::from_biguint(sign, literal.value.clone());
    if !ty.fits(&value) {
        return Err(error(ElabErrorKind::LiteralOutOfRange { ty }, span));
    }
    Ok(Bits::from_bigint(&value, ty.width()))
}

fn integer(signed: bool, width: u32, span: Span) -> ElabResult<Ty> {
    if !(1..=MAX_WIDTH).contains(&width) {
        return Err(unsupported("widths outside 1..=65536", span));
    }
    Ok(if signed { Ty::S(width) } else { Ty::U(width) })
}

fn array_length(length: &ast::Expr) -> ElabResult<u32> {
    let ExprKind::Int(literal) = &length.kind else {
        return Err(unsupported("non-literal array lengths", length.span));
    };
    literal_width(literal, length.span)
}

/// The element type an array literal should have.
fn expected_element(expected: Option<Ty>) -> Option<Ty> {
    Some(expected?.as_array()?.element)
}

/// `[element; length]`, if it has elements and fits the width limit.
fn array_type(element: Ty, length: u32, span: Span) -> ElabResult<Ty> {
    if length == 0 {
        return Err(error(ElabErrorKind::EmptyArray, span));
    }

    if u64::from(element.width()) * u64::from(length) > u64::from(MAX_WIDTH) {
        return Err(unsupported("widths outside 1..=65536", span));
    }

    Ok(Ty::array(element, length))
}

fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single()
        .ok_or_else(|| unsupported("qualified names", path.span))
}

fn is_next(field: &ast::FieldName) -> bool {
    matches!(field, ast::FieldName::Named(name) if name.as_str() == "next")
}

/// Whether `expr` is built only from literals. Until constants exist, every
/// name is hardware, so anything else counts as a hardware condition.
fn is_comptime(expr: &ast::Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) => true,
        ExprKind::Parenthesized(inner)
        | ExprKind::Unary { operand: inner, .. }
        | ExprKind::Cast { value: inner, .. } => is_comptime(inner),
        ExprKind::Binary { left, right, .. } => is_comptime(left) && is_comptime(right),
        ExprKind::Index { value, index } => is_comptime(value) && is_comptime(index),
        ExprKind::Slice { value, high, low } => {
            is_comptime(value) && is_comptime(high) && is_comptime(low)
        }
        _ => false,
    }
}

/// An integer's signedness and width.
fn integer_parts(value: Value, span: Span) -> ElabResult<(bool, u32)> {
    match value.ty {
        Ty::U(width) => Ok((false, width)),
        Ty::S(width) => Ok((true, width)),
        Ty::Bool => Err(error(ElabErrorKind::NotInteger(Ty::Bool), span)),
        other => Err(error(ElabErrorKind::NotInteger(other), span)),
    }
}

/// Both integers with the same signedness. Widths may differ.
fn matching_integers(left: Value, right: Value, span: Span) -> ElabResult<(bool, u32, u32)> {
    let (left_signed, left_width) = integer_parts(left, span)?;
    let (right_signed, right_width) = integer_parts(right, span)?;
    if left_signed != right_signed {
        return Err(error(
            ElabErrorKind::SignednessMismatch {
                left: left.ty,
                right: right.ty,
            },
            span,
        ));
    }
    Ok((left_signed, left_width, right_width))
}

/// The width of a value whose bits can be addressed.
fn bit_width(value: Value, span: Span) -> ElabResult<u32> {
    match value.ty {
        Ty::U(width) | Ty::S(width) => Ok(width),
        Ty::Bool => Err(error(ElabErrorKind::NotBits(Ty::Bool), span)),
        Ty::Index(_) | Ty::Array { .. } => Err(error(ElabErrorKind::NotInteger(value.ty), span)),
    }
}

/// `[high:low]` of `value`.
fn bit_range(value: Value, high: &ast::Expr, low: &ast::Expr, span: Span) -> ElabResult<(u32, Ty)> {
    let width = bit_width(value, span)?;
    let (Some(high), Some(low)) = (comptime_integer(high), comptime_integer(low)) else {
        return Err(unsupported("non-literal bit ranges", span));
    };
    if !(0 <= low && low <= high && high < i128::from(width)) {
        return Err(error(
            ElabErrorKind::InvalidBitRange {
                high,
                low,
                ty: value.ty,
            },
            span,
        ));
    }
    Ok((low as u32, integer(false, (high - low + 1) as u32, span)?))
}

/// A literal index or bound: `3` or `-3`.
fn comptime_integer(expr: &ast::Expr) -> Option<i128> {
    let (literal, negative) = integer_literal(expr)?;
    let magnitude = i128::from(literal_u64(literal)?);
    Some(if negative { -magnitude } else { magnitude })
}

impl<'a> Lowerer<'a> {
    fn push(&mut self, kind: NodeKind, width: u32, span: Span) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node { kind, width, span });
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

    fn lookup_comb(&self, name: &ast::Ident) -> ElabResult<Option<Value>> {
        let Some(comb) = &self.comb else {
            return Ok(None);
        };
        let slot = match comb.local(&name.value) {
            Some(Local::Value(value)) => return Ok(Some(value)),
            Some(Local::Slot(slot)) => slot,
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
        let value = self.lookup(name)?;
        if !matches!(self.nodes[value.node.0 as usize].kind, NodeKind::Reg { .. }) {
            return Err(error(
                ElabErrorKind::NotAssignable(name.value.clone()),
                name.span,
            ));
        }
        Ok(self.comb().slot(Target::Next(value.node)))
    }

    fn lower_next_read(&mut self, register: &ast::Expr, span: Span) -> ElabResult<Value> {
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

    /// Claims every output and `.next` assigned anywhere in `block`.
    fn claim_targets(&mut self, block: &ast::Block, slots: &mut Vec<Slot>) -> ElabResult<()> {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Assign { target, .. } => self.claim_target(target, slots)?,
                StmtKind::Expr(expr) => self.claim_nested_targets(expr, slots)?,
                _ => {}
            }
        }
        match &block.tail {
            Some(tail) => self.claim_nested_targets(tail, slots),
            None => Ok(()),
        }
    }

    fn claim_nested_targets(&mut self, expr: &ast::Expr, slots: &mut Vec<Slot>) -> ElabResult<()> {
        match &expr.kind {
            ExprKind::Block(block) => self.claim_targets(block, slots),
            ExprKind::If {
                then_branch,
                else_branch,
                ..
            } => {
                self.claim_targets(then_branch, slots)?;
                match else_branch {
                    Some(otherwise) => self.claim_nested_targets(otherwise, slots),
                    None => Ok(()),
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

    fn lower_expr(&mut self, expr: &ast::Expr, expected: Option<Ty>) -> ElabResult<Value> {
        match &expr.kind {
            ExprKind::Path(path) => self.lookup(single_name(path)?),
            ExprKind::Bool(value) => Ok(Value {
                node: self.push_const(Bits::from_bool(*value), expr.span),
                ty: Ty::Bool,
            }),
            ExprKind::Int(literal) => self.lower_literal(literal, false, expected, expr.span),
            ExprKind::Parenthesized(inner) => self.lower_expr(inner, expected),
            ExprKind::Unary {
                operator: UnaryOperator::Not,
                operand,
            } => {
                let operand = self.lower_expr(operand, expected)?;
                require_bitwise(operand, expr.span)?;
                Ok(self.push_value(NodeKind::Not(operand.node), operand.ty, expr.span))
            }
            ExprKind::Unary {
                operator: UnaryOperator::Negate,
                operand,
            } => match integer_literal(expr) {
                Some((literal, negative)) => {
                    self.lower_literal(literal, negative, expected, expr.span)
                }
                None => self.lower_negation(operand, expr.span),
            },
            ExprKind::Binary {
                left,
                operator,
                right,
            } => self.lower_binary(expr.span, left, *operator, right, expected),
            ExprKind::Index { value, index } => self.lower_index(expr.span, value, index),
            ExprKind::Slice { value, high, low } => {
                self.lower_bit_range(expr.span, value, high, low)
            }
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
            ExprKind::Field { value, field } if is_next(&field.value) => {
                self.lower_next_read(value, expr.span)
            }
            ExprKind::Array(elements) => self.lower_array(expr.span, elements, expected),
            ExprKind::ArrayRepeat { value, length } => {
                self.lower_array_repeat(expr.span, value, length, expected)
            }
            _ => Err(unsupported("this expression", expr.span)),
        }
    }

    fn lower_literal(
        &mut self,
        literal: &IntLiteral,
        negative: bool,
        expected: Option<Ty>,
        span: Span,
    ) -> ElabResult<Value> {
        let ty = match expected {
            Some(ty) => ty,
            None if negative => return Err(error(ElabErrorKind::UnsizedLiteral, span)),
            None => match literal.written_width() {
                Some(width) => integer(false, width, span)?,
                None => return Err(error(ElabErrorKind::UnsizedLiteral, span)),
            },
        };
        let bits = literal_bits(literal, negative, ty, span)?;
        Ok(Value {
            node: self.push_const(bits, span),
            ty,
        })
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

        match operator {
            Op::Concat => return self.lower_concat(span, left, right),
            Op::ShiftLeft | Op::ShiftRight => {
                return self.lower_shift(span, left, operator, right, expected);
            }
            _ => (),
        }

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
                | Op::WrappingMultiply
        );
        let operand_expected = if shares_type { expected } else { None };
        let (left, right) = self.lower_operands(left, right, operand_expected)?;

        match operator {
            Op::BitAnd | Op::BitOr | Op::BitXor => {
                require_bitwise(left, span)?;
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
            Op::WrappingAdd | Op::WrappingSubtract | Op::WrappingMultiply => {
                let op = match operator {
                    Op::WrappingAdd => BinaryOp::Add,
                    Op::WrappingSubtract => BinaryOp::Sub,
                    _ => BinaryOp::Mul,
                };

                if let Ty::Index(bound) = left.ty {
                    if op == BinaryOp::Mul {
                        return Err(error(ElabErrorKind::NotInteger(left.ty), span));
                    }
                    self.expect_type(right, left.ty, span)?;
                    return Ok(self.lower_index_wrapping(op, bound, left, right, span));
                }

                integer_parts(left, span)?;
                self.expect_type(right, left.ty, span)?;
                Ok(self.push_value(NodeKind::Binary(op, left.node, right.node), left.ty, span))
            }
            Op::Add | Op::Subtract | Op::Multiply => {
                let (signed, left_width, right_width) = matching_integers(left, right, span)?;
                let (op, width, result_signed) = match operator {
                    Op::Add => (BinaryOp::Add, left_width.max(right_width) + 1, signed),
                    // Unsigned subtraction can go negative, so its result is signed.
                    Op::Subtract => (BinaryOp::Sub, left_width.max(right_width) + 1, true),
                    _ => (BinaryOp::Mul, left_width + right_width, signed),
                };
                let ty = integer(result_signed, width, span)?;
                let left = self.extend(left, width, span);
                let right = self.extend(right, width, span);
                Ok(self.push_value(NodeKind::Binary(op, left, right), ty, span))
            }
            Op::Equal
            | Op::NotEqual
            | Op::Less
            | Op::LessEqual
            | Op::Greater
            | Op::GreaterEqual => self.lower_comparison(operator, left, right, span),
            _ => Err(unsupported("this operator", span)),
        }
    }

    fn lower_negation(&mut self, operand: &ast::Expr, span: Span) -> ElabResult<Value> {
        let operand = self.lower_expr(operand, None)?;
        let (_, width) = integer_parts(operand, span)?;
        let ty = integer(true, width + 1, span)?;
        let zero = self.push_const(Bits::zero(ty.width()), span);
        let operand = self.extend(operand, ty.width(), span);
        Ok(self.push_value(NodeKind::Binary(BinaryOp::Sub, zero, operand), ty, span))
    }

    /// Lowers the non-literal side first, so a literal takes its type.
    fn lower_operands(
        &mut self,
        left: &ast::Expr,
        right: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<(Value, Value)> {
        if integer_literal(left).is_some() {
            let right = self.lower_expr(right, expected)?;
            let left = self.lower_expr(left, Some(right.ty))?;
            Ok((left, right))
        } else {
            let left = self.lower_expr(left, expected)?;
            let right = self.lower_expr(right, Some(left.ty))?;
            Ok((left, right))
        }
    }

    fn lower_comparison(
        &mut self,
        operator: BinaryOperator,
        left: Value,
        right: Value,
        span: Span,
    ) -> ElabResult<Value> {
        use BinaryOperator as Op;

        let equality = matches!(operator, Op::Equal | Op::NotEqual);
        let (left, right, signed) = match left.ty {
            Ty::Bool | Ty::Array { .. } if equality => {
                self.expect_type(right, left.ty, span)?;
                (left.node, right.node, false)
            }
            Ty::Index(_) => {
                self.expect_type(right, left.ty, span)?;
                (left.node, right.node, false)
            }
            _ => {
                let (signed, left_width, right_width) = matching_integers(left, right, span)?;
                let width = left_width.max(right_width);
                (
                    self.extend(left, width, span),
                    self.extend(right, width, span),
                    signed,
                )
            }
        };

        let less = if signed { BinaryOp::LtS } else { BinaryOp::LtU };
        let less_equal = if signed { BinaryOp::LeS } else { BinaryOp::LeU };

        let (op, first, second) = match operator {
            Op::Equal => (BinaryOp::Eq, left, right),
            Op::NotEqual => (BinaryOp::Ne, left, right),
            Op::Less => (less, left, right),
            Op::LessEqual => (less_equal, left, right),
            Op::Greater => (less, right, left),
            _ => (less_equal, right, left),
        };
        Ok(self.push_value(NodeKind::Binary(op, first, second), Ty::Bool, span))
    }

    /// Extends `value` to `width` bits, sign-filling signed values.
    fn extend(&mut self, value: Value, width: u32, span: Span) -> NodeId {
        if value.ty.width() == width {
            return value.node;
        }
        self.push(
            NodeKind::Extend {
                value: value.node,
                signed: value.ty.is_signed(),
            },
            width,
            span,
        )
    }

    fn lower_cast(&mut self, span: Span, value: &ast::Expr, ty: &ast::Type) -> ElabResult<Value> {
        let to = lower_type(ty)?;
        if integer_literal(value).is_some() {
            return self.lower_expr(value, Some(to));
        }

        let value = self.lower_expr(value, None)?;
        let widens = match (value.ty, to) {
            (from, target) if from == target => return Ok(value),
            (Ty::U(from), Ty::U(width) | Ty::S(width)) => width > from,
            (Ty::S(from), Ty::S(width)) => width > from,
            (Ty::Bool, Ty::U(_)) => true,
            (Ty::Index(_), Ty::U(width)) => width >= value.ty.width(),
            _ => false,
        };
        if !widens {
            return Err(error(
                ElabErrorKind::InvalidCast { from: value.ty, to },
                span,
            ));
        }

        Ok(Value {
            node: self.extend(value, to.width(), span),
            ty: to,
        })
    }

    fn lower_call(
        &mut self,
        span: Span,
        callee: &ast::Expr,
        arguments: &[ast::Argument],
    ) -> ElabResult<Value> {
        let (target, generic_arguments): (&ast::Expr, &[GenericArg]) = match &callee.kind {
            ExprKind::Generic { target, arguments } => (target.as_ref(), arguments.as_slice()),
            _ => (callee, &[]),
        };
        let ExprKind::Field {
            value: receiver,
            field,
        } = &target.kind
        else {
            return Err(unsupported("calls", span));
        };
        let ast::FieldName::Named(method) = &field.value else {
            return Err(unsupported("calls", span));
        };
        if !arguments.is_empty() {
            return Err(unsupported("method arguments", span));
        }

        match method.as_str() {
            "trunc" => self.lower_trunc(span, receiver, generic_arguments),
            "bits" if generic_arguments.is_empty() => self.lower_bits(receiver),
            _ => Err(unsupported("this method", span)),
        }
    }

    fn lower_trunc(
        &mut self,
        span: Span,
        receiver: &ast::Expr,
        generic_arguments: &[GenericArg],
    ) -> ElabResult<Value> {
        let [
            GenericArg::Const(ast::Expr {
                kind: ExprKind::Int(literal),
                ..
            }),
        ] = generic_arguments
        else {
            return Err(unsupported("a non-literal width", span));
        };
        let width = literal_width(literal, span)?;

        let receiver = self.lower_expr(receiver, None)?;
        let invalid = || {
            error(
                ElabErrorKind::InvalidTruncation {
                    from: receiver.ty,
                    width,
                },
                span,
            )
        };
        let (signed, from) = integer_parts(receiver, span).map_err(|_| invalid())?;
        if !(1..=from).contains(&width) {
            return Err(invalid());
        }

        let ty = integer(signed, width, span)?;
        Ok(self.slice(receiver, 0, ty, span))
    }

    fn lower_bits(&mut self, receiver: &ast::Expr) -> ElabResult<Value> {
        let receiver = self.lower_expr(receiver, None)?;
        Ok(Value {
            node: receiver.node,
            ty: Ty::U(receiver.ty.width()),
        })
    }

    fn lower_index(
        &mut self,
        span: Span,
        value: &ast::Expr,
        index: &ast::Expr,
    ) -> ElabResult<Value> {
        let value = self.lower_expr(value, None)?;
        let (element, position) = self.lower_position(value, index, span)?;
        Ok(self.element_at(value, element, position, span))
    }

    /// `+%` or `-%` on `Index<bound>`: modulo `bound`, not 2^width.
    fn lower_index_wrapping(
        &mut self,
        op: BinaryOp,
        bound: u32,
        left: Value,
        right: Value,
        span: Span,
    ) -> Value {
        let (a, b) = (left.node, right.node);
        if bound.is_power_of_two() {
            return self.push_value(NodeKind::Binary(op, a, b), left.ty, span);
        }

        let width = left.ty.width();
        let n = self.push_const(Bits::from_u64(u64::from(bound), width), span);
        let (wraps, wrapped, plain) = if op == BinaryOp::Add {
            let room = self.push(NodeKind::Binary(BinaryOp::Sub, n, b), width, span);
            let wraps = self.push(NodeKind::Binary(BinaryOp::LeU, room, a), 1, span);
            let wrapped = self.push(NodeKind::Binary(BinaryOp::Sub, a, room), width, span);
            let sum = self.push(NodeKind::Binary(BinaryOp::Add, a, b), width, span);
            (wraps, wrapped, sum)
        } else {
            let borrows = self.push(NodeKind::Binary(BinaryOp::LtU, a, b), 1, span);
            let difference = self.push(NodeKind::Binary(BinaryOp::Sub, a, b), width, span);
            let wrapped = self.push(NodeKind::Binary(BinaryOp::Add, difference, n), width, span);
            (borrows, wrapped, difference)
        };

        self.push_value(
            NodeKind::Mux {
                select: wraps,
                then: wrapped,
                otherwise: plain,
            },
            left.ty,
            span,
        )
    }

    /// Bits `lo .. lo + width(ty)` of `value` retyped.
    fn slice(&mut self, value: Value, lo: u32, ty: Ty, span: Span) -> Value {
        if lo == 0 && ty.width() == value.ty.width() {
            return Value {
                node: value.node,
                ty,
            };
        }
        self.push_value(
            NodeKind::Slice {
                value: value.node,
                lo,
            },
            ty,
            span,
        )
    }

    fn lower_bit_range(
        &mut self,
        span: Span,
        value: &ast::Expr,
        high: &ast::Expr,
        low: &ast::Expr,
    ) -> ElabResult<Value> {
        let value = self.lower_expr(value, None)?;
        let (lo, ty) = bit_range(value, high, low, span)?;
        Ok(self.slice(value, lo, ty, span))
    }

    fn lower_concat(
        &mut self,
        span: Span,
        left: &ast::Expr,
        right: &ast::Expr,
    ) -> ElabResult<Value> {
        let high = self.lower_expr(left, None)?;
        let low = self.lower_expr(right, None)?;

        for operand in [high, low] {
            if matches!(operand.ty, Ty::S(_) | Ty::Index(_) | Ty::Array { .. }) {
                return Err(error(ElabErrorKind::NotConcatenable(operand.ty), span));
            }
        }

        integer(false, high.ty.width() + low.ty.width(), span)?;
        Ok(self.concat(high, low, span))
    }

    fn lower_shift(
        &mut self,
        span: Span,
        value: &ast::Expr,
        operator: BinaryOperator,
        amount_expr: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let value = self.lower_expr(value, expected)?;
        let (signed, width) = integer_parts(value, span)?;

        let amount = match integer_literal(amount_expr) {
            Some((_, true)) => {
                return Err(error(ElabErrorKind::NegativeShiftAmount, amount_expr.span));
            }
            Some((literal, false)) => {
                let amount = literal_u64(literal)
                    .ok_or_else(|| unsupported("this shift amount", amount_expr.span))?;
                if amount >= u64::from(width) {
                    return Err(error(
                        ElabErrorKind::ShiftOutOfRange {
                            amount,
                            ty: value.ty,
                        },
                        amount_expr.span,
                    ));
                }
                let bits = (64 - amount.leading_zeros()).max(1);
                self.push_const(Bits::from_u64(amount, bits), amount_expr.span)
            }
            None => {
                let amount = self.lower_expr(amount_expr, None)?;
                match amount.ty {
                    Ty::U(_) => amount.node,
                    other => {
                        return Err(error(
                            ElabErrorKind::InvalidShiftAmount(other),
                            amount_expr.span,
                        ));
                    }
                }
            }
        };

        let kind = match (operator, signed) {
            (BinaryOperator::ShiftLeft, _) => ShiftKind::Left,
            (_, false) => ShiftKind::RightLogical,
            (_, true) => ShiftKind::RightArithmetic,
        };

        Ok(self.push_value(
            NodeKind::Shift {
                kind,
                value: value.node,
                amount,
            },
            value.ty,
            span,
        ))
    }

    /// Lowers a `comb` block by symbolic execution.
    fn lower_comb(&mut self, block: &ast::Block, span: Span) -> ElabResult<()> {
        let mut slots = Vec::new();
        self.claim_targets(block, &mut slots)?;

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
                (Target::Next(register), Some(next)) => {
                    let NodeKind::Reg { init, .. } = self.nodes[register.0 as usize].kind else {
                        unreachable!("a `.next` target is a register");
                    };
                    self.nodes[register.0 as usize].kind = NodeKind::Reg { init, next };
                }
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
                let (lo, ty) = bit_range(old, high, low, target.span)?;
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
                    None => {}
                }
                let output = self.outputs.iter().position(|slot| slot.name == name.value);
                if let Some(slot) = output.and_then(|index| self.comb().slot(Target::Output(index)))
                {
                    return Ok(slot);
                }
                let kind = if self.scope.contains_key(&name.value) {
                    ElabErrorKind::NotAssignable(name.value.clone())
                } else {
                    ElabErrorKind::UnknownName(name.value.clone())
                };
                Err(error(kind, name.span))
            }
            ExprKind::Field {
                value: register,
                field,
            } if is_next(&field.value) => Ok(self
                .next_slot(register)?
                .expect("every `.next` assigned in a block is claimed by it")),
            ExprKind::Field { .. } => Err(unsupported("assigning to fields", target.span)),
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
                    .with_label(previous, "defined in the module body here"),
            );
        }

        let ty = ty.map(lower_type).transpose()?;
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

    /// `high` above `low`, as a `u` of their combined width.
    fn concat(&mut self, high: Value, low: Value, span: Span) -> Value {
        self.push_value(
            NodeKind::Concat {
                high: high.node,
                low: low.node,
            },
            Ty::U(high.ty.width() + low.ty.width()),
            span,
        )
    }

    /// `[a, b, c]`
    fn lower_array(
        &mut self,
        span: Span,
        elements: &[ast::Expr],
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let Some((first, rest)) = elements.split_first() else {
            return Err(error(ElabErrorKind::EmptyArray, span));
        };
        let first = self.lower_expr(first, expected_element(expected))?;
        let ty = array_type(first.ty, elements.len() as u32, span)?;
        let mut array = first;
        for element in rest {
            let value = self.lower_expr(element, Some(first.ty))?;
            self.expect_type(value, first.ty, element.span)?;
            array = self.concat(value, array, span);
        }
        Ok(Value {
            node: array.node,
            ty,
        })
    }

    /// `[value; length]`
    fn lower_array_repeat(
        &mut self,
        span: Span,
        value: &ast::Expr,
        length: &ast::Expr,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let length = array_length(length)?;
        let element = self.lower_expr(value, expected_element(expected))?;
        let ty = array_type(element.ty, length, span)?;

        let mut result: Option<Value> = None;
        let mut power = element;
        let mut remaining = length;
        loop {
            if remaining & 1 == 1 {
                result = Some(match result {
                    Some(low) => self.concat(power, low, span),
                    None => power,
                });
            }
            remaining >>= 1;
            if remaining == 0 {
                break;
            }
            power = self.concat(power, power, span);
        }

        Ok(Value {
            node: result.expect("an array has at least one element").node,
            ty,
        })
    }

    /// Checks an index into `value`. Returns the element type and where it points.
    fn lower_position(
        &mut self,
        value: Value,
        index: &ast::Expr,
        span: Span,
    ) -> ElabResult<(Ty, Position)> {
        let (count, element) = match value.ty.as_array() {
            Some(array) => (array.length, array.element),
            None => (bit_width(value, span)?, Ty::Bool),
        };

        if let Some(position) = comptime_integer(index) {
            if !(0..i128::from(count)).contains(&position) {
                let kind = match value.ty {
                    Ty::Array { .. } => ElabErrorKind::IndexOutOfRange {
                        index: position,
                        ty: value.ty,
                    },
                    _ => ElabErrorKind::BitOutOfRange {
                        index: position,
                        ty: value.ty,
                    },
                };
                return Err(error(kind, index.span));
            }
            return Ok((element, Position::Fixed(position as u32)));
        }

        let index_span = index.span;
        let index = self.lower_expr(index, None)?;
        let in_range = match index.ty {
            Ty::Index(bound) => bound == count,
            Ty::U(bits) => bits < 32 && (1u64 << bits) <= u64::from(count),
            _ => false,
        };
        if !in_range {
            return Err(error(
                ElabErrorKind::InvalidIndexType {
                    ty: value.ty,
                    width: count,
                    index: index.ty,
                },
                index_span,
            ));
        }
        Ok((element, Position::Dynamic(index)))
    }

    /// `index * factor`, wide enough that it cannot overflow.
    fn scale(&mut self, index: Value, factor: u32, span: Span) -> NodeId {
        if factor == 1 {
            return index.node;
        }
        if factor.is_power_of_two() {
            let shift = factor.trailing_zeros();
            let zeros = self.push_const(Bits::zero(shift), span);
            return self.push(
                NodeKind::Concat {
                    high: index.node,
                    low: zeros,
                },
                index.ty.width() + shift,
                span,
            );
        }
        let width = index.ty.width() + (u32::BITS - factor.leading_zeros());
        let index = self.extend(index, width, span);
        let factor = self.push_const(Bits::from_u64(u64::from(factor), width), span);
        self.push(NodeKind::Binary(BinaryOp::Mul, index, factor), width, span)
    }

    /// The `element`-typed element of `value` at `position`.
    fn element_at(&mut self, value: Value, element: Ty, position: Position, span: Span) -> Value {
        match position {
            Position::Fixed(index) => self.slice(value, index * element.width(), element, span),
            Position::Dynamic(index) => {
                let amount = self.scale(index, element.width(), span);
                let shifted = self.push_value(
                    NodeKind::Shift {
                        kind: ShiftKind::RightLogical,
                        value: value.node,
                        amount,
                    },
                    Ty::U(value.ty.width()),
                    span,
                );
                self.slice(shifted, 0, element, span)
            }
        }
    }

    /// `old` with bits `lo .. lo + width(part)` replaced by `part`.
    fn splice(&mut self, old: Value, lo: u32, part: Value, span: Span) -> Value {
        let width = old.ty.width();
        let top = lo + part.ty.width();
        let mut spliced = part;
        if lo > 0 {
            let below = self.slice(old, 0, Ty::U(lo), span);
            spliced = self.concat(spliced, below, span);
        }
        if top < width {
            let above = self.slice(old, top, Ty::U(width - top), span);
            spliced = self.concat(above, spliced, span);
        }
        Value {
            node: spliced.node,
            ty: old.ty,
        }
    }

    /// `old` with the part-sized slot at `index` replaced by `part`.
    fn splice_dynamic(&mut self, old: Value, index: Value, part: Value, span: Span) -> Value {
        let width = old.ty.width();
        let amount = self.scale(index, part.ty.width(), span);

        let ones = Bits::zero(part.ty.width()).not().extend(width, false);
        let ones = self.push_const(ones, span);
        let hole = self.push(
            NodeKind::Shift {
                kind: ShiftKind::Left,
                value: ones,
                amount,
            },
            width,
            span,
        );
        let keep = self.push(NodeKind::Not(hole), width, span);
        let kept = self.push(NodeKind::Binary(BinaryOp::And, old.node, keep), width, span);

        // Zero-extended, so a negative element doesn't spill over its neighbours
        let part = self.slice(part, 0, Ty::U(part.ty.width()), span);
        let part = self.extend(part, width, span);
        let placed = self.push(
            NodeKind::Shift {
                kind: ShiftKind::Left,
                value: part,
                amount,
            },
            width,
            span,
        );
        self.push_value(NodeKind::Binary(BinaryOp::Or, kept, placed), old.ty, span)
    }

    fn splice_at(&mut self, old: Value, position: Position, part: Value, span: Span) -> Value {
        match position {
            Position::Fixed(index) => self.splice(old, index * part.ty.width(), part, span),
            Position::Dynamic(index) => self.splice_dynamic(old, index, part, span),
        }
    }
}

#[cfg(test)]
mod tests {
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
    fn only_outputs_can_be_assigned() {
        let error = lower_error("module M(a: in bool) -> (y: out bool) { a = true; y = a; }");
        assert_eq!(error, ElabErrorKind::NotAssignable(Symbol::from("a")));

        let error = lower_error("module M() -> (havled: out bool) { halved = true; }");
        assert_eq!(error, ElabErrorKind::UnknownName(Symbol::from("halved")));
    }

    #[test]
    fn clk_and_rst_are_reserved_with_registers() {
        let error = lower_error(
            "module M(clk: in bool) -> (q: out bool) { reg r: bool = false; r.next = clk; q = r; }",
        );
        assert_eq!(error, ElabErrorKind::ReservedPortName(Symbol::from("clk")));

        let error = lower_error(
            "module M(a: in bool) -> (rst: out bool) { reg r: bool = false; r.next = a; rst = r; }",
        );
        assert_eq!(error, ElabErrorKind::ReservedPortName(Symbol::from("rst")));

        // Without registers there are no implicit ports to clash with.
        lower_source("module M(clk: in bool) -> (rst: out bool) { rst = clk; }").unwrap();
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
        let outputs = simulate(
            "module Mask(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
                y = sum ^ mask;
                let sum = a +% b;
                let mask: u<4> = 0b1010;
            }",
            &[3, 4],
        );
        assert_eq!(outputs, vec![(3 + 4) ^ 0b1010]);
    }

    #[test]
    fn a_let_takes_its_width_from_its_definition() {
        let error = lower_error(
            "module M() -> (y: out u<4>) {
                let unused = 5;
                y = 0;
            }",
        );
        assert_eq!(error, ElabErrorKind::UnsizedLiteral);
    }

    #[test]
    fn rejects_loops_through_lets() {
        // Unannotated: caught while lowering, because neither width is known.
        let error = lower_error(
            "module M() -> (y: out bool) {
                let p = !q;
                let q = !p;
                y = p;
            }",
        );
        assert!(matches!(
            error,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 2
        ));

        let error = lower_error(
            "module M() -> (y: out bool) {
                let p: bool = !q;
                let q: bool = !p;
                y = p;
            }",
        );
        assert!(matches!(
            error,
            ElabErrorKind::CombinationalLoop { path } if path.len() == 4
        ));
    }

    #[test]
    fn lets_cannot_shadow() {
        let error = lower_error(
            "module M(a: in bool) -> (y: out bool) {
                let x = a;
                let x = !a;
                y = x;
            }",
        );
        assert!(matches!(error, ElabErrorKind::DuplicateName(_)));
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
        let error = lower_error(
            "module M(a: in u<8>) -> (y: out u<8>) {
                let mask = 0xF;
                y = a & mask;
            }",
        );
        assert_eq!(
            error,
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
                ElabErrorKind::NotInteger(Ty::Bool),
            ),
            (
                "module M() -> (y: out bool) { y = 1; }",
                ElabErrorKind::IntegerAsBool,
            ),
        ];

        for (source, expected) in cases {
            assert_eq!(lower_error(source), expected, "{source}");
        }
    }

    #[test]
    fn signed_arithmetic_grows_and_sign_extends() {
        let outputs = simulate(
            "module M(a: in s<4>, b: in s<4>) -> (
                sum: out s<5>,
                difference: out s<5>,
                product: out s<8>,
                wide: out s<8>,
                low: out s<2>,
            ) {
                sum = a + b;
                difference = a - b;
                product = a * b;
                wide = a as s<8>;
                low = b.trunc::<2>();
            }",
            &[bits(-8, 4), 7],
        );
        assert_eq!(
            outputs,
            vec![
                bits(-1, 5),
                bits(-15, 5),
                bits(-56, 8),
                bits(-8, 8),
                bits(-1, 2),
            ]
        );
    }

    #[test]
    fn unsigned_subtraction_and_negation_are_signed() {
        let outputs = simulate(
            "module M(a: in u<4>, b: in u<4>)
                -> (difference: out s<5>, negated: out s<5>, widened: out s<5>) {
                difference = a - b;
                negated = -a;
                widened = b as s<5>;
            }",
            &[3, 15],
        );
        assert_eq!(outputs, vec![bits(-12, 5), bits(-3, 5), 15]);
    }

    #[test]
    fn comparisons_follow_signedness() {
        // 0b1000 is 8 as a u<4> but -8 as an s<4>.
        let outputs = simulate(
            "module M(ua: in u<4>, ub: in u<4>, sa: in s<4>, sb: in s<4>, wide: in s<8>) -> (
                unsigned_less: out bool,
                signed_less: out bool,
                greater: out bool,
                at_least: out bool,
                extended: out bool,
            ) {
                unsigned_less = ua < ub;
                signed_less = sa < sb;
                greater = sb > sa;
                at_least = sa >= -8;
                extended = sa > wide;
            }",
            &[0b1000, 0b0111, 0b1000, 0b0111, bits(-5, 8)],
        );
        assert_eq!(outputs, vec![0, 1, 1, 1, 0]);
    }

    #[test]
    fn signed_literals_are_range_checked() {
        let outputs = simulate(
            "module M() -> (low: out s<4>, high: out s<4>, one: out s<1>, min: out s<64>) {
                low = -8;
                high = 7;
                one = -1;
                min = -9223372036854775808;
            }",
            &[],
        );
        assert_eq!(outputs, vec![bits(-8, 4), 7, 1, 1 << 63]);

        let cases = [
            (
                "module M() -> (y: out s<4>) { y = -9; }",
                ElabErrorKind::LiteralOutOfRange { ty: Ty::S(4) },
            ),
            (
                "module M() -> (y: out s<4>) { y = 8; }",
                ElabErrorKind::LiteralOutOfRange { ty: Ty::S(4) },
            ),
            (
                "module M(a: in u<4>) -> (y: out u<4>) { y = a +% -1; }",
                ElabErrorKind::LiteralOutOfRange { ty: Ty::U(4) },
            ),
            (
                "module M() -> (y: out bool) { let x = -1; y = true; }",
                ElabErrorKind::UnsizedLiteral,
            ),
            (
                "module M() -> (y: out bool) { y = 99999999999999999999999; }",
                ElabErrorKind::IntegerAsBool,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(lower_error(source), expected, "{source}");
        }
    }

    #[test]
    fn signedness_errors_suggest_a_widening_cast() {
        let message = |source| lower_source(source).unwrap_err().to_string();

        assert_eq!(
            message("module M(a: in u<4>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix u<4> and s<4>; widen the unsigned side with `as s<5>`"
        );
        assert_eq!(
            message("module M(a: in s<8>, b: in u<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix s<8> and u<4>; widen the unsigned side with `as s<5>`"
        );
        assert_eq!(
            message("module M(a: in u<64>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix u<64> and s<4>; widen the unsigned side with `as s<65>`"
        );
        assert_eq!(
            message("module M(a: in u<65536>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
            "cannot mix u<65536> and s<4>"
        );
    }

    #[test]
    fn rejects_mixed_signedness_and_lossy_signed_casts() {
        let cases = [
            (
                "module M(a: in u<4>, b: in s<4>) -> (y: out bool) { y = a < b; }",
                ElabErrorKind::SignednessMismatch {
                    left: Ty::U(4),
                    right: Ty::S(4),
                },
            ),
            (
                "module M(a: in s<4>, b: in u<4>) -> (y: out s<5>) { y = a + b; }",
                ElabErrorKind::SignednessMismatch {
                    left: Ty::S(4),
                    right: Ty::U(4),
                },
            ),
            (
                "module M(a: in u<4>) -> (y: out s<4>) { y = a as s<4>; }",
                ElabErrorKind::InvalidCast {
                    from: Ty::U(4),
                    to: Ty::S(4),
                },
            ),
            (
                "module M(a: in s<4>) -> (y: out u<8>) { y = a as u<8>; }",
                ElabErrorKind::InvalidCast {
                    from: Ty::S(4),
                    to: Ty::U(8),
                },
            ),
            (
                "module M(a: in bool) -> (y: out bool) { y = a < a; }",
                ElabErrorKind::NotInteger(Ty::Bool),
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(lower_error(source), expected, "{source}");
        }
    }

    #[test]
    fn bit_access_concatenation_and_shifts() {
        // word = 0b1011_0010, sel = 4, sample = -7
        let outputs = simulate(
            "module Bits(word: in u<8>, sel: in u<3>, sample: in s<8>)
                -> (top: out bool, picked: out bool, nibble: out u<4>,
                    swapped: out u<8>, scaled: out u<8>, halved: out s<8>) {
                top = word[7];
                picked = word[sel];
                nibble = word[7:4];
                swapped = word[3:0] ++ word[7:4];
                scaled = word << 2;
                halved = sample >> 1;
            }",
            &[0b1011_0010, 4, bits(-7, 8)],
        );
        assert_eq!(&outputs[..5], &[1, 1, 0b1011, 0b0010_1011, 0b1100_1000]);
        assert_eq!(to_signed(outputs[5], 8), -4);
    }

    #[test]
    fn concatenated_literals_keep_their_written_width() {
        let outputs = simulate(
            "module M(word: in u<8>, flag: in bool, raw: in s<4>)
                -> (shifted: out u<12>, packed: out u<6>) {
                shifted = word ++ 0b0000;
                packed = flag ++ flag ++ raw.bits();
            }",
            &[0xAB, 1, 0b1001],
        );
        assert_eq!(outputs, vec![0xAB0, 0b11_1001]);
    }

    #[test]
    fn dynamic_shifts_saturate() {
        let outputs = simulate(
            "module M(x: in u<8>, s: in s<8>, n: in u<4>, wide: in s<64>, far: in u<7>)
                -> (left: out u<8>, right: out s<8>, wide_left: out s<64>, wide_right: out s<64>) {
                left = x << n;
                right = s >> n;
                wide_left = wide << far;
                wide_right = wide >> far;
            }",
            &[0xFF, 0x80, 9, bits(-100, 64), 64],
        );
        assert_eq!(outputs[0], 0);
        assert_eq!(to_signed(outputs[1], 8), -1);
        assert_eq!(outputs[2], 0);
        assert_eq!(to_signed(outputs[3], 64), -1);
    }

    #[test]
    fn rejects_invalid_bit_access_concatenation_and_shifts() {
        let module = |body: &str| {
            format!(
                "module M(word: in u<8>, wide: in u<4>, sample: in s<8>, odd: in u<6>, flag: in bool)
                    -> (y: out u<16>, b: out bool) {{ {body} }}"
            )
        };
        let cases = [
            (
                "b = word[8]; y = 0;",
                ElabErrorKind::BitOutOfRange {
                    index: 8,
                    ty: Ty::U(8),
                },
            ),
            (
                "b = word[wide]; y = 0;",
                ElabErrorKind::InvalidIndexType {
                    ty: Ty::U(8),
                    width: 8,
                    index: Ty::U(4),
                },
            ),
            (
                "b = odd[wide[2:0]]; y = 0;",
                ElabErrorKind::InvalidIndexType {
                    ty: Ty::U(6),
                    width: 6,
                    index: Ty::U(3),
                },
            ),
            ("b = flag[0]; y = 0;", ElabErrorKind::NotBits(Ty::Bool)),
            (
                "y = word[2:5] as u<16>; b = false;",
                ElabErrorKind::InvalidBitRange {
                    high: 2,
                    low: 5,
                    ty: Ty::U(8),
                },
            ),
            (
                "y = sample ++ word; b = false;",
                ElabErrorKind::NotConcatenable(Ty::S(8)),
            ),
            (
                "y = (word << sample) as u<16>; b = false;",
                ElabErrorKind::InvalidShiftAmount(Ty::S(8)),
            ),
            (
                "y = (word << -1) as u<16>; b = false;",
                ElabErrorKind::NegativeShiftAmount,
            ),
            (
                "y = (word >> 8) as u<16>; b = false;",
                ElabErrorKind::ShiftOutOfRange {
                    amount: 8,
                    ty: Ty::U(8),
                },
            ),
        ];

        for (body, expected) in cases {
            let source = module(body);
            assert_eq!(lower_error(&source), expected, "{source}");
        }
    }

    #[test]
    fn an_index_has_the_width_of_its_largest_value() {
        for (bound, width) in [(2, 1), (3, 2), (8, 3), (9, 4), (10, 4), (16, 4), (17, 5)] {
            assert_eq!(Ty::Index(bound).width(), width, "Index<{bound}>");
        }
    }

    #[test]
    fn index_arithmetic_wraps_at_its_bound() {
        for bound in [2_u64, 3, 8, 10, 17] {
            let module = lower_source(&format!(
                "module M(a: in Index<{bound}>, b: in Index<{bound}>)
                    -> (sum: out Index<{bound}>, difference: out Index<{bound}>) {{
                    sum = a +% b;
                    difference = a -% b;
                }}"
            ))
            .unwrap();
            let mut simulator = crate::sim::Simulator::new(&module);

            for a in 0..bound {
                for b in 0..bound {
                    assert_eq!(
                        step_u64(&mut simulator, &[a, b]),
                        vec![(a + b) % bound, (a + bound - b) % bound],
                        "Index<{bound}>: a = {a}, b = {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_index_register_counts_modulo_its_bound() {
        let module = lower_source(
            "module Decade(en: in bool) -> (count: out u<4>, done: out bool) {
                reg c: Index<10> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c as u<4>;
                done = c == 9;
            }",
        )
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);

        for cycle in 0..25 {
            let count = cycle % 10;
            assert_eq!(
                step_u64(&mut simulator, &[1]),
                vec![count, u64::from(count == 9)],
                "cycle {cycle}"
            );
        }
    }

    #[test]
    fn an_index_selects_bits_of_any_width() {
        let word = 0b10_1100_1010_u64;
        for at in 0..10 {
            let outputs = simulate(
                "module M(word: in u<10>, at: in Index<10>) -> (bit: out bool) {
                    bit = word[at];
                }",
                &[word, at],
            );
            assert_eq!(outputs, vec![(word >> at) & 1], "at = {at}");
        }
    }

    #[test]
    fn rejects_operations_that_could_leave_an_index_range() {
        let module = |body: &str| {
            format!(
                "module M(i: in Index<10>, j: in Index<12>, n: in u<4>)
                    -> (y: out Index<10>, b: out bool, w: out u<4>) {{ {body} }}"
            )
        };
        let index = Ty::Index(10);
        let cases = [
            (
                "y = i +% 10;",
                ElabErrorKind::LiteralOutOfRange { ty: index },
            ),
            (
                "y = i +% j;",
                ElabErrorKind::TypeMismatch {
                    expected: index,
                    actual: Ty::Index(12),
                },
            ),
            ("w = i + n;", ElabErrorKind::NotInteger(index)),
            ("w = i & n;", ElabErrorKind::NotInteger(index)),
            ("y = i *% i;", ElabErrorKind::NotInteger(index)),
            ("y = !i;", ElabErrorKind::NotInteger(index)),
            ("b = i[0];", ElabErrorKind::NotInteger(index)),
            ("w = i ++ n;", ElabErrorKind::NotConcatenable(index)),
            (
                "b = i < n;",
                ElabErrorKind::TypeMismatch {
                    expected: index,
                    actual: Ty::U(4),
                },
            ),
            (
                "y = n as Index<10>;",
                ElabErrorKind::InvalidCast {
                    from: Ty::U(4),
                    to: index,
                },
            ),
            (
                "w = i as u<3>;",
                ElabErrorKind::InvalidCast {
                    from: index,
                    to: Ty::U(3),
                },
            ),
            (
                "b = n[i];",
                ElabErrorKind::InvalidIndexType {
                    ty: Ty::U(4),
                    width: 4,
                    index,
                },
            ),
        ];

        for (body, expected) in cases {
            let source = module(body);
            assert_eq!(lower_error(&source), expected, "{source}");
        }

        let error = lower_error("module M(i: in Index<1>) -> (y: out bool) { y = false; }");
        assert_eq!(error, ElabErrorKind::InvalidIndexBound(1));
    }

    #[test]
    fn comb_paths_merge_through_muxes() {
        let source = "module M(a: in bool, s: in u<2>, b: in u<4>) -> (y: out u<4>, z: out u<4>) {
            comb {
                if a { y = b; } else { y = 0; }
                if s == 0 { z = 1; } else if s == 1 { z = 2; } else { z = 3; }
            }
        }";
        assert_eq!(simulate(source, &[1, 0, 7]), vec![7, 1]);
        assert_eq!(simulate(source, &[0, 1, 7]), vec![0, 2]);
        assert_eq!(simulate(source, &[0, 3, 7]), vec![0, 3]);
    }

    #[test]
    fn comb_reads_see_earlier_assignments() {
        // Inside the block `y` changes, but outside it `z` sees the final value.
        let source = "module M(a: in u<4>) -> (y: out u<4>, w: out u<4>, z: out u<4>) {
            z = y;
            comb {
                y = a;
                w = y +% 1;
                y = y +% 2;
            }
        }";
        assert_eq!(simulate(source, &[5]), vec![7, 6, 7]);
    }

    #[test]
    fn comb_locals_shadow_and_merge() {
        let source = "module M(a: in bool, b: in bool) -> (y: out bool, z: out bool) {
            comb {
                let t = a;
                let t = !t;
                y = t;
                let u: bool;
                if b { u = a; } else { u = true; }
                z = u;
            }
        }";
        assert_eq!(simulate(source, &[1, 1]), vec![0, 1]);
        assert_eq!(simulate(source, &[1, 0]), vec![0, 1]);
        assert_eq!(simulate(source, &[0, 1]), vec![1, 0]);
    }

    #[test]
    fn an_unassigned_next_holds() {
        let module = lower_source(
            "module Count(en: in bool, clear: in bool) -> (count: out u<4>, upcoming: out u<4>) {
                reg c: u<4> = 0;
                count = c;
                comb {
                    if en { c.next = c +% 1; }
                    if clear { c.next = 0; }
                    upcoming = c.next;
                }
            }",
        )
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);

        assert_eq!(step_u64(&mut simulator, &[1, 0]), vec![0, 1]);
        assert_eq!(step_u64(&mut simulator, &[0, 0]), vec![1, 1]);
        assert_eq!(step_u64(&mut simulator, &[1, 0]), vec![1, 2]);
        assert_eq!(step_u64(&mut simulator, &[1, 1]), vec![2, 0]);
        assert_eq!(step_u64(&mut simulator, &[0, 0]), vec![0, 0]);
    }

    #[test]
    fn rejects_latches_early_reads_and_extra_drivers() {
        let module = |body: &str| {
            format!("module M(a: in bool, b: in bool) -> (y: out bool, z: out bool) {{ {body} }}")
        };
        let y = || Symbol::from("y");
        let cases = [
            (
                "comb { if a { y = b; } z = a; }",
                ElabErrorKind::IncompleteAssignment(y()),
            ),
            (
                "comb { z = y; y = a; }",
                ElabErrorKind::ReadBeforeAssignment(y()),
            ),
            (
                "comb { if a { y = b; } z = y; y = a; }",
                ElabErrorKind::ReadBeforeAssignment(y()),
            ),
            (
                "comb { let t: bool; y = t; z = a; }",
                ElabErrorKind::ReadBeforeAssignment(Symbol::from("t")),
            ),
            (
                "comb { let t = a; t = b; y = t; z = a; }",
                ElabErrorKind::NotAssignable(Symbol::from("t")),
            ),
            (
                "comb { let a = b; y = a; z = a; }",
                ElabErrorKind::DuplicateName(Symbol::from("a")),
            ),
            (
                "y = a; comb { y = b; z = a; }",
                ElabErrorKind::MultipleDrivers(y()),
            ),
            (
                "comb { y = b; z = a; } y = a;",
                ElabErrorKind::MultipleDrivers(y()),
            ),
            (
                "comb { y = a; } comb { y = b; z = a; }",
                ElabErrorKind::MultipleDrivers(y()),
            ),
            (
                "if a { y = b; } else { y = a; } z = a;",
                ElabErrorKind::HardwareControlOutsideComb,
            ),
            (
                "z = a; if a { y = b; } else { y = a; }",
                ElabErrorKind::HardwareControlOutsideComb,
            ),
        ];

        for (body, expected) in cases {
            let source = module(body);
            assert_eq!(lower_error(&source), expected, "{source}");
        }
    }

    #[test]
    fn loops_through_comb_blocks_are_found() {
        let error = lower_error(
            "module M() -> (y: out bool, z: out bool) {
                comb { y = !z; }
                comb { z = !y; }
            }",
        );
        assert!(
            matches!(error, ElabErrorKind::CombinationalLoop { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn next_follows_the_first_true_branch() {
        let module = lower_source(
            "module M(load: in bool, up: in bool, down: in bool, value: in u<4>)
                -> (count: out u<4>) {
                reg c: u<4> = 0;
                count = c;
                comb {
                    if load { c.next = value; }
                    else if up { c.next = c +% 1; }
                    else if down { c.next = c -% 1; }
                }
            }",
        )
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);

        // load wins over up and down, up wins over down, and nothing set holds.
        assert_eq!(step_u64(&mut simulator, &[1, 1, 1, 9]), vec![0]);
        assert_eq!(step_u64(&mut simulator, &[0, 1, 1, 0]), vec![9]);
        assert_eq!(step_u64(&mut simulator, &[0, 0, 1, 0]), vec![10]);
        assert_eq!(step_u64(&mut simulator, &[0, 0, 0, 0]), vec![9]);
        assert_eq!(step_u64(&mut simulator, &[0, 0, 0, 0]), vec![9]);
    }

    #[test]
    fn next_reads_as_the_register_until_assigned() {
        let module = lower_source(
            "module M(en: in bool) -> (before: out u<4>, after: out u<4>) {
                reg c: u<4> = 3;
                comb {
                    before = c.next;
                    if en { c.next = c +% 1; }
                    after = c.next;
                }
            }",
        )
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);

        assert_eq!(step_u64(&mut simulator, &[1]), vec![3, 4]);
        assert_eq!(step_u64(&mut simulator, &[0]), vec![4, 4]);
    }

    #[test]
    fn unread_value_less_locals_need_no_value() {
        // Rule 3 only constrains reads. These locals produce no hardware.
        for body in [
            "comb { let u: bool; if a { u = b; } y = a; }",
            "comb { { let u: bool; } y = a; }",
        ] {
            let source = format!("module M(a: in bool, b: in bool) -> (y: out bool) {{ {body} }}");
            lower_source(&source).unwrap();
        }
    }

    #[test]
    fn control_flow_errors_point_somewhere_useful() {
        let module =
            |body: &str| format!("module M(a: in bool, b: in bool) -> (y: out bool) {{ {body} }}");
        let cases = [
            (
                "if true { y = a; } else { y = b; }",
                ElabErrorKind::Unsupported("compile-time `if`"),
            ),
            (
                "if !(1 == 2) { y = a; } else { y = b; }",
                ElabErrorKind::Unsupported("compile-time `if`"),
            ),
            (
                "if (a) { y = a; } else { y = b; }",
                ElabErrorKind::HardwareControlOutsideComb,
            ),
            (
                "if { a } { y = a; } else { y = b; }",
                ElabErrorKind::HardwareControlOutsideComb,
            ),
            ("match a { _ => {} }", ElabErrorKind::Unsupported("`match`")),
            (
                "comb { match a { _ => {} } y = a; }",
                ElabErrorKind::Unsupported("`match`"),
            ),
        ];

        for (body, expected) in cases {
            let source = module(body);
            assert_eq!(lower_error(&source), expected, "{source}");
        }
    }

    #[test]
    fn values_can_be_wider_than_64_bits() {
        let module = lower_source(
            "module Wide(a: in u<64>, b: in u<64>)
                -> (sum: out u<65>, product: out u<128>, big: out u<100>) {
                sum = a + b;
                product = a * b;
                big = 0x8000000000000000000000001;
            }",
        )
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);

        let max = Bits::from_u64(u64::MAX, 64);
        let outputs = simulator.step(&[max.clone(), max]);
        let m = BigInt::from(u64::MAX);
        assert_eq!(outputs[0].to_bigint(false), &m + &m);
        assert_eq!(outputs[1].to_bigint(false), &m * &m);
        assert_eq!(outputs[2].to_bigint(false), (BigInt::from(1) << 99) + 1);
    }

    #[test]
    fn wide_literals_are_range_checked() {
        let error =
            lower_error("module M() -> (y: out u<99>) { y = 0x8000000000000000000000001; }");
        assert_eq!(error, ElabErrorKind::LiteralOutOfRange { ty: Ty::U(99) });

        let error = lower_error("module M() -> (y: out u<65537>) { y = 0; }");
        assert_eq!(
            error,
            ElabErrorKind::Unsupported("widths outside 1..=65536")
        );
    }

    #[test]
    fn arrays_put_element_zero_in_the_low_bits() {
        let source = "module M(a: in u<8>, b: in u<8>)
            -> (pair: out [u<8>; 2], same: out [u<4>; 3], flat: out u<16>) {
            pair = [a, b];
            same = [5; 3];
            flat = [a, b].bits();
        }";
        assert_eq!(simulate(source, &[0x12, 0x34]), vec![0x3412, 0x555, 0x3412]);
    }

    #[test]
    fn elements_are_read_by_literal_and_hardware_indices() {
        let source = "module M(table: in [u<8>; 3], at: in Index<3>, low: in u<1>)
            -> (first: out u<8>, picked: out u<8>, either: out u<8>) {
            first = table[0];
            picked = table[at];
            either = table[low];
        }";
        let table = 0x33_22_11;
        let element = |index: u64| (table >> (8 * index)) & 0xFF;
        for at in 0..3 {
            assert_eq!(
                simulate(source, &[table, at, at & 1]),
                vec![0x11, element(at), element(at & 1)],
                "at = {at}"
            );
        }
    }

    #[test]
    fn indexing_scales_by_any_element_width() {
        let source = "module M(table: in [u<3>; 5], at: in Index<5>) -> (picked: out u<3>) {
            picked = table[at];
        }";
        // Elements 2, 3, 4, 5, 6.
        let table: u64 = (0..5).map(|index| (index + 2) << (3 * index)).sum();
        for at in 0..5 {
            assert_eq!(simulate(source, &[table, at]), vec![at + 2], "at = {at}");
        }
    }

    #[test]
    fn nested_arrays_index_twice() {
        let source = "module M(grid: in [[u<4>; 2]; 2], row: in Index<2>, column: in Index<2>)
            -> (cell: out u<4>) {
            cell = grid[row][column];
        }";
        // Row 0 is [0xA, 0xB], row 1 is [0xC, 0xD].
        for (row, column, cell) in [(0, 0, 0xA), (0, 1, 0xB), (1, 0, 0xC), (1, 1, 0xD)] {
            assert_eq!(simulate(source, &[0xDCBA, row, column]), vec![cell]);
        }
    }

    #[test]
    fn arrays_compare_for_equality() {
        let source = "module M(a: in [u<4>; 2], b: in [u<4>; 2]) -> (same: out bool) {
            same = a == b;
        }";
        assert_eq!(simulate(source, &[0x12, 0x12]), vec![1]);
        assert_eq!(simulate(source, &[0x12, 0x21]), vec![0]);
    }

    #[test]
    fn comb_blocks_assign_elements_and_bits() {
        let source = "module M(v: in [u<4>; 3], at: in Index<3>, x: in u<4>, n: in u<4>)
            -> (set: out [u<4>; 3], fixed: out [u<4>; 3], word: out u<8>) {
            comb {
                set = v;
                set[at] = x;
                fixed = v;
                fixed[0] = 0;
                fixed[2] = fixed[0] +% 1;
                word = 0;
                word[7:4] = n;
                word[0] = true;
            }
        }";
        let v = 0x321;
        for at in 0..3 {
            let set = (v & !(0xF << (4 * at))) | (0xA << (4 * at));
            assert_eq!(
                simulate(source, &[v, at, 0xA, 0x5]),
                vec![set, 0x120, 0x51],
                "at = {at}"
            );
        }
    }

    #[test]
    fn array_registers_reset_and_update_elements() {
        let module = lower_source(
            "module Taps(d: in u<4>) -> (taps: out [u<4>; 3]) {
                reg r: [u<4>; 3] = [1, 2, 3];
                taps = r;
                comb {
                    r.next[0] = d;
                    r.next[1] = r[0];
                    r.next[2] = r[1];
                }
            }",
        )
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);

        assert_eq!(step_u64(&mut simulator, &[4]), vec![0x321]);
        assert_eq!(step_u64(&mut simulator, &[5]), vec![0x214]);
        assert_eq!(step_u64(&mut simulator, &[6]), vec![0x145]);
    }

    #[test]
    fn arrays_can_be_wider_than_64_bits() {
        let module = lower_source(
            "module M(words: in [u<64>; 3], at: in Index<3>) -> (picked: out u<64>) {
                picked = words[at];
            }",
        )
        .unwrap();
        let words = (BigInt::from(3) << 128) | (BigInt::from(2) << 64) | BigInt::from(1);
        let mut simulator = crate::sim::Simulator::new(&module);

        for at in 0..3 {
            let outputs = simulator.step(&[Bits::from_bigint(&words, 192), Bits::from_u64(at, 2)]);
            assert_eq!(
                outputs[0].to_bigint(false),
                BigInt::from(at + 1),
                "at = {at}"
            );
        }
    }

    #[test]
    fn rejects_invalid_arrays_and_element_access() {
        let module = |body: &str| {
            format!(
                "module M(a: in [u<4>; 3], i: in u<2>, n: in u<4>, g: in [[u<4>; 2]; 2])
                    -> (y: out [u<4>; 3], e: out u<4>, b: out bool, h: out [[u<4>; 2]; 2]) {{ {body} }}"
            )
        };
        let message = |body: &str| lower_source(&module(body)).unwrap_err().to_string();

        let messages = [
            ("e = a[3];", "index 3 is out of range for [u<4>; 3]"),
            (
                "e = a[i];",
                "an index into [u<4>; 3] must be Index<3> or u<M> with 2^M <= 3, found u<2>",
            ),
            ("y = [n, n];", "expected [u<4>; 3], found [u<4>; 2]"),
            (
                "h = [[n, n]];",
                "expected [[u<4>; 2]; 2], found [[u<4>; 2]; 1]",
            ),
            ("b = a < a;", "expected an integer, found [u<4>; 3]"),
            ("y = !a;", "expected an integer, found [u<4>; 3]"),
            ("e = a[3:0];", "expected an integer, found [u<4>; 3]"),
            (
                "e = a ++ n;",
                "`++` takes u or bool operands, found [u<4>; 3]; use `.bits()` first",
            ),
        ];
        for (body, expected) in messages {
            assert_eq!(message(body), expected, "{body}");
        }

        let kinds = [
            ("y = 0;", ElabErrorKind::IntegerAsArray),
            (
                "y = [n, true, n];",
                ElabErrorKind::TypeMismatch {
                    expected: Ty::U(4),
                    actual: Ty::Bool,
                },
            ),
            (
                "comb { y[0] = n; }",
                ElabErrorKind::ReadBeforeAssignment(Symbol::from("y")),
            ),
            (
                "y[0] = n;",
                ElabErrorKind::Unsupported("assigning part of a signal outside a `comb` block"),
            ),
        ];
        for (body, expected) in kinds {
            let source = module(body);
            assert_eq!(lower_error(&source), expected, "{source}");
        }

        assert_eq!(
            lower_error("module M() -> (y: out [bool; 0]) { }"),
            ElabErrorKind::EmptyArray
        );
    }

    #[test]
    fn each_compilation_names_its_own_array_types() {
        let first = lower_source("module M(a: in [u<8>; 2]) -> (y: out u<8>) { y = a; }")
            .unwrap_err()
            .to_string();
        let second = lower_source("module M(a: in [bool; 5]) -> (y: out u<8>) { y = a; }")
            .unwrap_err()
            .to_string();

        assert_eq!(first, "expected u<8>, found [u<8>; 2]");
        assert_eq!(second, "expected u<8>, found [bool; 5]");
    }

    #[test]
    #[should_panic(expected = "array types only exist during elaboration")]
    fn array_types_only_exist_during_elaboration() {
        Ty::array(Ty::Bool, 2);
    }
}
