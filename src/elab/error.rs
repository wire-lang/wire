use std::fmt;

use num_bigint::{BigInt, Sign};

use crate::lexer::Symbol;
use crate::source::Span;

use super::types::{MAX_WIDTH, Ty, distinct};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{message}")]
pub struct ElabError {
    pub kind: ElabErrorKind,
    pub span: Span,
    pub labels: Vec<(Span, String)>,
    pub message: String,
}

impl ElabError {
    pub(crate) fn with_label(mut self, span: Span, label: impl Into<String>) -> Self {
        self.labels.push((span, label.into()));
        self
    }

    /// Writes the message while the types it names still exist.
    pub(crate) fn rendered(mut self) -> Self {
        self.message = self.kind.to_string();
        self
    }

    /// Whether this error stops the elaboration of its module instance, or
    /// of the file's constants: one that exceeds a budget or a nesting limit.
    pub(crate) fn stops(&self) -> bool {
        matches!(
            self.kind,
            ElabErrorKind::ElaborationLimit(Limit::Steps(_) | Limit::Depth | Limit::Nesting)
        )
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq, strum::IntoStaticStr)]
pub enum ElabErrorKind {
    /// What follows from an error already reported, such as a read of a
    /// name whose declaration failed. It is never reported itself.
    #[error("an earlier error")]
    Reported,
    #[error("not supported yet: {0}")]
    Unsupported(&'static str),
    #[error("unknown name `{0}`")]
    UnknownName(Symbol),
    /// A defined attribute written where it is not defined, and what it is
    /// defined on. It is reported as `UnknownName`.
    #[strum(to_string = "UnknownName")]
    #[error("`#[{name}]` is defined only on {place}")]
    MisplacedAttribute { name: Symbol, place: &'static str },
    #[error("`#[{0}]` takes no arguments")]
    UnexpectedArguments(Symbol),
    /// A name `#[verilog]` does not take. It is reported as
    /// `InvalidAttributeArguments`.
    #[strum(to_string = "InvalidAttributeArguments")]
    #[error("{0}")]
    RejectedVerilogAttribute(VerilogAttributeProblem),
    /// The attribute, and the arguments it takes.
    #[error("`#[{name}]` takes {expected}")]
    InvalidAttributeArguments {
        name: Symbol,
        expected: &'static str,
    },
    #[error("`{callee}` takes {}, found {found}", counted(.expected, "argument"))]
    ArgumentCount {
        callee: Symbol,
        expected: usize,
        found: usize,
    },
    #[error("`{0}` is assigned more than once")]
    MultipleDrivers(Symbol),
    #[error("`{0}` cannot be assigned")]
    NotAssignable(Symbol),
    #[error("expected an interface")]
    NotAnInterface,
    #[error("{0}")]
    InvalidDirection(DirectionProblem),
    #[error("expected {}, found {}", distinct(*.expected, *.actual)[0], distinct(*.expected, *.actual)[1])]
    TypeMismatch { expected: Ty, actual: Ty },
    #[error("{0}")]
    ComptimeTypeMismatch(Box<ComptimeMismatch>),
    #[error("expected an integer, found {}{}", .0, .index_hint(*.0))]
    NotInteger(Ty),
    #[error("cannot cast {} to {}", distinct(*.from, *.to)[0], distinct(*.from, *.to)[1])]
    InvalidCast { from: Ty, to: Ty },
    #[error("cannot truncate {from} to {width} bits")]
    InvalidTruncation { from: Ty, width: u32 },
    #[error("cannot sign-extend {from} to {width} bits{}", narrow_hint(*.width))]
    InvalidExtension { from: Ty, width: u32 },
    #[error("an integer cannot be a bool; use true or false")]
    IntegerAsBool,
    #[error("cannot mix {left} and {right}{}", widen_hint(*.left, *.right))]
    SignednessMismatch { left: Ty, right: Ty },
    #[error("value does not fit in {ty}")]
    ValueOutOfRange { ty: Ty },
    #[error("cannot infer the width of this value")]
    UnsizedValue,
    #[error("`{0}` is defined more than once")]
    DuplicateName(Symbol),
    #[error("{}", reserved(.0))]
    ReservedName(Symbol),
    #[error("combinational loop through {}", counted(&path.len(), "node"))]
    CombinationalLoop { path: Vec<Span> },
    #[error(
        "this value asserts an async reset and can glitch; use an `||` of bits of registers, top-level inputs, extern module outputs, constants or the `in_reset` of a domain with an async reset, each negated or not"
    )]
    ResetGlitch,
    #[error("bit range [{high}:{low}] is invalid for {ty}")]
    InvalidBitRange { high: i128, low: i128, ty: Ty },
    #[error("an index into {ty} must be Index<{width}> or u<M> with 2^M <= {width}, found {index}")]
    InvalidIndexType { ty: Ty, width: u32, index: Ty },
    #[error("`++` takes u or bool operands, found {0}; use `.bits()` first")]
    NotConcatenable(Ty),
    #[error("shift amounts must be unsigned, found {0}")]
    InvalidShiftAmount(Ty),
    /// The shift amount, and the shifted type if it has a width.
    #[error("{}", shift_out_of_range(.amount, *.ty))]
    ShiftOutOfRange { amount: BigInt, ty: Option<Ty> },
    #[error("Index<{0}> needs at least two values")]
    InvalidIndexBound(u32),
    #[error("{0}")]
    InvalidWidth(Box<TypeWidth>),
    #[error("`{0}` is not assigned on every path through its `comb` block")]
    IncompleteAssignment(Symbol),
    #[error("`{0}` is read before it is assigned on every path")]
    ReadBeforeAssignment(Symbol),
    #[error("`if` and `match` statements are only allowed inside `comb` blocks")]
    HardwareControlOutsideComb,
    #[error("an array needs at least one element")]
    EmptyArray,
    #[error("index {index} is out of range for {of}")]
    IndexOutOfRange {
        index: i128,
        /// The indexed value's type, or what it is: "an array of 3 elements".
        of: Symbol,
    },
    #[error("{0}")]
    DomainMismatch(DomainClash),
    #[error("{0}")]
    InvalidGenericArgument(GenericProblem),
    #[error("only modules, pipelines and interfaces take domain parameters")]
    InvalidDomainParameter,
    #[error("`{setting}` must be {expected}")]
    InvalidDomainSetting {
        setting: Symbol,
        expected: &'static str,
    },
    #[error("`{0}` is never driven")]
    UndrivenSignal(Symbol),
    /// An input or `inout` port of an instance that its call gives no argument.
    #[error("{} `{port}` of `{instance}` has no argument", if *.inout { "`inout` port" } else { "input" })]
    #[strum(serialize = "UndrivenSignal")]
    MissingArgument {
        instance: Symbol,
        port: Symbol,
        inout: bool,
    },
    #[error("`{module}` has no input `{port}`")]
    UnknownInput { module: Symbol, port: Symbol },
    #[error("`{module}` has no output `{port}`")]
    UnknownOutput { module: Symbol, port: Symbol },
    /// The callee as written, if it is a name.
    #[error("{} cannot be called", .0.as_ref().map_or("this value".to_string(), |name| format!("`{name}`")))]
    NotCallable(Option<Symbol>),
    /// What is not compile-time: "`a`", "`dontcare`", "this call".
    #[error("{0} is not a compile-time value")]
    NotComptime(Symbol),
    #[error("this value is unused; only calls and expressions without a value can be statements")]
    UnusedValue,
    #[error(
        "a domain can only be given on the type of a port, register, memory, `let`, interface field or pipeline parameter"
    )]
    UnexpectedDomain,
    #[error("arguments must be all named or all positional")]
    MixedArguments,
    #[error("{}", not_a_value(.name, .what))]
    NotAValue { name: Symbol, what: Valueless },
    /// The path of one of the modules a target's `top` names, or `None` if it names none.
    #[error("{}", ambiguous_top(.0))]
    AmbiguousTop(Option<Symbol>),
    #[error("`{0}` is private to its file")]
    PrivateItem(Symbol),
    #[error("cannot import `{path}`: {problem}")]
    UnresolvedImport {
        path: Symbol,
        problem: ImportProblem,
    },
    #[error("`{0}` is ambiguous: two glob imports provide different items of that name")]
    AmbiguousName(Symbol),
    #[error("{0}")]
    ElaborationLimit(Limit),
    #[error("division by zero")]
    DivisionByZero,
    #[error("missing field `{field}` of `{ty}`")]
    MissingField { ty: Ty, field: Symbol },
    /// `ty` is the rendered type of the value matched.
    #[error("this pattern doesn't match `{ty}`")]
    PatternMismatch { ty: Symbol },
    #[error("`{0}` is not a hardware type")]
    NotPackable(Symbol),
    #[error("`{variant}` has the same tag as `{other}`")]
    DuplicateTag { variant: Symbol, other: Symbol },
    #[error("`{variant}` is a {form} variant")]
    VariantForm { variant: Symbol, form: &'static str },
    #[error("an integer cannot be a `{0}`")]
    IntegerAsAggregate(Ty),
    /// `ty` is the rendered type of the value matched.
    #[error("this match doesn't cover every value of `{ty}`")]
    NonExhaustiveMatch { ty: Symbol },
    /// The widths, and the type that sets the expected one where a type does.
    #[error("{}", width_mismatch(*.expected, *.actual, *.ty))]
    WidthMismatch {
        expected: u32,
        actual: u32,
        ty: Option<Ty>,
    },
    #[error("a function cannot {0}")]
    NotInFunction(&'static str),
    #[error("a value block cannot {0}")]
    NotInValueBlock(&'static str),
    #[error("a `comb` block cannot {0}")]
    NotInComb(&'static str),
    #[error("`return` is only allowed in a function's body and its generate constructs")]
    ReturnOutsideFunction,
    #[error("a pipeline cannot {0}")]
    NotInPipeline(&'static str),
    #[error("`stage;` is only allowed in a pipeline's body and its generate constructs")]
    StageOutsidePipeline,
    #[error("{0}")]
    LatencyMismatch(Box<LatencyProblem>),
    #[error("`{function}` {}", if *.returns { "must return a value here" } else { "returns no value" })]
    ReturnMismatch { function: Symbol, returns: bool },
    #[error("{}", if *.masked {
        format!("a masked write needs words that are arrays `[T; K]`, found {}", .ty)
    } else {
        format!("a memory's type must be an array `[T; N]`, found {}", .ty)
    })]
    InvalidMemoryType {
        /// The memory's type, or for a masked write its element type.
        ty: Ty,
        masked: bool,
    },
    #[error("{0}")]
    InvalidInitFile(Box<InitFileProblem>),
    #[error("`{kind}` failed{}", .message.as_ref().map(|message| format!(": {message}")).unwrap_or_default())]
    StaticAssertFailed {
        /// `assert` or `assume`.
        kind: &'static str,
        message: Option<Box<str>>,
    },
    #[error("{0}")]
    InvalidTest(TestProblem),
    #[error("{0}")]
    MultipleClockSources(ClockClash),
    #[error("{0}")]
    IncompatibleSimModel(Box<ModelProblem>),
    #[error("{0}")]
    UnemittedAttribute(Unemitted),
}

/// What has Verilog attributes that nothing in the Verilog output carries.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Unemitted {
    /// The memory, which the Verilog output does not declare.
    #[error(
        "memory `{0}` has no write port and no contents, so the Verilog output does not \
         declare it and nothing carries its attributes"
    )]
    Memory(Symbol),
    #[error("this `let` declares no signal, so nothing carries its attributes")]
    Let,
}

