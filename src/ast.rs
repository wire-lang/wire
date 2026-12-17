use crate::lexer::{BitPattern, IntLiteral, Symbol};
use crate::source::{Span, Spanned};

pub type Ident = Spanned<Symbol>;

/// The doc comments before a declaration, one line each, joined by newlines.
pub type Docs = Option<Box<str>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub items: Vec<Item>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub segments: Vec<Ident>,
    pub span: Span,
}

impl Path {
    /// The identifier if this path has exactly one segment.
    pub fn as_single(&self) -> Option<&Ident> {
        match self.segments.as_slice() {
            [segment] => Some(segment),
            _ => None,
        }
    }
}

/// `#[name]`, `#[name(arguments)]`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub path: Path,
    pub arguments: Option<Vec<AttributeArgument>>,
    pub span: Span,
}

/// `value` or `name = value`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeArgument {
    pub name: Option<Ident>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub docs: Docs,
    pub attributes: Vec<Attribute>,
    pub visibility: Visibility,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Private,
    Public(Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    Use(UseTree),
    Const(ConstItem),
    TypeAlias(TypeAlias),
    Domain(DomainItem),
    Struct(StructItem),
    Enum(EnumItem),
    Interface(InterfaceItem),
    Module(ModuleItem),
    ExternModule(ModuleSignature),
    Pipeline(PipelineItem),
    Function(FunctionItem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseTree {
    pub kind: UseTreeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UseTreeKind {
    /// `a::b` or `a::b as c`
    Path { path: Path, alias: Option<Ident> },
    /// `a::b::*`
    Glob { prefix: Path },
    /// `a::{b, c::d}`
    List { prefix: Path, items: Vec<UseTree> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstItem {
    pub name: Ident,
    pub ty: Option<Type>,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAlias {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainItem {
    pub name: Ident,
    pub fields: Vec<DomainField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainField {
    pub kind: DomainFieldKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainFieldKind {
    /// `clock: clk`
    Clock { signal: Ident },
    /// `reset: rst sync high`
    Reset {
        signal: Ident,
        kind: Option<Spanned<ResetKind>>,
        polarity: Option<Spanned<ResetPolarity>>,
    },
    /// `period: 40`
    Property { name: Ident, value: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKind {
    Sync,
    Async,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetPolarity {
    High,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<FieldDecl>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDecl {
    pub docs: Docs,
    pub attributes: Vec<Attribute>,
    pub name: Ident,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub repr: Option<Type>,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub docs: Docs,
    pub attributes: Vec<Attribute>,
    pub name: Ident,
    pub fields: VariantFields,
    pub discriminant: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariantFields {
    Unit,
    Tuple(Vec<Type>),
    Struct(Vec<FieldDecl>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub ports: Vec<Port>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub docs: Docs,
    pub attributes: Vec<Attribute>,
    pub name: Ident,
    pub direction: Option<Spanned<Direction>>,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
    Inout,
}

/// `module Name<...>(inputs) -> (outputs) @Domain`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSignature {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    pub domain: Option<Ident>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleItem {
    pub signature: ModuleSignature,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub parameters: Vec<Param>,
    pub return_type: Type,
    pub latency: Expr,
    pub domain: Option<Ident>,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub parameters: Vec<Param>,
    pub return_type: Option<Type>,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub docs: Docs,
    pub is_const: bool,
    pub name: Ident,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParam {
    pub docs: Docs,
    pub kind: GenericParamKind,
    pub span: Span,
}

impl GenericParam {
    pub fn name(&self) -> &Ident {
        match &self.kind {
            GenericParamKind::Type { name, .. }
            | GenericParamKind::Const { name, .. }
            | GenericParamKind::Domain { name } => name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericParamKind {
    /// `T`, `T = u<8>`
    Type { name: Ident, default: Option<Type> },
    /// `const W: uint`, `const W: uint = 8`
    Const {
        name: Ident,
        ty: Type,
        default: Option<Expr>,
    },
    /// `domain D`
    Domain { name: Ident },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Type {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeKind {
    /// `bool`, `u<8>`, `Stream<T>`, `pkg::Word`
    Path {
        path: Path,
        arguments: Vec<GenericArg>,
    },
    /// `[T; N]`
    Array {
        element: Box<Type>,
        length: Box<Expr>,
    },
    /// `(A, B)`, or the empty tuple `()`.
    Tuple(Vec<Type>),
    /// `flip T`
    Flip(Box<Type>),
    /// `fn(A, B) -> C`, a function type.
    Function {
        params: Vec<Type>,
        returns: Option<Box<Type>>,
    },
    /// `T @D`
    Domain { ty: Box<Type>, domain: Ident },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericArg {
    Type(Type),
    Const(Expr),
    /// `_`: inferred from the instance's connections.
    Infer(Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub statements: Vec<Stmt>,
    /// The final expression without a semicolon, which is the block's value.
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    /// Only on `let`, `reg`, `mem` and `const`.
    pub docs: Docs,
    pub attributes: Vec<Attribute>,
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    Empty,
    Let {
        pattern: Pattern,
        ty: Option<Type>,
        value: Option<Expr>,
    },
    Reg {
        name: Ident,
        ty: Type,
        init: Option<Expr>,
    },
    Mem {
        name: Ident,
        ty: Type,
        init: Option<Expr>,
    },
    Const(ConstItem),
    Assign {
        target: Expr,
        value: Expr,
    },
    /// `a <> b`
    Connect {
        left: Expr,
        right: Expr,
    },
    For {
        /// `None` for `_`.
        variable: Option<Ident>,
        range: LoopRange,
        body: Block,
    },
    Stage,
    Assertion {
        kind: AssertionKind,
        condition: Expr,
        message: Option<Spanned<Box<str>>>,
    },
    Return(Option<Expr>),
    /// An expression statement. Block-like expressions need no semicolon.
    Expr(Expr),
}

/// The range of a `for` loop: `start..end` or `start..=end`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopRange {
    pub start: Expr,
    pub end: Expr,
    pub inclusive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssertionKind {
    Assert,
    Assume,
    Cover,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }

    /// Block-like expressions end a statement without a semicolon.
    pub fn is_block_like(&self) -> bool {
        matches!(
            self.kind,
            ExprKind::Block(_) | ExprKind::Comb(_) | ExprKind::If { .. } | ExprKind::Match { .. }
        )
    }

    /// A block or a `comb` block: the bodies a formatted match arm has no comma after.
    pub fn is_block(&self) -> bool {
        matches!(self.kind, ExprKind::Block(_) | ExprKind::Comb(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Path(Path),
    Int(IntLiteral),
    Bool(bool),
    String(Box<str>),
    Dontcare,
    Unary {
        operator: UnaryOperator,
        operand: Box<Expr>,
    },
    Binary {
        left: Box<Expr>,
        operator: BinaryOperator,
        right: Box<Expr>,
    },
    Cast {
        value: Box<Expr>,
        ty: Type,
    },
    Call {
        callee: Box<Expr>,
        arguments: Vec<Argument>,
    },
    /// Turbofish: `Counter::<8, Sys>`, `x.trunc::<4>`
    Generic {
        target: Box<Expr>,
        arguments: Vec<GenericArg>,
    },
    Field {
        value: Box<Expr>,
        field: Spanned<FieldName>,
    },
    Index {
        value: Box<Expr>,
        index: Box<Expr>,
    },
    /// `a[high:low]`
    Slice {
        value: Box<Expr>,
        high: Box<Expr>,
        low: Box<Expr>,
    },
    Parenthesized(Box<Expr>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    /// `[value; length]`
    ArrayRepeat {
        value: Box<Expr>,
        length: Box<Expr>,
    },
    Struct {
        path: Path,
        fields: Vec<FieldInit>,
    },
    Block(Block),
    Comb(Block),
    If {
        condition: Box<Expr>,
        then_branch: Block,
        /// A `Block` or another `If`.
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldName {
    Named(Symbol),
    /// `tuple.0`
    Index(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOperator {
    Not,
    Negate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOperator {
    Or,
    And,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    BitOr,
    BitXor,
    BitAnd,
    ShiftLeft,
    ShiftRight,
    Concat,
    Add,
    Subtract,
    WrappingAdd,
    WrappingSubtract,
    Multiply,
    WrappingMultiply,
    Divide,
    Remainder,
}

impl BinaryOperator {
    /// Operators allowed inside `<...>` without a `{ }` block.
    pub const fn is_arithmetic(self) -> bool {
        matches!(
            self,
            Self::Add
                | Self::Subtract
                | Self::WrappingAdd
                | Self::WrappingSubtract
                | Self::Multiply
                | Self::WrappingMultiply
                | Self::Divide
                | Self::Remainder
        )
    }

    pub const fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Equal
                | Self::NotEqual
                | Self::Less
                | Self::LessEqual
                | Self::Greater
                | Self::GreaterEqual
        )
    }
}

/// `value` or `name: value`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argument {
    pub name: Option<Ident>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInit {
    pub name: Ident,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternKind {
    Wildcard,
    /// A binding or a constant/variant. Name resolution decides which.
    Path(Path),
    Int {
        value: IntLiteral,
        negative: bool,
    },
    BitPattern(BitPattern),
    Bool(bool),
    String(Box<str>),
    Tuple(Vec<Pattern>),
    /// `Instr::Imm(rd, _)`
    TupleStruct {
        path: Path,
        elements: Vec<Pattern>,
    },
    /// `Instr::Alu { rd, op: Op::Add, .. }`
    Struct {
        path: Path,
        fields: Vec<FieldPattern>,
        has_rest: bool,
    },
    /// `0..=9`, `-128..=-1`. Both ends are `Int` patterns.
    Range {
        start: Box<Pattern>,
        end: Box<Pattern>,
        inclusive: bool,
    },
    Or(Vec<Pattern>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPattern {
    pub name: Ident,
    /// `None` for shorthand `{ rd }`.
    pub pattern: Option<Pattern>,
    pub span: Span,
}