/// Why `#[verilog]` does not take an attribute's name.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum VerilogAttributeProblem {
    #[error("`{0}` is a Verilog keyword, which no attribute is named")]
    Keyword(Symbol),
    #[error(
        "`#[verilog]` does not take `{0}`, which makes a synthesis tool build other hardware \
         than the design describes"
    )]
    Rejected(Symbol),
    #[error(
        "`#[verilog]` takes no value that contains `no_rw_check`, which makes a synthesis tool \
         build other hardware than the design describes"
    )]
    RejectedValue,
}

fn shift_out_of_range(amount: &BigInt, ty: Option<Ty>) -> String {
    match ty {
        Some(ty) if amount.sign() != num_bigint::Sign::Minus => {
            format!("a shift by {amount} is not less than the width of {ty}")
        }
        _ => format!("shift amounts cannot be negative, found {amount}"),
    }
}

/// Why a direction or an `inout` connection is invalid.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum DirectionProblem {
    /// The `in` or `out` written on a module's port.
    #[error(
        "a module's port takes no `{0}`: the ports before `->` are inputs, and those after it are outputs"
    )]
    Written(&'static str),
    #[error("`inout` port `{0}` must be in the first list, before `->`")]
    Output(Symbol),
    #[error("interface field `{0}` cannot be `inout`")]
    Field(Symbol),
    /// The port, and its type as written.
    #[error("`inout` port `{port}` must be bool or u<N>, found {found}")]
    Type { port: Symbol, found: Symbol },
    #[error("`inout` port `{0}` has no domain")]
    Domain(Symbol),
    /// The module as messages name it, and its port.
    #[error("`{module}` has `inout` port `{port}`, so it can only be the top module")]
    Instantiated { module: Symbol, port: Symbol },
    /// The extern module's port, as messages name it.
    #[error("the argument of `inout` port `{0}` must be an `inout` port of this module")]
    Argument(Symbol),
    /// The two bundles, as messages name them.
    #[error("`{left}` and `{right}` are both bundles, so neither side of `<>` drives")]
    Bundles { left: Symbol, right: Symbol },
}

/// How a clock or reset gets a second source.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ClockClash {
    /// What has two sources: "the clock of `Pix`".
    #[error("{0} has more than one source")]
    Sources(String),
    /// What is needed here from a port while an instance sources it.
    #[error("{0} is sourced inside an instance, so it can't come from a port here")]
    Port(String),
}

/// Why a module can't be an extern module's model.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ModelProblem {
    #[error("`{0}` is an extern module; a model must be a module")]
    Extern(Symbol),
    #[error("`{0}` is a pipeline; a model must be a module")]
    Pipeline(Symbol),
    /// The model, the extern module's port, and whether it is an input.
    #[error("`{model}` has no {} `{port}`", if *.input { "input" } else { "output" })]
    MissingPort {
        model: Symbol,
        port: Symbol,
        input: bool,
    },
    /// The model, and its port the extern module doesn't have.
    #[error("`{model}` has a port `{port}`, which the extern module doesn't have")]
    ExtraPort { model: Symbol, port: Symbol },
    #[error(
        "`{port}` of the model is {}, but the extern module's is {}",
        distinct(*.found, *.expected)[0],
        distinct(*.found, *.expected)[1]
    )]
    PortType {
        port: Symbol,
        expected: Ty,
        found: Ty,
    },
    #[error(
        "`{port}` of the model is in domain `{found}`, but the extern module's is in `{expected}`"
    )]
    PortDomain {
        port: Symbol,
        expected: Symbol,
        found: Symbol,
    },
    /// A port that is a `reset` output of the model and not of the extern
    /// module, or the other way round when not `model`.
    #[error(
        "`{port}` of {} is a `reset` output, but {} is not",
        if *.model { "the model" } else { "the extern module" },
        if *.model { "the extern module's" } else { "the model's" }
    )]
    ResetPort { port: Symbol, model: bool },
    /// The model, and what it needs: "the clock of `Sys`".
    #[error("`{model}` needs {what}, which the extern module has no port for")]
    Needs { model: Symbol, what: String },
}

/// Why a test module is used where it can't be.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum TestProblem {
    #[error("a test module has no ports")]
    Ports,
    #[error("a test module cannot be the top module")]
    Top,
    #[error("a test module is never checked by `wire formal`, so it takes no `#[formal]`")]
    Formal,
    #[error("`{0}` is a test module, which cannot be instantiated")]
    Instantiated(Symbol),
}

/// Why a pipeline's stages don't match its latency.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum LatencyProblem {
    /// The pipeline as written, and how many `stage;` statements ran.
    #[error("`{pipeline}` has latency {latency}, but {}", counted_stages(*.stages))]
    Stages {
        pipeline: Symbol,
        latency: BigInt,
        stages: u32,
    },
    /// The pipeline as written, and the stage its result is in.
    #[error("the result of `{pipeline}` is in stage {stage}, after its latency {latency}")]
    Late {
        pipeline: Symbol,
        latency: u32,
        stage: u32,
    },
}

/// `1 stage; runs`, `2 stage; statements run`.
fn counted_stages(stages: u32) -> String {
    match stages {
        1 => "1 `stage;` runs".to_owned(),
        _ => format!("{stages} `stage;` statements run"),
    }
}

/// Something named that has no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Valueless {
    /// An instance with this many outputs, other than one.
    Instance {
        outputs: usize,
    },
    Memory,
    /// A memory's `write`.
    Write,
    /// An instance's clock or reset output: `clock` or `reset`.
    Clocking(&'static str),
    /// An `inout` port.
    Inout,
    Package,
}

/// Why a `use` names nothing it can import.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ImportProblem {
    #[error("`{0}` names no item or package here")]
    Unknown(Symbol),
    /// The segment after an item.
    #[error("`{0}` is not an item or a package; only those can be imported")]
    NotAnItem(Symbol),
    #[error("`{0}` is not a package")]
    NotAPackage(Symbol),
    #[error("it can be resolved only through itself")]
    Cycle,
}

/// Why a memory's contents can't be read from its `#[init_file]`.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum InitFileProblem {
    #[error("cannot read `{path}`: {reason}")]
    Unreadable { path: String, reason: String },
    #[error("line {line} of `{path}` is not a hex word")]
    Malformed { path: String, line: usize },
    #[error("`{path}` has more than {depth} words")]
    TooManyWords { path: String, depth: u32 },
    #[error("contents are given both by `=` and by `#[init_file]`")]
    Twice,
}

/// How values of two domains meet.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum DomainClash {
    /// One operation reads values of both domains.
    #[error("this combines values in domains `{0}` and `{1}`")]
    Operands(Symbol, Symbol),

    /// A value drives a register, output or instance input of another domain.
    #[error("expected a value in domain `{expected}`, found one in `{actual}`")]
    Driver { expected: Symbol, actual: Symbol },
}

/// Why elaboration stopped.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Limit {
    #[error("`{0}` instantiates itself")]
    Instantiation(Symbol),
    #[error("`{0}` depends on itself")]
    Constant(Symbol),
    #[error(
        "calls and constants nest more than {} deep",
        super::comptime::MAX_DEPTH
    )]
    Depth,
    #[error("elaborating `{0}` takes more than {max} steps", max = super::generate::MAX_STEPS)]
    Steps(Symbol),
    #[error("instances are nested more than {} deep", super::comptime::MAX_DEPTH)]
    Nesting,
    #[error("`{0}` contains itself")]
    Type(Symbol),
    #[error("{0}")]
    Memory(Box<MemorySize>),
}

/// A memory with too many words or bits.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{}", memory_limit(.memory, .words, *.width))]
pub struct MemorySize {
    pub memory: Symbol,
    pub words: BigInt,
    /// The width of a word.
    pub width: u32,
}

/// A type whose width is outside 1 to `MAX_WIDTH`.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{}", invalid_width(.ty, .width))]
pub struct TypeWidth {
    /// The rendered type.
    pub ty: Symbol,
    pub width: BigInt,
}

/// The message for a type of `width` bits, which is outside 1 to `MAX_WIDTH`.
fn invalid_width(ty: &Symbol, width: &BigInt) -> String {
    match width.sign() {
        Sign::NoSign => {
            format!("`{ty}` has no bits; a hardware type is 1 to {MAX_WIDTH} bits wide")
        }
        _ => {
            format!("`{ty}` is {width} bits wide; a hardware type is at most {MAX_WIDTH} bits wide")
        }
    }
}

/// The message for a memory of `words` words of `width` bits, too many words or bits.
fn memory_limit(memory: &Symbol, words: &BigInt, width: u32) -> String {
    use super::memory::{MAX_BITS, MAX_WORDS};
    match *words > BigInt::from(MAX_WORDS) {
        true => format!("memory `{memory}` holds {words} words, more than {MAX_WORDS}"),
        false => format!(
            "memory `{memory}` holds {} bits, more than {MAX_BITS}",
            words * width
        ),
    }
}

/// Why generic arguments don't fit a module's parameters.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum GenericProblem {
    #[error("`{module}` takes {}", counted(.count, "generic argument"))]
    TooMany { module: Symbol, count: usize },
    #[error("`{0}` needs an argument")]
    Missing(Symbol),
    #[error("`{parameter}` expects {expected}")]
    WrongKind {
        parameter: Symbol,
        expected: &'static str,
    },
    #[error("cannot infer `{0}`; give it with `::<…>`")]
    Uninferred(Symbol),
    #[error("cannot infer `{0}` of the top module; give its value")]
    UninferredTop(Symbol),
    #[error("cannot infer `{parameter}` of `{item}`; give the value a type")]
    UninferredType { parameter: Symbol, item: Symbol },
    #[error("`{0}` is inferred after the ports and constants are evaluated; give it with `::<…>`")]
    InferredDomain(Symbol),
}

pub type ElabResult<T> = Result<T, ElabError>;

pub(crate) fn error(kind: ElabErrorKind, span: Span) -> ElabError {
    ElabError {
        kind,
        span,
        labels: Vec::new(),
        message: String::new(),
    }
}

/// `Reported` at `span`.
pub(crate) fn reported(span: Span) -> ElabError {
    error(ElabErrorKind::Reported, span)
}

pub(super) fn loop_error(path: Vec<Span>) -> ElabError {
    let mut result = error(
        ElabErrorKind::CombinationalLoop { path: path.clone() },
        path[0],
    );
    for (step, span) in path.iter().enumerate().skip(1) {
        result = result.with_label(*span, format!("step {} of the loop", step + 1));
    }
    result
}

pub(crate) fn unsupported(what: &'static str, span: Span) -> ElabError {
    error(ElabErrorKind::Unsupported(what), span)
}

/// `1 input`, `2 inputs`.
fn counted(count: &usize, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    }
}

/// A comptime value of the wrong type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComptimeMismatch {
    /// What must have the type, if it has a name.
    pub name: Option<Symbol>,
    /// The type, with an article: "a `uint`".
    pub expected: Symbol,
    /// What it is instead: "`-1`", "a string".
    pub found: Symbol,
}

impl fmt::Display for ComptimeMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (expected, found) = (&self.expected, &self.found);
        match &self.name {
            Some(name) => write!(f, "`{name}` must be {expected}, found {found}"),
            None => write!(f, "expected {expected}, found {found}"),
        }
    }
}

/// `1 element`, `2 elements`.
pub(super) fn count_of(count: usize, noun: &str) -> String {
    counted(&count, noun)
}

fn not_a_value(name: &Symbol, what: &Valueless) -> String {
    match what {
        Valueless::Instance { outputs: 0 } => format!(
            "`{name}` has no outputs; it can only be instantiated as a statement or with `let`"
        ),
        Valueless::Instance { outputs } => {
            format!("`{name}` has {outputs} outputs; read one as `{name}.<output>`")
        }
        Valueless::Memory => {
            format!("`{name}` is a memory; read it with `{name}.read(address)`")
        }
        Valueless::Write => format!("`{name}.write` has no value"),
        Valueless::Clocking(signal) => {
            format!("`{name}` is a {signal}; it drives its domain's {signal}, not a value")
        }
        Valueless::Inout => format!(
            "`{name}` is an `inout` port; it can only be connected to an extern module's `inout` port"
        ),
        Valueless::Package => format!("`{name}` is a package, not a value"),
    }
}

/// Signed can't be cast to unsigned, so suggest widening the unsigned side.
/// The widest `u` has no wider signed type.
fn width_mismatch(expected: u32, actual: u32, ty: Option<Ty>) -> String {
    match ty {
        Some(ty) => format!("expected {expected} bits for {ty}, found {actual}"),
        None => format!("expected {expected} bits, found {actual}"),
    }
}

/// No type is 0 bits wide, so `trunc` can't give one either.
fn narrow_hint(width: u32) -> &'static str {
    match width {
        0 => "",
        _ => "; use `trunc` to narrow it",
    }
}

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

/// Why `name` is reserved.
fn ambiguous_top(name: &Option<Symbol>) -> String {
    match name {
        Some(path) => {
            format!("more than one module has this name; give its path, such as `{path}`")
        }
        None => "more than one module could be the top; mark one `#[top]`".to_owned(),
    }
}

fn reserved(name: &Symbol) -> String {
    match name.as_str() {
        "std" | "this" | "super" => {
            format!("`{name}` is reserved: Verilator rejects it as a name")
        }
        "mailbox" | "process" | "randomize" | "semaphore" => {
            format!("`{name}` is reserved: it brings in Verilator's built-in package `std`")
        }
        "root" => format!("`{name}` is reserved: it starts a path from the root package"),
        _ => {
            format!("`{name}` contains `__` or ends in `_`, which generated Verilog names reserve")
        }
    }
}
