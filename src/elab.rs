mod aggregate;
mod array;
mod assertion;
mod comb;
mod comptime;
mod domain;
mod error;
mod expr;
mod extern_module;
pub mod facts;
mod function;
mod generate;
mod generics;
mod instance;
mod instantiated;
mod interface;
mod literal;
mod matching;
mod memory;
mod method;
mod naming;
mod pipeline;
mod reset;
mod types;
mod unused;
mod value;
mod verilog_attribute;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use num_bigint::BigInt;

use crate::ast::{self, ExprKind, StmtKind};
use crate::bits::Bits;
use crate::elab::generics::{NO_PARAMS, Open, Params, Partial, Unbound, check_no_domains};
use crate::ir::{
    self, Clocking, ConstId, Design, DomainId, EnumId, Instance, Label, Module, ModuleId,
    ModuleKind, Node, NodeId, NodeKind, Output, Port, ReadDuringWrite, ReadKind, ResetKind,
    ResetPolarity, Signal as ClockSignal,
};
use crate::lexer::Symbol;
use crate::resolve::{FileId, ItemId, Program, Resolver};
use crate::schedule;
use crate::source::Span;
use crate::spool::{TopName, TopRequest};

use aggregate::{Destructured, PatternState, TypeItems, pattern_names};
pub use assertion::TestSettings;
use comb::{Comb, Local, Target};
use comptime::{BODY, Budget, Constants, Mode, ModuleNames, Names, ScopeId};
#[cfg(test)]
use domain::SYS;
use domain::{Clockings, Domains, Term, Var, Variable};
pub use error::ElabError;
use error::{
    DirectionProblem, ElabResult, GenericProblem, Limit, TestProblem, loop_error, reported,
};
pub(crate) use error::{ElabErrorKind, ImportProblem, error, unsupported};
use extern_module::check_names;
use function::{Called, Functions, check_parameters};
use generate::{Projection, Statement, part_name};
use instance::{DeferredInstance, DeferredState};
use interface::{
    DeclaredPort, Flattened, InterfaceValue, PortNames, Shape, not_a_value, port_name_span,
    port_type,
};
use literal::constant;
use memory::MemorySlot;
use pipeline::{Pipeline, pipeline_module};
use types::{Ty, Types, lower_type};
use unused::{Reads, Settled, SignalKind, allows_unused, checked_name, unused_signal};
pub use unused::{Usage, Warning, WarningKind};

/// An output or a value-less `let`: its wire, and where it is driven.
struct Signal {
    name: Symbol,
    wire: Value,
    drivers: Drivers,
    span: Span,
}

struct OutputSlot {
    signal: Signal,
    /// Its port's name: `y`, or `s_valid` for a field of interface port `s`.
    port: Symbol,
    domain: DomainId,
}

/// Where an output or a value-less `let` is driven.
#[derive(Debug, Default)]
struct Drivers {
    /// Where the whole signal is driven.
    whole: Option<Span>,
    /// For a signal driven one part at a time: each part's wire, and where it is driven.
    /// Array elements are in index order, tuple elements and struct fields in declaration order.
    elements: Option<Vec<(NodeId, Option<Span>)>>,
}

impl Drivers {
    /// Where the signal, or any part of it, was driven first.
    fn first(&self) -> Option<Span> {
        self.whole.or_else(|| {
            let elements = self.elements.iter().flatten();
            elements.filter_map(|&(_, at)| at).min_by_key(|at| at.start)
        })
    }

    /// Where signal `name` of type `ty` is first driven, or `UndrivenSignal` at `span` if it or any part is not.
    fn check(&self, name: &Symbol, ty: Ty, span: Span) -> ElabResult<Span> {
        if self.whole.is_none()
            && let Some(elements) = &self.elements
            && let Some(index) = elements.iter().position(|(_, at)| at.is_none())
        {
            let part = part_name(name, ty, index);
            return Err(error(ElabErrorKind::UndrivenSignal(part), span));
        }
        self.first()
            .ok_or_else(|| error(ElabErrorKind::UndrivenSignal(name.clone()), span))
    }
}

/// A condition, arm test or guard of an `if` or `match`, recorded where the
/// code being lowered runs.
#[derive(Debug, Clone)]
struct Decision {
    node: NodeId,
    /// The conditions and tests that must hold for it to run, each with its
    /// required value.
    path: Vec<(NodeId, bool)>,
    span: Span,
}

#[derive(Debug, Clone, Copy)]
enum Binding {
    Value(Value),
    Let(usize),
    /// A value-less `let`, in `Lowerer::let_slots`.
    Slot(usize),
    Instance(usize),
    /// An instance created at its first use, in `Lowerer::deferred`.
    Deferred(usize),
    /// A name bound by a destructuring `let`, in `Lowerer::destructured`.
    Part(usize),
    /// A memory, in `Lowerer::memories`.
    Memory(usize),
    /// An interface port, in `Lowerer::interfaces`.
    Interface(usize),
    /// An `inout` port, in `Lowerer::inouts`.
    Inout(usize),
    /// A name whose declaration has an error. Reading it is `Reported`.
    Failed,
}

/// The names declared in one scope of the module body.
#[derive(Default)]
struct Scope {
    bindings: HashMap<Symbol, Binding>,
    definitions: HashMap<Symbol, Span>,
    /// The names declared in the scopes nested in this one, which it may not repeat.
    inner: HashMap<Symbol, Span>,
}

#[derive(Debug, Clone, Copy)]
enum LetState {
    Pending,
    InProgress {
        wire: Option<Value>,
    },
    Done(Value),
    /// Its value has an error.
    Failed,
}

#[derive(Debug, Clone, Copy)]
struct PendingLet<'a> {
    name: &'a ast::Ident,
    ty: Option<&'a ast::Type>,
    value: &'a ast::Expr,
    state: LetState,
    scope: ScopeId,
    /// Whether `#[allow(unused)]` is on it.
    allowed: bool,
}

/// A port of a module instance, after flattening interfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SignaturePort {
    /// `y`, or `s_valid` for a field of interface port `s`.
    name: Symbol,
    /// As messages name it: `y`, or `s.valid`.
    written: Symbol,
    ty: Ty,
    /// A variable while its domain parameter is being inferred.
    domain: Term,
    /// Whether it is a `reset @D` output, a `bool` that drives `D`'s reset.
    reset: bool,
    /// The Verilog attributes of the port it belongs to.
    attributes: Vec<ir::Attribute>,
}

/// A `clock` or `reset` port of an extern module.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SignatureClock {
    name: Symbol,
    /// Where the port is declared.
    span: Span,
    signal: ClockSignal,
    /// A variable while its domain parameter is being inferred.
    domain: Term,
    output: bool,
}

/// An `inout` port.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SignatureInout {
    name: Symbol,
    ty: Ty,
    attributes: Vec<ir::Attribute>,
}

/// The ports of a module instance, with their types and domains.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    /// The flattened inputs, in declaration order.
    inputs: Vec<SignaturePort>,
    /// The flattened outputs, in declaration order.
    outputs: Vec<SignaturePort>,
    /// An extern module's `clock` and `reset` ports, in declaration order.
    clocks: Vec<SignatureClock>,
    /// The `inout` ports, in declaration order.
    inouts: Vec<SignatureInout>,
    /// The ports as declared, in declaration order.
    ports: Vec<DeclaredPort>,
    /// A pipeline's latency.
    latency: Option<BigInt>,
    /// Whether a port is in the module's default domain.
    takes_default: bool,
}

impl Signature {
    /// The declared outputs, in declaration order.
    fn declared_outputs(&self) -> impl Iterator<Item = &DeclaredPort> {
        self.ports.iter().filter(|port| !port.input)
    }
}

impl Signature {
    /// This signature with each variable replaced by its domain in `inferred`.
    fn resolved(&self, inferred: &[DomainId]) -> Self {
        let resolve = |ports: &[SignaturePort]| {
            ports
                .iter()
                .map(|port| SignaturePort {
                    domain: match port.domain {
                        Term::Var(var) => Term::Domain(inferred[var.0 as usize]),
                        domain => domain,
                    },
                    ..port.clone()
                })
                .collect()
        };
        let clocks = self
            .clocks
            .iter()
            .map(|port| SignatureClock {
                domain: match port.domain {
                    Term::Var(var) => Term::Domain(inferred[var.0 as usize]),
                    domain => domain,
                },
                ..port.clone()
            })
            .collect();
        Self {
            inputs: resolve(&self.inputs),
            outputs: resolve(&self.outputs),
            clocks,
            inouts: self.inouts.clone(),
            ports: self.ports.clone(),
            latency: self.latency.clone(),
            takes_default: self.takes_default,
        }
    }
}

/// An instance in the module being lowered.
struct InstanceSlot {
    /// `None` until its inferred domain parameters are known.
    module: Option<ModuleId>,
    /// The module as messages name it: `Delay::<8, _>` while its domains are pending.
    module_name: Symbol,
    signature: Signature,
    inputs: Vec<NodeId>,
    outputs: Vec<NodeId>,
    /// The instantiating module's `inout` port connected to each of the module's.
    inouts: Vec<Option<usize>>,
    /// The value of each interface port, as the instantiating module sees
    /// it, by declared port.
    interfaces: Vec<Option<InterfaceValue>>,
    name: Option<Symbol>,
    /// The name `#[name]` pins for it, which replaces `name` in the netlist.
    pinned: Option<Symbol>,
    /// The Verilog attributes of the `let` that declares it.
    attributes: Vec<ir::Attribute>,
    span: Span,
    /// The values of the enclosing `for` loops, outermost first.
    iteration: Vec<BigInt>,
}

impl InstanceSlot {
    fn into_instance(self) -> Instance {
        Instance {
            module: self
                .module
                .expect("instances are elaborated once their domains are inferred"),
            inputs: self.inputs,
            outputs: self.outputs,
            inouts: self
                .inouts
                .into_iter()
                .map(|inout| inout.expect("every `inout` port is connected"))
                .collect(),
            pinned: self.pinned.is_some(),
            model: false,
            name: self.pinned.or(self.name),
            span: self.span,
            iteration: self.iteration,
            attributes: self.attributes,
        }
    }
}

/// An instance elaborated once its domain parameters are inferred.
struct PendingInstance<'a> {
    /// Its index in `Lowerer::instances`.
    index: usize,
    key: Symbol,
    item: &'a ast::ModuleItem,
    params: Params,
    variables: Vec<(Open, Var)>,
    /// The callee: `Inv` or `Inv::<_>`.
    site: Span,
    /// The instance's budget, which already counts its generic defaults' steps.
    budget: Budget,
}

/// State shared by the elaboration of every module.
struct Elaborator<'a> {
    /// The modules, and each pipeline as a module with its signature.
    items: HashMap<Symbol, &'a ast::ModuleItem>,
    /// The pipelines, whose bodies their entries in `items` leave out.
    pipelines: HashMap<Symbol, &'a ast::PipelineItem>,
    /// The test modules.
    tests: HashSet<Symbol>,
    /// The modules marked `#[crossing]`.
    crossing: HashSet<Symbol>,
    /// The extern modules, whose entries in `items` have empty bodies.
    externs: HashMap<Symbol, &'a ast::Item>,
    /// The attributes of each module and pipeline item.
    item_attributes: HashMap<Symbol, &'a [ast::Attribute]>,
    domains: Domains,
    constants: Constants<'a>,
    types: TypeItems<'a>,
    functions: Functions<'a>,
    modules: Vec<Module>,
    /// The ports of each module in `modules`.
    signatures: Vec<Signature>,
    /// Each module in `modules` as messages name it: `Delay::<8>`.
    written: Vec<Symbol>,
    /// The name of each module's item in `modules`, where it is declared.
    spans: Vec<Span>,
    /// The clocks and resets each module in `modules` sources, itself or inside its instances.
    sourced: Vec<Vec<Clocking>>,
    /// The data ports of each module in `modules`, flattened, with their spans.
    port_names: Vec<Vec<(Symbol, Span)>>,
    /// What each module's inputs must be where they assert async resets.
    glitches: reset::Glitches,
    ids: HashMap<(Symbol, Params), ModuleId>,
    /// The instances that take their default domain nowhere, each without
    /// one. Such an instance is the same whatever default domain is bound.
    free: HashSet<(Symbol, Params)>,
    /// Whether each module in `modules` takes a default domain that its signature does not give.
    takes_default: Vec<bool>,
    /// Whether each module in `modules` has an error, or an instance that has one.
    broken: Vec<bool>,
    /// The instances whose ports have an error, which are not elaborated again.
    failed: HashSet<(Symbol, Params)>,
    /// The instances that a probe found no error in.
    probed: HashSet<(Symbol, Params)>,
    /// The errors found, in the order found.
    errors: Vec<ElabError>,
    /// Whether anything reads each declaration and assignment checked.
    usage: Usage,
    /// What naming each module in `modules` needs.
    naming: Vec<Naming>,
    /// How many instances have started elaborating.
    started: u32,
    /// The name a target's `name` or `--top-name` gives the top module.
    top_name: Option<TopName>,
    /// The instances being elaborated, outermost first.
    active: Vec<(Symbol, Params)>,
    /// The enums that node labels name, and each one's id by type.
    enums: Vec<ir::Enum>,
    enum_ids: HashMap<Ty, EnumId>,
    program: &'a Program,
    resolver: &'a Resolver,
}

struct Lowerer<'a, 'd> {
    elaborator: &'d mut Elaborator<'a>,
    /// The file that declares the module.
    file: FileId,
    /// The default domain. `default_domain` reads it.
    domain: DomainId,
    /// Whether anything in the module is in its default domain.
    takes_default: Cell<bool>,
    /// Whether the module is marked `#[crossing]`.
    crossing: bool,
    /// Whether this is no module but a function checked without a call.
    uncalled: bool,
    /// Whether the module is a test module.
    test: bool,
    params: Params,
    /// The instance as messages name it: `Delay::<8>`.
    written: Symbol,
    module: ModuleNames<'a>,
    nodes: Vec<Node>,
    /// The names of each scope in `module`, by `ScopeId`.
    scopes: Vec<Scope>,
    /// The scope being lowered.
    current: ScopeId,
    outputs: Vec<OutputSlot>,
    /// The value-less `let`s, and the instance inputs that interface fields drive.
    let_slots: Vec<Signal>,
    /// The wires of `let`s annotated `T @ D`, which are in `D`.
    domain_pins: HashMap<NodeId, domain::Pin>,
    /// The names `#[name]` pins.
    pins: naming::Pins,
    /// For each register whose `.next` is read outside the block that
    /// assigns it, a wire carrying its final next value.
    next_wires: HashMap<NodeId, Value>,
    /// For each register whose `.next` is driven one part at a time, each
    /// part's wire and where it is driven.
    next_parts: HashMap<NodeId, Vec<(NodeId, Option<Span>)>>,
    /// The module's interface ports.
    interfaces: Vec<InterfaceValue>,
    /// The module's `inout` ports: each one's type, and where it is connected.
    inouts: Vec<(Ty, Option<Span>)>,
    /// Each name assigned element by element, with every scope enclosing such an assignment.
    element_targets: HashSet<(Symbol, ScopeId)>,
    assigned_next: HashMap<NodeId, Span>,
    /// The argument of each register's `#[reset]`, by the register's node.
    reset_arguments: HashMap<NodeId, Span>,
    lets: Vec<PendingLet<'a>>,
    let_stack: Vec<usize>,
    /// The module's destructuring `let`s.
    destructured: Vec<Destructured<'a>>,
    comb: Option<Comb>,
    constants: Vec<Bits>,
    memories: Vec<MemorySlot>,
    instances: Vec<InstanceSlot>,
    /// `let name = Module(...)` connections, lowered when the connect pass starts.
    connections: Vec<(usize, &'a [ast::Argument], Span, ScopeId)>,
    /// Named instances whose arguments are inferred from their inputs.
    deferred: Vec<DeferredInstance<'a>>,
    /// Values lowered to bind generic arguments, by expression, kept until
    /// the call, literal or instance they belong to is lowered.
    inferred: Vec<(*const ast::Expr, Value)>,
    /// `inferred` for interface values.
    inferred_interfaces: Vec<(*const ast::Expr, InterfaceValue)>,
    pending: Vec<PendingInstance<'a>>,
    /// The domain parameters of `pending`, as `Var(index)`.
    variables: Vec<Variable>,
    /// The steps and call depth left, shared with the instance's signature.
    budget: Budget,
    /// The innermost `for` being expanded or unrolled.
    loop_span: Option<Span>,
    /// The locals outside `comb` blocks, innermost last: the names `match`
    /// arms bind, a function's parameters, and the `let`s of function bodies
    /// and value blocks. Inside a `comb` block, locals are in its scopes.
    locals: Vec<(Symbol, Local)>,
    /// The function whose body is being lowered, which sees none of the module's names.
    function: Option<Called>,
    /// Where the code being lowered runs: each condition or arm test with
    /// the value it must hold, outermost first.
    path: Vec<(NodeId, bool)>,
    /// The conditions, tests and guards of every `if` and `match`.
    decisions: Vec<Decision>,
    assertions: Vec<ir::Assertion>,
    /// The pipeline whose body is being lowered.
    pipeline: Option<Pipeline>,
    /// While facts are recorded, the values recorded once the instance is
    /// lowered: each field read, by its field's span, and each block local,
    /// by its name's span.
    read_values: Vec<(Span, Value)>,
    /// While facts are recorded, each block local declared without a value,
    /// by its name's span, and its type.
    slot_types: Vec<(Span, Ty)>,
    /// Whether the instance has an error.
    failed: bool,
    /// The unknown names reported in the instance.
    unknown: HashSet<Symbol>,
    /// The signals a statement with an error assigns, by name, which are not
    /// checked for drivers.
    undriven: HashSet<Symbol>,
    /// Whether the part of the body being lowered has looked up a failed name.
    touched: Cell<bool>,
    /// The `let`s of the `comb` block or pipeline body being lowered, each
    /// with whether a later expression reads it.
    local_lets: Vec<(ast::Ident, Cell<bool>)>,
    /// The name being assigned while a `comb` block stores into part of
    /// it, which reading the rest of it doesn't count as a read of.
    store_root: Option<Span>,
}

impl<'a, 'd> Lowerer<'a, 'd> {
    fn new(
        elaborator: &'d mut Elaborator<'a>,
        key: &Symbol,
        domain: DomainId,
        params: Params,
        written: Symbol,
        module: ModuleNames<'a>,
        budget: Budget,
    ) -> Self {
        let file = elaborator.file_of(key);
        let crossing = elaborator.crossing.contains(key);
        let test = elaborator.tests.contains(key);
        Self {
            elaborator,
            file,
            domain,
            takes_default: Cell::new(false),
            crossing,
            uncalled: false,
            test,
            params,
            written,
            module,
            nodes: Vec::new(),
            scopes: vec![Scope::default()],
            current: BODY,
            outputs: Vec::new(),
            let_slots: Vec::new(),
            domain_pins: HashMap::new(),
            pins: naming::Pins::default(),
            next_wires: HashMap::new(),
            next_parts: HashMap::new(),
            interfaces: Vec::new(),
            inouts: Vec::new(),
            element_targets: HashSet::new(),
            assigned_next: HashMap::new(),
            reset_arguments: HashMap::new(),
            lets: Vec::new(),
            let_stack: Vec::new(),
            destructured: Vec::new(),
            comb: None,
            constants: Vec::new(),
            memories: Vec::new(),
            instances: Vec::new(),
            connections: Vec::new(),
            deferred: Vec::new(),
            inferred: Vec::new(),
            inferred_interfaces: Vec::new(),
            pending: Vec::new(),
            variables: Vec::new(),
            budget,
            loop_span: None,
            path: Vec::new(),
            decisions: Vec::new(),
            assertions: Vec::new(),
            locals: Vec::new(),
            function: None,
            pipeline: None,
            read_values: Vec::new(),
            slot_types: Vec::new(),
            failed: false,
            unknown: HashSet::new(),
            undriven: HashSet::new(),
            touched: Cell::new(false),
            local_lets: Vec::new(),
            store_root: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Value {
    node: NodeId,
    ty: Ty,
}

/// Elaborates the program's top module and every module it instantiates.
/// Adds the key of each item it instantiates or calls to `reached`, and
/// what it finds read to `usage`.
pub fn lower_design(
    program: &Program,
    resolver: &Resolver,
    top: Option<&TopRequest>,
    name: Option<&TopName>,
    reached: &mut HashSet<Symbol>,
    usage: &mut Usage,
) -> Result<Design, Vec<ElabError>> {
    let choice = Choice::Top(top, name);
    let lowered = Types::scope(|| rendered(elaborate(program, resolver, choice, reached, usage)));
    lowered.map(|elaborated| elaborated.expect("a top module gives a design").0)
}

/// Elaborates test module `test` as the top module, with its settings.
/// Adds the key of each item it instantiates or calls to `reached`, and
/// what it finds read to `usage`.
pub fn lower_test(
    program: &Program,
    resolver: &Resolver,
    test: ItemId,
    reached: &mut HashSet<Symbol>,
    usage: &mut Usage,
) -> Result<(Design, TestSettings), Vec<ElabError>> {
    let choice = Choice::Test(test);
    let lowered = Types::scope(|| rendered(elaborate(program, resolver, choice, reached, usage)));
    lowered.map(|elaborated| elaborated.expect("a test gives a design"))
}

/// Elaborates, as top modules, the modules, pipelines and extern modules of
/// the spool's own files whose keys are not in `reached` and whose generic
/// parameters all have defaults, then checks such functions. Returns the
/// errors found, and adds what it finds read to `usage`.
pub fn check_unreached(
    program: &Program,
    resolver: &Resolver,
    reached: &HashSet<Symbol>,
    usage: &mut Usage,
) -> Vec<ElabError> {
    let mut more = reached.clone();
    let choice = Choice::Unreached(reached);
    let checked = Types::scope(|| rendered(elaborate(program, resolver, choice, &mut more, usage)));
    checked.err().unwrap_or_default()
}

/// `result`, with each error's message written while its types exist.
fn rendered<T>(result: Result<T, Vec<ElabError>>) -> Result<T, Vec<ElabError>> {
    result.map_err(|errors| errors.into_iter().map(ElabError::rendered).collect())
}

/// The value of `result`, or `None` after adding its error to `errors`.
fn note<T>(errors: &mut Vec<ElabError>, result: ElabResult<T>) -> Option<T> {
    result.map_err(|failure| errors.push(failure)).ok()
}

/// The program's test modules, each with its path from the root package:
/// package by package, the root package first, then in declaration order.
pub fn test_modules(program: &Program, resolver: &Resolver) -> Vec<(ItemId, Symbol)> {
    resolver
        .spool_items()
        .filter(|(_, info)| {
            let (file, index) = info.declared();
            is_test(&program.files[file.0 as usize].ast.items[index])
        })
        .map(|(id, info)| (id, info.key.clone()))
        .collect()
}

/// Whether the program has a module that is not a test module, outside
/// the standard library.
pub fn has_module(program: &Program) -> bool {
    let std = Symbol::from("std");
    program.files.iter().any(|file| {
        file.package.first() != Some(&std)
            && file
                .ast
                .items
                .iter()
                .any(|item| matches!(item.kind, ast::ItemKind::Module(_)) && !is_test(item))
    })
}

fn is_test(item: &ast::Item) -> bool {
    has_attribute(item, "test")
}

/// Which modules `elaborate` makes top modules.
#[derive(Clone, Copy)]
enum Choice<'r> {
    /// The one a target's `top` names, else the one `#[top]` marks, else
    /// the only one. It takes the name a target's `name` or `--top-name`
    /// gives, if given.
    Top(Option<&'r TopRequest>, Option<&'r TopName>),
    Test(ItemId),
    /// Each module, pipeline and extern module of the spool's own files
    /// whose key is not in the set and whose generic parameters all have
    /// defaults, and a check of each such function. It gives no design.
    Unreached(&'r HashSet<Symbol>),
}

/// An item of the program, with the file that declares it and its key.
struct Declared<'a> {
    file: FileId,
    item: &'a ast::Item,
    key: &'a Symbol,
}

/// Elaborates the chosen top modules, and adds the key of each item it
/// instantiates or calls to `reached`. Returns the design and, for a test, its
/// settings, or every error found.
fn elaborate(
    program: &Program,
    resolver: &Resolver,
    choice: Choice,
    reached: &mut HashSet<Symbol>,
    usage: &mut Usage,
) -> Result<Option<(Design, TestSettings)>, Vec<ElabError>> {
    let mut errors = Vec::new();
    let declared: Vec<Declared> = resolver
        .declared_items()
        .map(|(_, info)| {
            let (file, index) = info.declared();
            Declared {
                file,
                item: &program.files[file.0 as usize].ast.items[index],
                key: &info.key,
            }
        })
        .collect();

    let pipelines: Vec<(&Declared, &ast::PipelineItem)> = declared
        .iter()
        .filter_map(|declared| match &declared.item.kind {
            ast::ItemKind::Pipeline(pipeline) => Some((declared, pipeline)),
            _ => None,
        })
        .collect();
    let pipeline_modules: Vec<ast::ModuleItem> = pipelines
        .iter()
        .map(|(_, pipeline)| pipeline_module(pipeline))
        .collect();

    // An extern module is a module without a body.
    let extern_modules: Vec<(&Declared, ast::ModuleItem)> = declared
        .iter()
        .filter_map(|declared| match &declared.item.kind {
            ast::ItemKind::ExternModule(signature) => Some((
                declared,
                ast::ModuleItem {
                    signature: signature.clone(),
                    body: ast::Block {
                        statements: Vec::new(),
                        tail: None,
                        span: signature.name.span,
                    },
                },
            )),
            _ => None,
        })
        .collect();

    let mut items: HashMap<Symbol, &ast::ModuleItem> = HashMap::new();
    let mut pipeline_items = HashMap::new();
    let mut crossing = HashSet::new();
    let mut tests = HashSet::new();
    let mut externs = HashMap::new();
    let mut item_attributes: HashMap<Symbol, &[ast::Attribute]> = HashMap::new();

    for declared in &declared {
        let item = declared.item;
        let ast::ItemKind::Module(module) = &item.kind else {
            continue;
        };
        // `#[test]`'s and `#[formal]`'s arguments are checked once the file's
        // constants are known.
        for attribute in &item.attributes {
            let Some(name) = note(&mut errors, attribute_name(attribute)) else {
                continue;
            };
            if !matches!(name.value.as_str(), "test" | "formal" | "verilog") {
                let attribute = std::slice::from_ref(attribute);
                note(
                    &mut errors,
                    check_attributes(attribute, &["top", "crossing"], &[]),
                );
            }
        }
        note(&mut errors, check_unique(&item.attributes));
        item_attributes.insert(declared.key.clone(), &item.attributes);
        for (port, _) in declared_ports(&module.signature) {
            note(
                &mut errors,
                extern_module::check_names(&port.attributes, &["name", "allow", "verilog"]),
            );
            note(&mut errors, allows_unused(&port.attributes));
        }
        let name = &module.signature.name;
        if is_test(item) {
            note(&mut errors, check_test(item, module));
            tests.insert(declared.key.clone());
        }
        note(&mut errors, check_reserved(name));
        items.insert(declared.key.clone(), module);
        if has_attribute(item, "crossing") {
            crossing.insert(declared.key.clone());
        }
    }
    for ((declared, pipeline), module) in pipelines.iter().zip(&pipeline_modules) {
        note(
            &mut errors,
            check_names(&declared.item.attributes, &["verilog"]),
        );
        item_attributes.insert(declared.key.clone(), &declared.item.attributes);
        note(&mut errors, check_reserved(&pipeline.name));
        items.insert(declared.key.clone(), module);
        pipeline_items.insert(declared.key.clone(), *pipeline);
    }
    for (declared, module) in &extern_modules {
        let attributes = extern_module::check_extern_attributes(declared.item, &module.signature);
        note(&mut errors, attributes);
        note(&mut errors, check_reserved(&module.signature.name));
        items.insert(declared.key.clone(), module);
        externs.insert(declared.key.clone(), declared.item);
    }

    let mut domains = Domains::default();
    // `std::Sys` comes first, so it is `SYS`.
    let mut domain_items: Vec<(&Declared, &ast::DomainItem)> = declared
        .iter()
        .filter_map(|declared| match &declared.item.kind {
            ast::ItemKind::Domain(domain) => Some((declared, domain)),
            _ => None,
        })
        .collect();
    domain_items.sort_by_key(|(declared, _)| declared.key.as_str() != domain::SYS_KEY);
    for (declared, domain) in domain_items {
        note(&mut errors, check_reserved(&domain.name));
        note(
            &mut errors,
            check_attributes(&declared.item.attributes, &[], &[]),
        );
        note(&mut errors, domains.declare(declared.key, domain));
    }

    let mut constants = Constants::default();
    let mut types = TypeItems::default();
    for declared in &declared {
        let item = declared.item;
        if !matches!(
            item.kind,
            ast::ItemKind::Struct(_)
                | ast::ItemKind::Enum(_)
                | ast::ItemKind::TypeAlias(_)
                | ast::ItemKind::Interface(_)
        ) {
            continue;
        }
        if let ast::ItemKind::Interface(definition) = &item.kind {
            for field in &definition.ports {
                note(&mut errors, check_attributes(&field.attributes, &[], &[]));
            }
        }
        // An enum's `#[encoding]` is checked by `insert_enum`.
        for attribute in &item.attributes {
            let encoding = matches!(item.kind, ast::ItemKind::Enum(_))
                && attribute
                    .path
                    .as_single()
                    .is_some_and(|name| name.value.as_str() == "encoding");
            if !encoding {
                let attribute = std::slice::from_ref(attribute);
                note(&mut errors, check_attributes(attribute, &[], &[]));
            }
        }
        note(&mut errors, check_unique(&item.attributes));
        let key = declared.key;
        match &item.kind {
            ast::ItemKind::Struct(definition) => types.insert_struct(key, definition),
            ast::ItemKind::Enum(definition) => {
                note(
                    &mut errors,
                    types.insert_enum(key, definition, &item.attributes),
                );
            }
            ast::ItemKind::TypeAlias(alias) => types.insert_alias(key, alias),
            ast::ItemKind::Interface(definition) => types.insert_interface(key, definition),
            _ => unreachable!("only structs, enums, aliases and interfaces are collected"),
        }
    }

    let mut functions = Functions::default();
    for declared in &declared {
        let ast::ItemKind::Function(function) = &declared.item.kind else {
            continue;
        };
        note(
            &mut errors,
            check_attributes(&declared.item.attributes, &[], &[]),
        );
        note(&mut errors, check_parameters(function));
        functions.insert(declared.key.clone(), function);
    }

    for declared in &declared {
        let ast::ItemKind::Const(constant) = &declared.item.kind else {
            continue;
        };
        note(
            &mut errors,
            check_attributes(&declared.item.attributes, &[], &[]),
        );
        constants.insert_key(declared.key.clone(), constant);
    }

    // The file's constants have a budget of their own. Running out of it
    // names the top module.
    let top = match choice {
        Choice::Top(request, _) => select_top(program, resolver, request),
        Choice::Test(test) => Ok(Some(test)),
        Choice::Unreached(_) => Ok(None),
    };
    let owner = match &top {
        Ok(Some(top)) => resolver.item(*top).name.clone(),
        _ => declared
            .iter()
            .find_map(|declared| match &declared.item.kind {
                ast::ItemKind::Module(module) => Some(module.signature.name.value.clone()),
                _ => None,
            })
            .expect("compile rejects programs without modules"),
    };
    let budget = Budget::default();
    let names = Names {
        params: &NO_PARAMS,
        domains: &domains,
        constants: &constants,
        resolver,
        file: FileId(0),
        types: &types,
        functions: &functions,
        module: None,
        scope: BODY,
        comb: None,
        locals: &[],
        block: None,
        budget: &budget,
        owner: &owner,
    };
    constants.evaluate_all(names, &mut errors);

    // The functions that neither the constants nor what is in `reached` calls.
    let uncalled = match choice {
        Choice::Unreached(reached) => {
            let mut called = functions.called();
            called.extend(reached.iter().cloned());
            uncalled(program, resolver, &called)
        }
        Choice::Top(..) | Choice::Test(_) => Vec::new(),
    };

    // The types of the spool's own files that nothing uses are checked too.
    if let Choice::Unreached(_) = choice {
        for (_, info) in resolver.spool_items() {
            let Err(failure) = types.check_plain(&info.key, names) else {
                continue;
            };
            let found =
                |other: &ElabError| other.span == failure.span && other.kind == failure.kind;
            if failure.kind != ElabErrorKind::Reported && !errors.iter().any(found) {
                errors.push(failure);
            }
        }
    }

    let mut periods = Vec::new();
    for declared in &declared {
        let ast::ItemKind::Domain(domain) = &declared.item.kind else {
            continue;
        };
        let names = Names {
            file: declared.file,
            ..names
        };
        if let Some(Some(period)) = note(&mut errors, domain::period(domain, names)) {
            periods.push((declared.key, period));
        }
    }

    for declared in &declared {
        let signature = match &declared.item.kind {
            ast::ItemKind::Module(module) => &module.signature,
            ast::ItemKind::ExternModule(signature) => signature,
            _ => continue,
        };
        check_directions(signature, &mut errors);
    }

    for declared in &declared {
        let item = declared.item;
        let generics = match &item.kind {
            ast::ItemKind::Module(module) => &module.signature.generics,
            ast::ItemKind::ExternModule(signature) => &signature.generics,
            ast::ItemKind::Pipeline(pipeline) => &pipeline.generics,
            ast::ItemKind::Struct(definition) => &definition.generics,
            ast::ItemKind::Enum(definition) => &definition.generics,
            ast::ItemKind::TypeAlias(alias) => &alias.generics,
            ast::ItemKind::Function(function) => &function.generics,
            ast::ItemKind::Interface(definition) => &definition.generics,
            _ => continue,
        };
        if !matches!(
            item.kind,
            ast::ItemKind::Module(_)
                | ast::ItemKind::ExternModule(_)
                | ast::ItemKind::Pipeline(_)
                | ast::ItemKind::Interface(_)
        ) {
            note(&mut errors, check_no_domains(generics));
        }
        let mut seen: HashMap<&Symbol, Span> = HashMap::new();
        for generic in generics {
            let name = generic.name();
            note(&mut errors, check_item_name(name, resolver, declared.file));
            note(&mut errors, check_reserved(name));
            if let Some(first) = seen.insert(&name.value, name.span) {
                errors.push(duplicate(&name.value, first, name.span));
            }
        }
        let parameters = match &item.kind {
            ast::ItemKind::Function(function) => function.parameters.as_slice(),
            ast::ItemKind::Pipeline(pipeline) => pipeline.parameters.as_slice(),
            _ => &[],
        };
        for param in parameters {
            if let Some(&generic) = seen.get(&param.name.value) {
                errors.push(duplicate(&param.name.value, generic, param.name.span));
            }
        }
    }

    // Every test's and `#[formal]`'s settings are checked, whichever module
    // is the top.
    let mut settings = None;
    let mut reset_cycles = 1;
    let top_key = match &top {
        Ok(Some(top)) => Some(&resolver.item(*top).key),
        _ => None,
    };
    for declared in &declared {
        let item = declared.item;
        let ast::ItemKind::Module(_) = &item.kind else {
            continue;
        };
        let names = Names {
            file: declared.file,
            ..names
        };
        if let Some(attribute) = find_attribute(item, "test")
            && let Some(evaluated) = note(&mut errors, assertion::test_settings(attribute, names))
            && matches!(choice, Choice::Test(test) if resolver.item(test).key == *declared.key)
        {
            settings = Some(evaluated);
        }
        if let Some(attribute) = find_attribute(item, "formal")
            && let Some(evaluated) = note(
                &mut errors,
                assertion::formal_reset_cycles(attribute, names),
            )
            && top_key == Some(declared.key)
        {
            reset_cycles = evaluated;
        }
    }

    let top = match top {
        Ok(top) => top,
        Err(failure) => {
            errors.push(failure);
            return Err(errors);
        }
    };
    let settings = settings.unwrap_or(TestSettings {
        cycles: 0,
        reset_cycles: 0,
    });
    for (key, period) in periods {
        domains.set_period(key, period);
    }
    let mut elaborator = Elaborator {
        items,
        pipelines: pipeline_items,
        tests,
        crossing,
        externs,
        item_attributes,
        domains,
        constants,
        types,
        functions,
        modules: Vec::new(),
        signatures: Vec::new(),
        written: Vec::new(),
        spans: Vec::new(),
        sourced: Vec::new(),
        port_names: Vec::new(),
        glitches: reset::Glitches::default(),
        ids: HashMap::new(),
        free: HashSet::new(),
        takes_default: Vec::new(),
        naming: Vec::new(),
        started: 0,
        top_name: match choice {
            Choice::Top(_, name) => name.cloned(),
            Choice::Test(_) | Choice::Unreached(_) => None,
        },
        active: Vec::new(),
        enums: Vec::new(),
        enum_ids: HashMap::new(),
        broken: Vec::new(),
        failed: HashSet::new(),
        probed: HashSet::new(),
        errors: Vec::new(),
        usage: std::mem::take(usage),
        program,
        resolver,
    };

    let request = match choice {
        Choice::Top(request, _) => request,
        Choice::Test(_) | Choice::Unreached(_) => None,
    };
    let roots: Vec<Symbol> = match choice {
        Choice::Top(..) | Choice::Test(_) => {
            let top = top.expect("compile rejects programs without a module to be the top");
            vec![resolver.item(top).key.clone()]
        }
        Choice::Unreached(reached) => unreached(program, resolver, reached),
    };
    // Checked on its own, a module that names no default domain and that
    // the source instantiates is in a guessed domain, so it comes last and
    // is only probed.
    let guessed: Vec<bool> = match choice {
        Choice::Top(..) | Choice::Test(_) => vec![false; roots.len()],
        Choice::Unreached(_) => {
            let instantiated = instantiated::instantiated(program, resolver);
            let guessed = |key: &Symbol| {
                let item = elaborator.items.get(key).expect("a root is a module");
                item.signature.domain.is_none() && instantiated.contains(key)
            };
            roots.iter().map(guessed).collect()
        }
    };
    let own = roots.iter().zip(&guessed).filter(|(_, guessed)| !**guessed);
    let used = roots.iter().zip(&guessed).filter(|(_, guessed)| **guessed);
    let mut top = None;
    let mut placed: Option<HashSet<Symbol>> = None;
    for (key, &probe) in own.chain(used) {
        // What reads the signals of a module that one of `own` instantiated
        // is known from there, and a probe doesn't find it.
        let placed = probe && {
            let placed = placed.get_or_insert_with(|| {
                let instances = elaborator.instances();
                instances.map(|(item, _)| item.clone()).collect()
            });
            placed.contains(key)
        };
        let usage = placed.then(|| std::mem::take(&mut elaborator.usage));
        let item = *elaborator.items.get(key).expect("a top is a module");
        match elaborator.instantiate_top(key, item, request, probe) {
            Ok(id) => top = id.or(top),
            Err(failure) if failure.kind == ElabErrorKind::Reported => {}
            Err(failure) => elaborator.errors.push(failure),
        }
        if let Some(usage) = usage {
            elaborator.usage = usage;
        }
    }
    for key in uncalled {
        // Without generic parameters, every call lowers the same body.
        let function = elaborator.functions.get(&key).expect("a function's key");
        if !function.generics.is_empty() || !elaborator.functions.is_called(&key) {
            elaborator.check_function(&key);
        }
    }
    reached.extend(elaborator.instances().map(|(key, _)| key.clone()));
    reached.extend(elaborator.functions.called());
    *usage = std::mem::take(&mut elaborator.usage);

    if let (Choice::Top(..) | Choice::Test(_), Some(top)) = (choice, top)
        && elaborator.errors.is_empty()
    {
        let checked = elaborator.name_modules(top);
        note(&mut elaborator.errors, checked);
    }
    errors.append(&mut elaborator.errors);
    if !errors.is_empty() {
        return Err(errors);
    }
    let (Choice::Top(..) | Choice::Test(_), Some(top)) = (choice, top) else {
        return Ok(None);
    };
    debug_assert!(!elaborator.broken.iter().any(|&broken| broken));
    let design = Design {
        modules: elaborator.modules,
        domains: elaborator.domains.list,
        top,
        reset_cycles,
        enums: elaborator.enums,
    };
    Ok(Some((design, settings)))
}

/// The keys of the modules, pipelines and extern modules of the spool's
/// own files that are not in `reached` and whose generic parameters all
/// have defaults, in declaration order. Test modules are left out.
fn unreached(program: &Program, resolver: &Resolver, reached: &HashSet<Symbol>) -> Vec<Symbol> {
    resolver
        .spool_items()
        .filter(|(_, info)| !reached.contains(&info.key))
        .filter(|(_, info)| {
            let (file, index) = info.declared();
            let item = &program.files[file.0 as usize].ast.items[index];
            let generics = match &item.kind {
                ast::ItemKind::Module(module) if !is_test(item) => &module.signature.generics,
                ast::ItemKind::ExternModule(signature) => &signature.generics,
                ast::ItemKind::Pipeline(pipeline) => &pipeline.generics,
                _ => return false,
            };
            all_defaults(generics)
        })
        .map(|(_, info)| info.key.clone())
        .collect()
}

/// The keys of the functions of the spool's own files that are not in
/// `called` and whose generic parameters all have defaults, in declaration
/// order.
fn uncalled(program: &Program, resolver: &Resolver, called: &HashSet<Symbol>) -> Vec<Symbol> {
    resolver
        .spool_items()
        .filter(|(_, info)| !called.contains(&info.key))
        .filter(|(_, info)| {
            let (file, index) = info.declared();
            let item = &program.files[file.0 as usize].ast.items[index];
            matches!(&item.kind, ast::ItemKind::Function(function) if all_defaults(&function.generics))
        })
        .map(|(_, info)| info.key.clone())
        .collect()
}

/// Whether each of `generics` has a default, which a domain parameter never has.
fn all_defaults(generics: &[ast::GenericParam]) -> bool {
    generics.iter().all(|generic| match &generic.kind {
        ast::GenericParamKind::Type { default, .. } => default.is_some(),
        ast::GenericParamKind::Const { default, .. } => default.is_some(),
        ast::GenericParamKind::Domain { .. } => false,
    })
}

/// `InvalidTest` for a test module with ports or marked `#[top]` or `#[formal]`.
fn check_test(item: &ast::Item, module: &ast::ModuleItem) -> ElabResult<()> {
    let signature = &module.signature;
    if let Some(port) = signature.inputs.iter().chain(&signature.outputs).next() {
        return Err(error(
            ElabErrorKind::InvalidTest(TestProblem::Ports),
            port.name.span,
        ));
    }
    if let Some(top) = find_attribute(item, "top") {
        return Err(error(
            ElabErrorKind::InvalidTest(TestProblem::Top),
            top.span,
        ));
    }
    match find_attribute(item, "formal") {
        Some(formal) => Err(error(
            ElabErrorKind::InvalidTest(TestProblem::Formal),
            formal.span,
        )),
        None => Ok(()),
    }
}

/// The top module: the one `request` names, else the single module marked
/// `#[top]`, else the program's only module. Test modules are never the
/// top. `None` if the program has only test modules.
fn select_top(
    program: &Program,
    resolver: &Resolver,
    request: Option<&TopRequest>,
) -> ElabResult<Option<ItemId>> {
    let item = |id: ItemId| {
        let (file, index) = resolver.item(id).declared();
        &program.files[file.0 as usize].ast.items[index]
    };
    let module_name = |id: ItemId| match &item(id).kind {
        ast::ItemKind::Module(module) => Some(module.signature.name.span),
        _ => None,
    };

    if let Some(request) = request {
        let (name, packages) = request.path.split_last().expect("a path has a segment");
        let root = resolver.package(&[]).expect("the root package");
        let candidates: Vec<ItemId> = match (packages, resolver.declared(root, name)) {
            ([], Some(id)) => vec![id],
            // Test modules count only when no other module has the name.
            ([], None) => {
                let named: Vec<ItemId> = resolver
                    .spool_items()
                    .filter(|(id, info)| info.name == *name && module_name(*id).is_some())
                    .map(|(id, _)| id)
                    .collect();
                let eligible: Vec<ItemId> = named
                    .iter()
                    .copied()
                    .filter(|&id| !is_test(item(id)))
                    .collect();
                match eligible.is_empty() {
                    true => named,
                    false => eligible,
                }
            }
            (packages, _) => {
                let mut package = root;
                for (index, segment) in packages.iter().enumerate() {
                    package = match resolver.package(&packages[..=index]) {
                        Some(child) => child,
                        None => {
                            // Past an item, the next segment is the unknown one.
                            let missing = match resolver.declared(package, segment) {
                                Some(_) => &request.path[index + 1],
                                None => segment,
                            };
                            let kind = ElabErrorKind::UnknownName(missing.clone());
                            return Err(error(kind, request.span));
                        }
                    };
                }
                resolver.declared(package, name).into_iter().collect()
            }
        };
        let unknown = || error(ElabErrorKind::UnknownName(name.clone()), request.span);
        return match candidates.as_slice() {
            [] => Err(unknown()),
            [id] => match module_name(*id) {
                None => Err(unknown()
                    .with_label(resolver.item(*id).at.2, format!("`{name}` is not a module"))),
                Some(_) if is_test(item(*id)) => Err(error(
                    ElabErrorKind::InvalidTest(TestProblem::Top),
                    request.span,
                )),
                Some(_) => Ok(Some(*id)),
            },
            ids => {
                let example = resolver.item(candidates[0]).key.clone();
                let kind = ElabErrorKind::AmbiguousTop(Some(example));
                let mut ambiguous = error(kind, request.span);
                for &id in ids {
                    let span = module_name(id).expect("a candidate is a module");
                    ambiguous = ambiguous.with_label(span, "a candidate");
                }
                Err(ambiguous)
            }
        };
    }

    let modules = || {
        resolver
            .spool_items()
            .map(|(id, _)| id)
            .filter(|&id| module_name(id).is_some() && !is_test(item(id)))
    };
    let marked: Vec<ItemId> = modules()
        .filter(|&id| has_attribute(item(id), "top"))
        .collect();
    let candidates = if marked.is_empty() {
        modules().collect()
    } else {
        marked
    };

    match candidates.as_slice() {
        [top] => Ok(Some(*top)),
        [] => Ok(None),
        [first, rest @ ..] => {
            let span = |id: ItemId| module_name(id).expect("a candidate is a module");
            let mut ambiguous = error(ElabErrorKind::AmbiguousTop(None), span(*first));
            for &other in rest {
                ambiguous = ambiguous.with_label(span(other), "also a candidate");
            }
            Err(ambiguous)
        }
    }
}

/// `DuplicateName` if `name` is also the name of an item of `file`, of a
/// name it imports with `use p;` or `use p as n;`, or `Sys`.
fn check_item_name(name: &ast::Ident, resolver: &Resolver, file: FileId) -> ElabResult<()> {
    check_built_in(name)?;
    match resolver.file_name(file, &name.value) {
        Some(Some(first)) => Err(duplicate(&name.value, first, name.span)),
        Some(None) => Err(crate::resolve::named_sys(name)),
        None => Ok(()),
    }
}

/// `DuplicateName` at whichever of `a` and `b` comes later, with the earlier labelled.
pub(crate) fn duplicate(name: &Symbol, a: Span, b: Span) -> ElabError {
    let (first, second) = if a.start <= b.start { (a, b) } else { (b, a) };
    error(ElabErrorKind::DuplicateName(name.clone()), second)
        .with_label(first, "first defined here")
}

fn has_attribute(item: &ast::Item, name: &str) -> bool {
    find_attribute(item, name).is_some()
}

/// The attribute of `item` named `name`, if it has one.
fn find_attribute<'i>(item: &'i ast::Item, name: &str) -> Option<&'i ast::Attribute> {
    item.attributes.iter().find(|attribute| {
        attribute
            .path
            .as_single()
            .is_some_and(|path| path.value.as_str() == name)
    })
}

/// The built-in type names, which are names of every file.
const BUILT_IN_TYPES: [&str; 9] = [
    "bool", "u", "s", "Index", "uint", "int", "str", "clock", "reset",
];

/// `ReservedName` if the declared `name` is a reserved name.
fn check_reserved_word(name: &ast::Ident) -> ElabResult<()> {
    check_reserved_text(&name.value, name.span)
}

/// `ReservedName` at `span` if `name`, declared or given by `#[name]`, is a
/// reserved name.
fn check_reserved_text(name: &Symbol, span: Span) -> ElabResult<()> {
    match crate::spool::RESERVED_NAMES.contains(&name.as_str()) {
        true => Err(error(ElabErrorKind::ReservedName(name.clone()), span)),
        false => Ok(()),
    }
}

/// `DuplicateName` if item or generic parameter `name` is a built-in
/// type's name, and `ReservedName` if it is a reserved word.
pub(crate) fn check_built_in(name: &ast::Ident) -> ElabResult<()> {
    check_reserved_word(name)?;
    if !BUILT_IN_TYPES.contains(&name.value.as_str()) {
        return Ok(());
    }
    Err(
        error(ElabErrorKind::DuplicateName(name.value.clone()), name.span)
            .with_label(name.span, format!("`{}` is a built-in type", name.value)),
    )
}

/// `ReservedName` for a module, domain or generic parameter name that
/// contains `__` or ends in `_`, the forms generated Verilog names use.
fn check_reserved(name: &ast::Ident) -> ElabResult<()> {
    let text = name.value.as_str();
    match text.contains("__") || text.ends_with('_') {
        true => Err(error(
            ElabErrorKind::ReservedName(name.value.clone()),
            name.span,
        )),
        false => Ok(()),
    }
}

/// Rejects attributes that aren't defined where they are written.
/// `implemented` take no arguments, and `pending` are defined but not
/// implemented yet.
fn check_attributes(
    attributes: &[ast::Attribute],
    implemented: &[&str],
    pending: &[(&str, &'static str)],
) -> ElabResult<()> {
    for attribute in attributes {
        let name = attribute_name(attribute)?;
        if implemented.contains(&name.value.as_str()) {
            if attribute.arguments.is_some() {
                return Err(error(
                    ElabErrorKind::UnexpectedArguments(name.value.clone()),
                    attribute.span,
                ));
            }
        } else if let Some(&(_, feature)) = pending
            .iter()
            .find(|(pending, _)| *pending == name.value.as_str())
        {
            return Err(unsupported(feature, attribute.span));
        } else {
            return Err(unknown_attribute(name, name.span));
        }
    }
    check_unique(attributes)
}

/// Each attribute, and what it is defined on.
const ATTRIBUTES: [(&str, &str); 15] = [
    ("top", "a module"),
    ("test", "a module without ports"),
    ("formal", "a module"),
    ("crossing", "a module"),
    (
        "encoding",
        "an enum with no tag type, no discriminants and no payloads",
    ),
    (
        "name",
        "an extern module, a port of a module or an extern module, and a `let`, `reg` or `mem` \
         statement of a module body",
    ),
    ("params", "an extern module"),
    ("sim", "an extern module"),
    (
        "allow",
        "a port of a module, a `let`, `reg` or `mem` statement of a module body, a `let` of a \
         pipeline or a value block, and a `let` or an assignment of a `comb` block",
    ),
    ("reset", "a `reg` statement with a reset value"),
    ("read", "a `mem` statement"),
    ("read_during_write", "a `mem` statement with sync reads"),
    ("trace", "a `mem` statement"),
    ("init_file", "a `mem` statement"),
    (
        "verilog",
        "a module, a pipeline, a port of a module, and a `let`, `reg` or `mem` statement of a \
         module body",
    ),
];

/// `UnknownName` at `span` for the attribute `name`, which is not defined
/// where it is written. For a defined attribute, it says what it is
/// defined on.
fn unknown_attribute(name: &ast::Ident, span: Span) -> ElabError {
    let defined = ATTRIBUTES
        .iter()
        .find(|(attribute, _)| *attribute == name.value.as_str());
    let kind = match defined {
        Some(&(_, place)) => ElabErrorKind::MisplacedAttribute {
            name: name.value.clone(),
            place,
        },
        None => ElabErrorKind::UnknownName(name.value.clone()),
    };
    error(kind, span)
}

/// The name of `attribute`. No attribute has a qualified name: one is `UnknownName`.
fn attribute_name(attribute: &ast::Attribute) -> ElabResult<&ast::Ident> {
    let path = &attribute.path;
    path.as_single().ok_or_else(|| {
        let written = crate::resolve::path_text(&path.segments);
        error(ElabErrorKind::UnknownName(written), path.span)
    })
}

/// `DuplicateName` for an attribute given twice.
fn check_unique(attributes: &[ast::Attribute]) -> ElabResult<()> {
    let mut seen: HashMap<&Symbol, Span> = HashMap::new();
    for attribute in attributes {
        let name = attribute_name(attribute)?;
        if let Some(first) = seen.insert(&name.value, attribute.span) {
            return Err(duplicate(&name.value, first, attribute.span));
        }
    }
    Ok(())
}

/// The single argument of `attribute`, else `InvalidAttributeArguments`
/// saying it takes `expected`.
fn attribute_argument<'s>(
    attribute: &'s ast::Attribute,
    expected: &'static str,
) -> ElabResult<&'s ast::Expr> {
    match attribute.arguments.as_deref() {
        Some(
            [
                ast::AttributeArgument {
                    name: None,
                    value: expr,
                    ..
                },
            ],
        ) => Ok(expr),
        _ => Err(invalid_attribute_arguments(attribute, expected)),
    }
}

/// The single name `attribute` takes, such as `sync` in `#[read(sync)]`,
/// else `InvalidAttributeArguments` saying it takes `expected`.
fn attribute_word<'s>(
    attribute: &'s ast::Attribute,
    expected: &'static str,
) -> ElabResult<&'s ast::Ident> {
    let argument = attribute_argument(attribute, expected)?;
    match &argument.kind {
        ExprKind::Path(path) if path.as_single().is_some() => {
            Ok(path.as_single().expect("checked above"))
        }
        _ => Err(invalid_attribute_arguments(attribute, expected)),
    }
}

fn invalid_attribute_arguments(attribute: &ast::Attribute, expected: &'static str) -> ElabError {
    let name = attribute
        .path
        .as_single()
        .expect("a checked attribute name");
    let name = name.value.clone();
    error(
        ElabErrorKind::InvalidAttributeArguments { name, expected },
        attribute.span,
    )
}

impl<'a> Elaborator<'a> {
    /// Every instance so far, those with an error and those only probed included.
    fn instances(&self) -> impl Iterator<Item = &(Symbol, Params)> {
        self.ids.keys().chain(&self.failed).chain(&self.probed)
    }

    /// The top module, with every generic parameter at its default but
    /// those `request` gives arguments for. Those are written in the root
    /// package's file. With `probe`, one already instantiated with these
    /// arguments, in whatever default domain, is not elaborated again.
    fn instantiate_top(
        &mut self,
        key: &Symbol,
        item: &'a ast::ModuleItem,
        request: Option<&TopRequest>,
        probe: bool,
    ) -> ElabResult<Option<ModuleId>> {
        let arguments = request.map_or(&[][..], |request| &request.arguments);
        let budget = Budget::default();
        let owner = item.signature.name.value.clone();
        let base = self.signature_names(key, &NO_PARAMS, &budget, &owner);
        let caller = Names {
            file: FileId(0),
            ..base
        };
        let generics = &item.signature.generics;
        for (generic, argument) in generics.iter().zip(arguments) {
            if let ast::GenericArg::Infer(span) = argument {
                let problem = GenericProblem::UninferredTop(generic.name().value.clone());
                return Err(error(ElabErrorKind::InvalidGenericArgument(problem), *span));
            }
        }
        let partial = Partial::explicit(&owner, key, generics, arguments, caller)?;
        // A parameter of the top module without an argument is reported at the path.
        let parameter = |span: Span| generics.iter().any(|generic| generic.name().span == span);
        let params = partial
            .finish(None, Unbound::Missing, true, base, &|failure| failure)
            .map_err(|failure| match (request, &failure.kind) {
                (
                    Some(request),
                    ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(_)),
                ) if parameter(failure.span) => error(failure.kind.clone(), request.span)
                    .with_label(failure.span, "the parameter"),
                _ => failure,
            })?;
        let plain = params.without_default();
        let same =
            |(item, params): &(Symbol, Params)| item == key && params.without_default() == plain;
        if probe && self.instances().any(same) {
            return Ok(None);
        }
        self.instantiate(key.clone(), item, params, budget, None, probe)
    }

    /// The file that declares the item `key`.
    fn file_of(&self, key: &Symbol) -> FileId {
        self.resolver.file_of_key(key).unwrap_or(FileId(0))
    }

    /// The names the generic arguments and defaults of the item `key` see:
    /// `params`, and the items of its file. `budget` is the instance's,
    /// which counts steps for `owner`.
    fn signature_names<'n>(
        &'n self,
        key: &Symbol,
        params: &'n Params,
        budget: &'n Budget,
        owner: &'n Symbol,
    ) -> Names<'n> {
        Names {
            params,
            domains: &self.domains,
            constants: &self.constants,
            resolver: self.resolver,
            file: self.file_of(key),
            types: &self.types,
            functions: &self.functions,
            module: None,
            scope: BODY,
            comb: None,
            locals: &[],
            block: None,
            budget,
            owner,
        }
    }

    /// The instance of `item` with `params`, elaborated on first use with
    /// `budget`, which already counts its generic defaults' steps. `site` is
    /// where it is instantiated, or `None` for the top module.
    fn elaborate_instance(
        &mut self,
        item_key: Symbol,
        item: &'a ast::ModuleItem,
        params: Params,
        budget: Budget,
        site: Option<Span>,
    ) -> ElabResult<ModuleId> {
        let elaborated = self.instantiate(item_key, item, params, budget, site, false)?;
        Ok(elaborated.expect("only a probe stops early"))
    }

    /// Checks the instance of `item` with `params`, whose default domain is
    /// a guess, up to domain inference, so that no error it reports depends
    /// on the guess. The instance, if it has an error or is already
    /// elaborated.
    fn probe_instance(
        &mut self,
        item_key: Symbol,
        item: &'a ast::ModuleItem,
        params: Params,
        budget: Budget,
        site: Span,
    ) -> ElabResult<Option<ModuleId>> {
        self.instantiate(item_key, item, params, budget, Some(site), true)
    }

    /// `elaborate_instance`, or with `probe`, `probe_instance`.
    fn instantiate(
        &mut self,
        item_key: Symbol,
        item: &'a ast::ModuleItem,
        params: Params,
        budget: Budget,
        site: Option<Span>,
        probe: bool,
    ) -> ElabResult<Option<ModuleId>> {
        let key = (item_key, params);

        if let Some(&id) = self.ids.get(&key) {
            return Ok(Some(id));
        }
        if key.1.has_default() {
            let plain = (key.0.clone(), key.1.without_default());
            if self.free.contains(&plain) {
                let id = self.ids[&plain];
                self.ids.insert(key, id);
                return Ok(Some(id));
            }
        }
        if self.failed.contains(&key) {
            return Err(reported(site.unwrap_or(item.signature.name.span)));
        }
        if probe && self.probed.contains(&key) {
            return Ok(None);
        }

        // A guessed domain is not part of the name.
        let named = match probe {
            true => &key.1.without_default(),
            false => &key.1,
        };
        let written = named.written(&item.signature.name.value, &self.domains);

        if self.active.contains(&key) {
            return Err(error(
                ElabErrorKind::ElaborationLimit(Limit::Instantiation(written)),
                site.unwrap_or(item.signature.name.span),
            ));
        }
        if self.active.len() == comptime::MAX_DEPTH {
            return Err(error(
                ElabErrorKind::ElaborationLimit(Limit::Nesting),
                site.unwrap_or(item.signature.name.span),
            ));
        }

        let started = self.started;
        self.started += 1;

        let start = self.errors.len();
        let mark = self.usage.mark();
        self.active.push(key.clone());
        let lowered = match self.externs.get(&key.0).copied() {
            Some(definition) => {
                let attributes = &definition.attributes;
                let params = key.1.clone();
                extern_module::lower_extern(self, &key.0, item, attributes, params, budget, probe)
                    .map(|lowered| {
                        let (module, signature, free) = lowered?;
                        // An extern module whose model has an error has one too.
                        let definition = module.as_extern();
                        let model = definition.and_then(|definition| definition.model.as_ref());
                        let broken =
                            model.is_some_and(|model| self.broken[model.module.0 as usize]);
                        Some(Lowered {
                            free: free && !broken,
                            module,
                            signature,
                            sourced: Vec::new(),
                            ports: Vec::new(),
                            broken,
                        })
                    })
            }
            None => lower(self, &key.0, item, key.1.clone(), budget, probe),
        };
        self.active.pop();
        // An instance that lowers without an error has settled its own.
        self.usage.settle(mark, Settled::Failed);

        let trace = |failure: &mut ElabError| {
            if let Some(site) = site {
                // A nesting error keeps only the outermost instance.
                if failure.kind == ElabErrorKind::ElaborationLimit(Limit::Nesting) {
                    failure.labels.clear();
                }
                let label = format!("in `{written}`, instantiated here");
                failure.labels.push((site, label));
            }
        };
        self.errors[start..].iter_mut().for_each(&trace);
        let Lowered {
            module,
            signature,
            sourced,
            ports,
            broken,
            free,
        } = match lowered {
            Ok(Some(lowered)) => lowered,
            Ok(None) => {
                self.probed.insert(key);
                return Ok(None);
            }
            Err(mut failure) => {
                trace(&mut failure);
                self.failed.insert(key);
                // A limit the instance exceeds stops only the instance.
                if failure.stops() {
                    self.errors.push(failure);
                    return Err(reported(site.unwrap_or(item.signature.name.span)));
                }
                return Err(failure);
            }
        };

        let id = ModuleId(self.modules.len() as u32);
        // An instance that takes its default domain nowhere is the one without it.
        let bound = key.clone();
        let key = match free {
            true => (key.0, key.1.without_default()),
            false => key,
        };
        if free {
            self.free.insert(key.clone());
            self.ids.insert(bound, id);
        }
        self.written.push(module.written.clone());
        self.modules.push(module);
        self.signatures.push(signature);
        self.spans.push(item.signature.name.span);
        self.naming.push(Naming {
            item: key.0.clone(),
            generic: key.1 != NO_PARAMS,
            start: started,
            site: site.unwrap_or(item.signature.name.span),
        });
        self.sourced.push(sourced);
        self.port_names.push(ports);
        self.broken.push(broken);
        self.takes_default
            .push(item.signature.domain.is_none() && !free);
        self.ids.insert(key, id);
        Ok(Some(id))
    }

    /// Names the modules that `top` reaches through instances of modules
    /// other than extern modules, which are the emitted modules. The top
    /// module takes its given name or its declared one. A non-generic module
    /// takes its declared name. A generic module with one emitted instance,
    /// the top module aside, takes its declared name too, unless the top
    /// module, a non-generic module or an extern module's external name
    /// claims it, or another such generic module wants it. Every other
    /// module takes its mangled name. Modules claim names in the order their
    /// elaboration started, and a module whose name an earlier one took gets
    /// `__2`, `__3`, ... Each emitted name is a file name, so emitted names
    /// are compared ignoring ASCII case. External names are compared as
    /// written.
    ///
    /// `DuplicateName` if another module would take the given top module
    /// name, or if an extern module that `top` reaches has the external name
    /// of an emitted module.
    fn name_modules(&mut self, top: ModuleId) -> ElabResult<()> {
        let mut emitted = vec![false; self.modules.len()];
        let mut externs = Vec::new();
        let mut stack = vec![top];
        while let Some(id) = stack.pop() {
            let module = &self.modules[id.0 as usize];
            if module.as_extern().is_some() {
                externs.push(id);
                continue;
            }
            if !std::mem::replace(&mut emitted[id.0 as usize], true) {
                stack.extend(module.instances.iter().map(|instance| instance.module));
            }
        }
        let mut order: Vec<ModuleId> = (0..self.modules.len() as u32)
            .map(ModuleId)
            .filter(|id| emitted[id.0 as usize])
            .collect();
        order.sort_unstable_by_key(|id| self.naming[id.0 as usize].start);

        let top_base = match &self.top_name {
            Some(given) => given.name.clone(),
            None => self.modules[top.0 as usize].declared.clone(),
        };
        let mut instances: HashMap<&Symbol, usize> = HashMap::new();
        for &id in order.iter().filter(|&&id| id != top) {
            let naming = &self.naming[id.0 as usize];
            if naming.generic {
                *instances.entry(&naming.item).or_default() += 1;
            }
        }
        let folded = |name: &Symbol| name.as_str().to_ascii_lowercase();
        let mut claimed: HashSet<String> = HashSet::from([folded(&top_base)]);
        let mut wanted: HashMap<String, usize> = HashMap::new();
        for &id in order.iter().filter(|&&id| id != top) {
            let naming = &self.naming[id.0 as usize];
            let declared = &self.modules[id.0 as usize].declared;
            match naming.generic {
                false => {
                    claimed.insert(folded(declared));
                }
                true if instances[&naming.item] == 1 => {
                    *wanted.entry(folded(declared)).or_default() += 1;
                }
                true => {}
            }
        }
        let external: HashSet<&Symbol> = externs
            .iter()
            .map(|id| {
                let definition = self.modules[id.0 as usize].as_extern();
                &definition.expect("collected as an extern module").name
            })
            .collect();

        let mut bases = Vec::with_capacity(order.len());
        for &id in &order {
            let naming = &self.naming[id.0 as usize];
            let declared = &self.modules[id.0 as usize].declared;
            let base = if id == top {
                top_base.clone()
            } else if !naming.generic
                || (instances[&naming.item] == 1
                    && wanted[&folded(declared)] == 1
                    && !claimed.contains(&folded(declared))
                    && !external.contains(declared))
            {
                declared.clone()
            } else {
                self.modules[id.0 as usize].name.clone()
            };
            bases.push(base);
        }

        if let Some(given) = &self.top_name
            && let Some((&id, base)) = order
                .iter()
                .zip(&bases)
                .find(|&(&id, base)| id != top && folded(base) == folded(&given.name))
        {
            let written = &self.written[id.0 as usize];
            let label = match *base == given.name {
                true => format!("module `{written}` is emitted under the same name"),
                false => format!(
                    "module `{written}` is emitted as `{base}`, a name that differs only in case"
                ),
            };
            let mut duplicate = error(ElabErrorKind::DuplicateName(given.name.clone()), given.span)
                .with_label(self.naming[id.0 as usize].site, label);
            // A name from the command line has no location to show.
            if given.span.source == crate::source::SourceId::COMMAND_LINE {
                duplicate =
                    duplicate.with_label(given.span, "`--top-name` gives the top module this name");
            }
            return Err(duplicate);
        }

        let mut taken: HashSet<String> = HashSet::new();
        for (&id, base) in order.iter().zip(bases) {
            let name = match taken.contains(&folded(&base)) {
                false => base,
                true => (2..)
                    .map(|count| Symbol::from(format!("{base}__{count}").as_str()))
                    .find(|name| !taken.contains(&folded(name)))
                    .expect("some suffix is free"),
            };
            taken.insert(folded(&name));
            self.modules[id.0 as usize].name = name;
        }

        let emitted: HashMap<&Symbol, ModuleId> = order
            .iter()
            .map(|&id| (&self.modules[id.0 as usize].name, id))
            .collect();
        externs.sort_unstable_by_key(|id| id.0);
        externs.dedup();
        for id in externs {
            let definition = self.modules[id.0 as usize]
                .as_extern()
                .expect("collected as an extern module");
            let Some(&other) = emitted.get(&definition.name) else {
                continue;
            };
            let item = self
                .externs
                .values()
                .find(|item| match &item.kind {
                    ast::ItemKind::ExternModule(signature) => {
                        signature.name.span == self.spans[id.0 as usize]
                    }
                    _ => false,
                })
                .expect("an extern module has an item");
            let named =
                extern_module::external_name_span(item).unwrap_or(self.spans[id.0 as usize]);
            let written = &self.written[other.0 as usize];
            // A given top module name is labelled where it is given.
            let at = match &self.top_name {
                Some(given) if other == top => given.span,
                _ => self.spans[other.0 as usize],
            };
            return Err(
                error(ElabErrorKind::DuplicateName(definition.name.clone()), named).with_label(
                    at,
                    format!("module `{written}` is emitted under the same name"),
                ),
            );
        }
        Ok(())
    }
}

/// Lowers module `item` with `params`. Returns the module, its ports, and
/// the clocks and resets it or its instances source. With `probe`, the
/// default domain in `params` is a guess: lowering stops before domain
/// inference and returns nothing if it found no error.
fn lower<'a>(
    elaborator: &mut Elaborator<'a>,
    key: &Symbol,
    item: &'a ast::ModuleItem,
    params: Params,
    budget: Budget,
    probe: bool,
) -> ElabResult<Option<Lowered>> {
    let signature = &item.signature;
    let mut name = params.mangled(&signature.name.value, &elaborator.domains);
    // A guessed domain is not part of the name.
    let named = match probe {
        true => &params.without_default(),
        false => &params,
    };
    let written = named.written(&signature.name.value, &elaborator.domains);

    // The `@D` after the signature, else the domain bound for this instance.
    let domain = match &signature.domain {
        Some(domain) => {
            let names = elaborator.signature_names(key, &params, &budget, &written);
            names.domain(domain)?
        }
        None => params.default_domain(),
    };

    let module = ModuleNames::new(item);
    let mut lowerer = Lowerer::new(elaborator, key, domain, params, written, module, budget);
    for generic in &signature.generics {
        lowerer.reserve(generic.name())?;
    }
    lowerer.declare_constants(&item.body.statements)?;

    let pipeline = lowerer.elaborator.pipelines.get(key).copied();
    let mut errors = Vec::new();
    let ports = module_ports(item, lowerer.names(), &[], pipeline, false, &mut errors);
    for failure in errors {
        lowerer.record(failure);
    }
    let ports = ports?;
    if ports.takes_default {
        lowerer.takes_default.set(true);
    }
    let attributes = lowerer.elaborator.item_attributes.get(key).copied();
    let attributes = verilog_attribute::read(attributes.unwrap_or_default(), lowerer.names())?;

    // Only the top module has `inout` ports.
    if lowerer.elaborator.active.len() > 1
        && let Some(inout) = ports.inouts.first()
    {
        let (port, _) = declared_ports(signature)
            .zip(&ports.ports)
            .find(|(_, declared)| matches!(declared.shape, Shape::Inout { index: 0 }))
            .map(|(port, _)| port)
            .expect("an `inout` port is declared");
        let span = port.direction.as_ref().map_or(port.span, |at| at.span);
        let problem = DirectionProblem::Instantiated {
            module: lowerer.written.clone(),
            port: inout.name.clone(),
        };
        return Err(error(ElabErrorKind::InvalidDirection(problem), span));
    }

    // Each flattened port takes the span of the port it belongs to.
    let mut spans = (
        vec![signature.name.span; ports.inputs.len()],
        vec![signature.name.span; ports.outputs.len()],
    );
    let mut flattened_names = Vec::new();
    for ((port, _), declared) in declared_ports(signature).zip(&ports.ports) {
        if let Shape::Inout { index } = declared.shape {
            flattened_names.push((ports.inouts[index].name.clone(), port_name_span(port)));
        }
        let mut leaves = Vec::new();
        declared.shape.leaves(&mut leaves);
        for (input, index) in leaves {
            let (list, names) = match input {
                true => (&mut spans.0, &ports.inputs),
                false => (&mut spans.1, &ports.outputs),
            };
            list[index] = port.span;
            flattened_names.push((names[index].name.clone(), port_name_span(port)));
        }
    }

    let mut inputs = Vec::new();
    let mut input_values = Vec::new();
    for (index, input) in ports.inputs.iter().enumerate() {
        let ty = input.ty;
        let node = lowerer.push(NodeKind::Input(index), ty.width(), spans.0[index]);
        input_values.push(Value { node, ty });
        inputs.push(Port {
            name: input.name.clone(),
            width: ty.width(),
            signed: ty.is_signed(),
            domain: input.domain.known(),
            limits: ty.limits(0),
            layout: ty.layout(),
            attributes: input.attributes.clone(),
        });
    }

    for (index, output) in ports.outputs.iter().enumerate() {
        let domains = &lowerer.elaborator.domains;
        if output.reset && domains.get(output.domain.known()).reset.is_none() {
            let (port, _) = declared_ports(signature)
                .zip(&ports.ports)
                .find(|(_, declared)| {
                    declared.shape
                        == Shape::Leaf {
                            input: false,
                            index,
                        }
                })
                .map(|(port, _)| port)
                .expect("a reset output is declared");
            // A probe guesses the domain of a port that names none.
            let named = !matches!(extern_module::clock_type(&port.ty), Some((_, None)));
            if !probe || named || signature.domain.is_some() {
                let domain = output.domain.known();
                return Err(reset::missing_reset(domains, domain, port.ty.span));
            }
        }
        let wire = lowerer.push_placeholder_wire(output.ty, spans.1[index]);
        lowerer.outputs.push(OutputSlot {
            signal: Signal {
                name: output.written.clone(),
                wire,
                drivers: Drivers::default(),
                span: spans.1[index],
            },
            port: output.name.clone(),
            domain: output.domain.known(),
        });
    }

    // A pipeline's parameters are locals of its body.
    let module_ports = declared_ports(signature).zip(&ports.ports);
    for ((port, _), declared) in module_ports.filter(|_| pipeline.is_none()) {
        let binding = match declared.shape {
            Shape::Leaf { input: true, index } => Binding::Value(input_values[index]),
            Shape::Leaf {
                input: false,
                index,
            } => Binding::Value(lowerer.outputs[index].signal.wire),
            Shape::Interface { .. } => {
                let value = Lowerer::interface_value(
                    &declared.shape,
                    port.name.value.as_str(),
                    false,
                    &mut |input, index| input.then(|| input_values[index]),
                    &mut |_, index, _| Target::Output(index),
                );
                lowerer.interfaces.push(value);
                Binding::Interface(lowerer.interfaces.len() - 1)
            }
            Shape::Inout { index } => {
                lowerer.inouts.push((ports.inouts[index].ty, None));
                Binding::Inout(index)
            }
            Shape::Clock { .. } => unreachable!("only extern modules have `clock` ports"),
        };
        lowerer.define(&port.name, binding)?;
    }

    // Each input, each port of an interface type with input fields, and
    // each pipeline parameter is checked for reads.
    let usage = lowerer.elaborator.usage.mark();
    for ((port, _), declared) in declared_ports(signature).zip(&ports.ports) {
        let mut leaves = Vec::new();
        declared.shape.leaves(&mut leaves);
        let inputs = leaves.into_iter().filter(|&(input, _)| input);
        let nodes: Vec<NodeId> = inputs.map(|(_, index)| input_values[index].node).collect();
        if !nodes.is_empty() {
            let kind = match (declared.input, pipeline) {
                (true, Some(_)) => SignalKind::Parameter,
                (true, None) => SignalKind::Input,
                (false, _) => SignalKind::Fields(declared.shape.input_fields()),
            };
            let allowed = allows_unused(&port.attributes).unwrap_or(true);
            lowerer.check_unused(kind, &port.name, allowed, Reads::Nodes(nodes));
        }
    }

    // Without a body, the module stands in for one whose body has an
    // error, so instances of it are still connected.
    let file = lowerer.elaborator.program.files[lowerer.file.0 as usize]
        .file
        .clone();
    let inouts: Vec<ir::Inout> = ports
        .inouts
        .iter()
        .map(|inout| ir::Inout {
            name: inout.name.clone(),
            width: inout.ty.width(),
            attributes: inout.attributes.clone(),
        })
        .collect();
    let mut placeholder = Module {
        name: name.clone(),
        declared: signature.name.value.clone(),
        written: lowerer.written.clone(),
        file: file.clone(),
        kind: ModuleKind::Normal,
        attributes: attributes.clone(),
        inputs: inputs.clone(),
        outputs: Vec::new(),
        inouts: inouts.clone(),
        nodes: Vec::new(),
        order: Vec::new(),
        constants: Vec::new(),
        memories: Vec::new(),
        assertions: Vec::new(),
        instances: Vec::new(),
        summary: Vec::new(),
        needs: Vec::new(),
        sources: Vec::new(),
        driven: Vec::new(),
        inherited: Vec::new(),
        reset_summary: Vec::new(),
    };
    for (slot, flattened) in lowerer.outputs.iter().zip(&ports.outputs) {
        placeholder.outputs.push(Output {
            name: slot.port.clone(),
            width: slot.signal.wire.ty.width(),
            signed: slot.signal.wire.ty.is_signed(),
            domain: slot.domain,
            driver: None,
            reset: false,
            passed: false,
            layout: slot.signal.wire.ty.layout(),
            attributes: flattened.attributes.clone(),
        });
        placeholder.summary.push((0..inputs.len()).collect());
        placeholder.reset_summary.push(Vec::new());
    }
    // Records an error and gives the stand-in, or fails with an error that
    // stops the instance.
    macro_rules! broken {
        ($lowerer:expr, $failure:expr) => {{
            let failure: ElabError = $failure;
            if failure.stops() {
                return Err(failure);
            }
            $lowerer.record(failure);
            $lowerer.elaborate_unplaced();
            return Ok(Some(Lowered {
                module: placeholder,
                signature: ports,
                sourced: Vec::new(),
                ports: Vec::new(),
                broken: true,
                free: false,
            }));
        }};
    }
    macro_rules! checked {
        ($lowerer:expr, $result:expr) => {
            match $result {
                Ok(value) => value,
                Err(failure) => broken!($lowerer, failure),
            }
        };
    }

    if let Some(pipeline) = pipeline {
        let latency = ports.latency.as_ref().expect("a pipeline has a latency");
        let lowered =
            lowerer.recover(|lowerer| lowerer.lower_pipeline(pipeline, latency, &input_values))?;
        if lowered.is_none() {
            let outputs = lowerer.outputs.iter();
            let names: Vec<Symbol> = outputs.map(|slot| root_name(&slot.signal.name)).collect();
            lowerer.undriven.extend(names);
        }
    }

    let statements = lowerer.expand(&item.body)?;

    lowerer.find_element_targets(&statements);
    for index in 0..lowerer.outputs.len() {
        lowerer.split_elements(Target::Output(index));
    }

    // The statements whose declarations have an error, which are not connected.
    let mut undeclared = HashSet::new();
    for (index, expanded) in statements.iter().enumerate() {
        lowerer.current = expanded.scope;
        if let Statement::Stmt(statement) = expanded.statement {
            let declared = lowerer.recover(|lowerer| lowerer.declare(statement))?;
            if declared.is_none() {
                lowerer.fail_statement(expanded.statement);
                undeclared.insert(index);
            }
        }
    }

    for index in 0..lowerer.deferred.len() {
        lowerer.recover(|lowerer| lowerer.force_deferred(index))?;
    }
    for (instance, arguments, span, scope) in std::mem::take(&mut lowerer.connections) {
        lowerer.current = scope;
        let connected =
            lowerer.recover(|lowerer| lowerer.connect_instance(instance, arguments, span))?;
        if connected.is_none() {
            lowerer.fail_arguments(arguments);
        }
    }

    for (index, expanded) in statements.iter().enumerate() {
        if undeclared.contains(&index) {
            continue;
        }
        lowerer.current = expanded.scope;
        let connected = lowerer.recover(|lowerer| match expanded.statement {
            Statement::Stmt(statement) => lowerer.connect(statement),
            Statement::Tail(tail) => lowerer.connect_expr(tail),
        })?;
        if connected.is_none() {
            lowerer.fail_statement(expanded.statement);
        }
    }
    lowerer.current = BODY;

    for index in 0..lowerer.lets.len() {
        lowerer.recover(|lowerer| lowerer.force_let(index))?;
    }
    for index in 0..lowerer.destructured.len() {
        lowerer.recover(|lowerer| lowerer.force_destructured(index))?;
    }

    let mut outputs = vec![];
    let mut assignments = vec![];
    let mut elements = vec![];
    let mut output_names = Vec::new();
    // The values that assert the async resets the outputs drive, with the outputs.
    let mut reset_values = Vec::new();
    let slots = std::mem::take(&mut lowerer.outputs);
    for (
        OutputSlot {
            signal,
            port,
            domain,
        },
        flattened,
    ) in slots.into_iter().zip(&ports.outputs)
    {
        output_names.push(signal.name.clone());
        let ty = signal.wire.ty;
        let first = match lowerer.drivers_checked(&signal) {
            true => signal.drivers.check(&signal.name, ty, signal.span),
            false => Ok(signal.span),
        };
        assignments.push(first.unwrap_or_else(|failure| {
            lowerer.record(failure);
            signal.span
        }));
        let assigned = signal.drivers.elements.iter().flatten();
        elements.push(
            assigned
                .map(|&(wire, at)| (wire, at.unwrap_or(signal.span)))
                .collect(),
        );

        // A reset output holds the level of its reset.
        let reset = ports.outputs[outputs.len()].reset;
        let mut driver = signal.wire.node;
        if reset {
            // Only the domain a probe guesses can lack the reset.
            let setting = lowerer.elaborator.domains.get(domain).reset.as_ref();
            debug_assert!(probe || setting.is_some());
            if setting.is_some_and(|setting| setting.kind == ResetKind::Async) {
                reset_values.push((driver, signal.span));
            }
            if setting.is_some_and(|setting| setting.polarity == ResetPolarity::Low) {
                driver = lowerer.push(NodeKind::Not(driver), 1, signal.span);
            }
        }
        outputs.push(Output {
            name: port,
            width: signal.wire.ty.width(),
            signed: signal.wire.ty.is_signed(),
            domain,
            driver: Some(driver),
            reset,
            passed: false,
            layout: signal.wire.ty.layout(),
            attributes: flattened.attributes.clone(),
        });
    }

    let let_slots = std::mem::take(&mut lowerer.let_slots);
    for signal in &let_slots {
        if lowerer.drivers_checked(signal) {
            let checked = signal
                .drivers
                .check(&signal.name, signal.wire.ty, signal.span);
            checked.unwrap_or_else(|failure| {
                lowerer.record(failure);
                signal.span
            });
        }
    }
    lowerer.let_slots = let_slots;
    for failure in lowerer.unemitted_attributes() {
        lowerer.record(failure);
    }

    // A probe stops before anything depends on the domain.
    if probe && !lowerer.failed {
        lowerer.elaborate_unplaced();
        if !lowerer.failed && !lowerer.has_broken_instance() {
            if facts::recording() {
                lowerer.record_facts();
            }
            return Ok(None);
        }
    }

    if lowerer.failed || lowerer.has_broken_instance() {
        lowerer.elaborate_unplaced();
        if facts::recording() {
            lowerer.record_facts();
        }
        lowerer.failed = true;
        return Ok(Some(Lowered {
            module: placeholder,
            signature: ports,
            sourced: Vec::new(),
            ports: Vec::new(),
            broken: true,
            free: false,
        }));
    }

    let unified = lowerer.unify_domains(&inputs, &outputs, &output_names, &assignments, &elements);
    let domain::Unified {
        variables: inferred,
        defaulted,
        nodes: node_domains,
    } = checked!(lowerer, unified);
    for (node, domain) in lowerer.nodes.iter_mut().zip(node_domains) {
        node.domain = domain;
        // A sync read in another domain than its memory has no
        // read-during-write relation to the memory's writes.
        if let NodeKind::MemRead { memory, kind, .. } = &mut node.kind
            && let ReadKind::Sync(policy) = kind
            && domain
                .is_some_and(|domain| domain != lowerer.memories[memory.0 as usize].memory.domain)
        {
            *policy = ReadDuringWrite::Old;
        }
    }
    lowerer.resolve_assertion_domains();
    let pending = lowerer.elaborate_pending(&inferred, &defaulted);
    // An instance that takes its default domain nowhere is named without one.
    let free = signature.domain.is_none() && pending.is_ok() && !lowerer.takes_default.get();
    if free && lowerer.params.has_default() {
        let plain = lowerer.params.without_default();
        let domains = &lowerer.elaborator.domains;
        name = plain.mangled(&signature.name.value, domains);
        lowerer.written = plain.written(&signature.name.value, domains);
    }
    if facts::recording() {
        lowerer.record_facts();
    }
    checked!(lowerer, pending);
    if lowerer.has_broken_instance() {
        broken!(lowerer, reported(signature.name.span));
    }

    let instances: Vec<Instance> = std::mem::take(&mut lowerer.instances)
        .into_iter()
        .map(InstanceSlot::into_instance)
        .collect();

    let clockings = lowerer.clockings(&instances, &flattened_names);
    let Clockings {
        needs,
        sources,
        sourced,
        inherited,
    } = checked!(lowerer, clockings);
    let mut instances = instances;
    let passed = lowerer.pass_resets(&mut instances, inherited);
    let inherited = checked!(lowerer, passed);
    let driven = lowerer.reset_drivers(&instances);
    let direct = sources.iter().map(|source| source.clocking);
    let resets = driven
        .iter()
        .map(|&(domain, _)| Clocking::new(domain, ClockSignal::Reset));
    let clockings: Vec<Clocking> = needs.iter().copied().chain(direct).chain(resets).collect();
    let pins = lowerer.check_pins(&flattened_names, &clockings, &instances);
    checked!(lowerer, pins);

    let wiring = schedule::Wiring {
        instances: &instances,
        sources: &sources,
        driven: &driven,
    };
    let elaborator = &*lowerer.elaborator;
    let graph = schedule::dependencies(
        &lowerer.nodes,
        &wiring,
        &elaborator.modules,
        &elaborator.domains.list,
    );

    let order = schedule::schedule(&graph.operands).map_err(|cycle| {
        let span = |id: &NodeId| match lowerer.nodes.get(id.0 as usize) {
            Some(node) => node.span,
            None => {
                let source = &sources[graph.modeled[id.0 as usize - lowerer.nodes.len()]];
                instances[source.instance.0 as usize].span
            }
        };
        let wired = reset::Wired {
            nodes: &lowerer.nodes,
            instances: &instances,
            driven: &driven,
            modules: &elaborator.modules,
            domains: &elaborator.domains.list,
        };
        let labels = reset::loop_labels(&cycle, &wired);
        let failure = loop_error(cycle.iter().map(span).collect());
        labels.into_iter().fold(failure, |failure, (span, label)| {
            failure.with_label(span, label)
        })
    });
    let order: Vec<NodeId> = checked!(lowerer, order)
        .into_iter()
        .filter(|id| (id.0 as usize) < lowerer.nodes.len())
        .collect();

    let (summary, reset_summary) = schedule::summarize(&lowerer.nodes, &graph, &outputs);

    let decisions: Vec<(NodeId, Span)> = lowerer
        .decisions
        .iter()
        .map(|decision| (decision.node, decision.span))
        .collect();
    let module = Module {
        name,
        declared: signature.name.value.clone(),
        written: lowerer.written.clone(),
        file,
        kind: ModuleKind::Normal,
        attributes,
        inputs,
        outputs,
        inouts,
        nodes: lowerer.nodes,
        order,
        constants: lowerer.constants,
        memories: lowerer
            .memories
            .into_iter()
            .map(|slot| slot.memory)
            .collect(),
        assertions: lowerer.assertions,
        instances,
        summary,
        needs,
        sources,
        driven,
        inherited,
        reset_summary,
    };
    let checked = lowerer
        .elaborator
        .check_reset_values(&module, &reset_values);
    if checked.is_ok() {
        lowerer
            .elaborator
            .usage
            .settle(usage, Settled::Module(&module, &decisions));
    }
    if let Err(failure) = checked {
        let elaborator = &mut *lowerer.elaborator;
        if failure.stops() {
            return Err(failure);
        }
        elaborator.errors.push(failure);
        return Ok(Some(Lowered {
            module: placeholder,
            signature: ports,
            sourced: Vec::new(),
            ports: Vec::new(),
            broken: true,
            free: false,
        }));
    }
    Ok(Some(Lowered {
        module,
        signature: ports,
        sourced,
        ports: flattened_names,
        broken: false,
        free,
    }))
}

/// What naming a module in Verilog needs to know about it.
struct Naming {
    /// Its item's key.
    item: Symbol,
    /// Whether its item has generic parameters.
    generic: bool,
    /// Its place among the instances in the order their elaboration started.
    start: u32,
    /// Where it is first instantiated, or its item's name for the top module.
    site: Span,
}

/// A module instance, lowered.
struct Lowered {
    module: Module,
    signature: Signature,
    /// The clocks and resets it sources, itself or inside its instances.
    sourced: Vec<Clocking>,
    /// Its data ports, flattened, with their spans.
    ports: Vec<(Symbol, Span)>,
    /// Whether it has an error, or an instance that has one. Its module
    /// then has no body.
    broken: bool,
    /// Whether its signature gives no default domain and it takes none.
    free: bool,
}

/// The name of the signal `name` is a part of: `s` for `s.valid` or `s[1]`.
fn root_name(name: &Symbol) -> Symbol {
    let text = name.as_str();
    let end = text.find(['.', '[']).unwrap_or(text.len());
    Symbol::from(&text[..end])
}

/// Adds the names `statement` declares to `declared`, and the names of the
/// signals it assigns, connects or passes to an instance to `driven`.
fn statement_names<'s>(
    statement: &'s ast::Stmt,
    declared: &mut Vec<&'s ast::Ident>,
    driven: &mut Vec<Symbol>,
) {
    match &statement.kind {
        StmtKind::Let { pattern, value, .. } => {
            pattern_names(pattern, declared);
            if let Some(value) = value {
                expr_names(value, driven);
            }
        }
        StmtKind::Reg { name, .. } | StmtKind::Mem { name, .. } => declared.push(name),
        StmtKind::Assign { target, value } => {
            target_names(target, driven);
            expr_names(value, driven);
        }
        StmtKind::Connect { left, right } => {
            target_names(left, driven);
            target_names(right, driven);
        }
        StmtKind::For { body, .. } => block_names(body, driven),
        StmtKind::Expr(expr) => expr_names(expr, driven),
        StmtKind::Empty
        | StmtKind::Const(_)
        | StmtKind::Stage
        | StmtKind::Assertion { .. }
        | StmtKind::Return(_) => {}
    }
}

/// Adds the names of the signals `block` assigns, connects or passes to an
/// instance to `driven`.
fn block_names(block: &ast::Block, driven: &mut Vec<Symbol>) {
    let mut declared = Vec::new();
    for statement in &block.statements {
        statement_names(statement, &mut declared, driven);
    }
    if let Some(tail) = &block.tail {
        expr_names(tail, driven);
    }
}

/// Adds the names of the signals `expr` assigns, connects or passes to an
/// instance, in the blocks and calls it holds, to `driven`.
fn expr_names(expr: &ast::Expr, driven: &mut Vec<Symbol>) {
    match &expr.kind {
        ExprKind::Block(block) | ExprKind::Comb(block) => block_names(block, driven),
        ExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            block_names(then_branch, driven);
            if let Some(otherwise) = else_branch {
                expr_names(otherwise, driven);
            }
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                expr_names(&arm.body, driven);
            }
        }
        ExprKind::Call { arguments, .. } => {
            for argument in arguments {
                target_names(&argument.value, driven);
                expr_names(&argument.value, driven);
            }
        }
        ExprKind::Parenthesized(inner) => expr_names(inner, driven),
        _ => {}
    }
}

/// Adds the names of the signals `target`, an assignment's target, names
/// to `driven`: `y` for `y`, `y.x`, `y[1]` and `y.next`.
fn target_names(target: &ast::Expr, driven: &mut Vec<Symbol>) {
    match &target.kind {
        ExprKind::Path(path) => driven.extend(path.as_single().map(|name| name.value.clone())),
        ExprKind::Field { value, .. }
        | ExprKind::Index { value, .. }
        | ExprKind::Slice { value, .. }
        | ExprKind::Parenthesized(value) => target_names(value, driven),
        ExprKind::Tuple(elements) => {
            for element in elements {
                target_names(element, driven);
            }
        }
        _ => {}
    }
}

/// The ports of `signature` in declaration order, each with whether it is
/// in the first list.
fn declared_ports(signature: &ast::ModuleSignature) -> impl Iterator<Item = (&ast::Port, bool)> {
    let inputs = signature.inputs.iter().map(|port| (port, true));
    inputs.chain(signature.outputs.iter().map(|port| (port, false)))
}

/// Adds to `errors` an `InvalidDirection` for each port of `signature`
/// written `in` or `out`, and for each `inout` port after `->`.
fn check_directions(signature: &ast::ModuleSignature, errors: &mut Vec<ElabError>) {
    for (port, listed) in declared_ports(signature) {
        let Some(direction) = &port.direction else {
            continue;
        };
        let problem = match direction.value {
            ast::Direction::In => DirectionProblem::Written("in"),
            ast::Direction::Out => DirectionProblem::Written("out"),
            ast::Direction::Inout if listed => continue,
            ast::Direction::Inout => DirectionProblem::Output(port.name.value.clone()),
        };
        let kind = ElabErrorKind::InvalidDirection(problem);
        errors.push(error(kind, direction.span));
    }
}

/// The direction of `port`, written in the first list if `listed`. A
/// written `in` or `out` is an error reported apart from this, and stands
/// so that the port's uses give no further errors.
fn port_direction(port: &ast::Port, listed: bool) -> ast::Direction {
    match &port.direction {
        Some(direction) => direction.value,
        None if listed => ast::Direction::In,
        None => ast::Direction::Out,
    }
}

/// The ports of `item` that take arguments, in declaration order: its
/// inputs and `inout` ports, but not the `clock` and `reset` inputs of
/// an `external` item, an extern module.
fn item_inputs(item: &ast::ModuleItem, external: bool) -> Vec<&ast::Port> {
    declared_ports(&item.signature)
        .filter(|&(port, listed)| match port_direction(port, listed) {
            ast::Direction::In => !external || extern_module::clock_type(&port.ty).is_none(),
            ast::Direction::Inout => true,
            ast::Direction::Out => false,
        })
        .map(|(port, _)| port)
        .collect()
}

/// The declared outputs of `item`, in declaration order.
fn item_outputs(item: &ast::ModuleItem) -> Vec<&ast::Port> {
    declared_ports(&item.signature)
        .filter(|&(port, listed)| port_direction(port, listed) == ast::Direction::Out)
        .map(|(port, _)| port)
        .collect()
}

/// The ports of an instance of `item`, from its signature and body
/// constants alone, with interface ports flattened. `names` sees the
/// instance's parameters and constants, and `variables` stand for its
/// domain parameters and default domain still to infer. Only an `external` item, an extern
/// module, has `clock` and `reset` ports. The errors of the module's
/// constants are added to `errors`.
fn module_ports(
    item: &ast::ModuleItem,
    names: Names,
    variables: &[(Open, Var)],
    pipeline: Option<&ast::PipelineItem>,
    external: bool,
    errors: &mut Vec<ElabError>,
) -> ElabResult<Signature> {
    let module = names.module.expect("ports see the module's constants");
    assertion::check_static_assertions(&item.body.statements, names, Mode::Hardware, false)?;
    let start = errors.len();
    module.constants(BODY).evaluate_all(names, errors);
    if let Some(stop) = errors[start..].iter().position(ElabError::stops) {
        return Err(errors.remove(start + stop));
    }

    let domain = |name: &ast::Ident| {
        let variable = variables
            .iter()
            .find(|(open, _)| matches!(open, Open::Param(param) if *param == name.value));
        match variable {
            Some(&(_, var)) => Ok(Term::Var(var)),
            None => names.domain(name).map(Term::Domain),
        }
    };
    let default = match &item.signature.domain {
        Some(name) => domain(name)?,
        None => match variables.iter().find(|(open, _)| *open == Open::Default) {
            Some(&(_, var)) => Term::Var(var),
            None => Term::Domain(names.params.default_domain()),
        },
    };
    let takes_default = Cell::new(false);
    let take_default = || {
        takes_default.set(true);
        default
    };

    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut clocks = Vec::new();
    let mut inouts = Vec::new();
    let mut ports = Vec::new();
    let mut seen: HashMap<Symbol, Span> = HashMap::new();
    for (port, listed) in declared_ports(&item.signature) {
        let direction = port_direction(port, listed);
        let clock = extern_module::clock_type(&port.ty).filter(|_| external);
        if clock.is_some() || direction == ast::Direction::Inout {
            let renamed = PortNames::read(&port.attributes, Ty::Bool, names)?;
            let (own, at) = renamed
                .own
                .unwrap_or((port.name.value.clone(), port.name.span));
            if let Some(first) = seen.insert(own.clone(), at) {
                return Err(duplicate(&own, first, at));
            }
            let shape = match clock {
                Some((signal, written)) => {
                    if direction == ast::Direction::Inout {
                        let found = Symbol::from(signal_name(signal));
                        return Err(inout_type(port, found));
                    }
                    let domain = match written {
                        Some(written) => domain(written)?,
                        None => take_default(),
                    };
                    clocks.push(SignatureClock {
                        name: port.name.value.clone(),
                        span: port.name.span,
                        signal,
                        domain,
                        output: direction == ast::Direction::Out,
                    });
                    Shape::Clock {
                        index: clocks.len() - 1,
                    }
                }
                None => {
                    if let ast::TypeKind::Domain { .. } = &port.ty.kind {
                        let problem = DirectionProblem::Domain(port.name.value.clone());
                        return Err(error(
                            ElabErrorKind::InvalidDirection(problem),
                            port.ty.span,
                        ));
                    }
                    let ty = lower_type(&port.ty, names)?;
                    if !matches!(ty, Ty::Bool | Ty::U(_)) {
                        return Err(inout_type(port, Symbol::from(ty.to_string().as_str())));
                    }
                    let attributes = verilog_attribute::read(&port.attributes, names)?;
                    inouts.push(SignatureInout {
                        name: own,
                        ty,
                        attributes,
                    });
                    Shape::Inout {
                        index: inouts.len() - 1,
                    }
                }
            };
            ports.push(DeclaredPort {
                name: port.name.value.clone(),
                input: direction != ast::Direction::Out,
                shape,
            });
            continue;
        }

        let input = direction == ast::Direction::In;
        if !external
            && direction == ast::Direction::Out
            && pipeline.is_none()
            && let Some((ClockSignal::Reset, written)) = extern_module::clock_type(&port.ty)
        {
            let port_domain = match written {
                Some(written) => domain(written)?,
                None => take_default(),
            };
            let renamed = PortNames::read(&port.attributes, Ty::Bool, names)?;
            let (name, at) = renamed
                .own
                .unwrap_or((port.name.value.clone(), port.name.span));
            let mut flattened = Flattened {
                inputs: &mut inputs,
                outputs: &mut outputs,
            };
            let written = port.name.value.as_str();
            let shape = flattened.leaf(true, name.as_str(), written, Ty::Bool, port_domain);
            let reset = outputs.last_mut().expect("the output just added");
            reset.reset = true;
            reset.attributes = verilog_attribute::read(&port.attributes, names)?;
            if let Some(first) = seen.insert(reset.name.clone(), at) {
                return Err(duplicate(&reset.name, first, at));
            }
            ports.push(DeclaredPort {
                name: port.name.value.clone(),
                input,
                shape,
            });
            continue;
        }
        let (ty, port_domain) = match &port.ty.kind {
            ast::TypeKind::Domain { ty, domain: name } => (ty.as_ref(), domain(name)?),
            _ => (&port.ty, take_default()),
        };
        let (ty, domains) = port_type(ty, names, &domain)?;
        if pipeline.is_some() && ty.is_interface() {
            return Err(not_a_value(ty, port.ty.span));
        }

        let renamed = PortNames::read(&port.attributes, ty, names)?;
        let (name, at) = renamed
            .own
            .unwrap_or((port.name.value.clone(), port.name.span));
        let (first_input, first_output) = (inputs.len(), outputs.len());
        let mut flattened = Flattened {
            inputs: &mut inputs,
            outputs: &mut outputs,
        };
        let written = port.name.value.as_str();
        let shape = match ty.is_interface() {
            true => {
                let view = if input { ty.flip() } else { ty };
                let fields = &renamed.fields;
                flattened.interface(view, name.as_str(), written, port_domain, &domains, fields)
            }
            false => flattened.leaf(!input, name.as_str(), written, ty, port_domain),
        };

        let added = inputs[first_input..].iter().chain(&outputs[first_output..]);
        for flattened in added {
            if let Some(first) = seen.insert(flattened.name.clone(), at) {
                return Err(duplicate(&flattened.name, first, at));
            }
        }
        let attributes = verilog_attribute::read(&port.attributes, names)?;
        if !attributes.is_empty() {
            let added = inputs[first_input..]
                .iter_mut()
                .chain(&mut outputs[first_output..]);
            for flattened in added {
                flattened.attributes = attributes.clone();
            }
        }
        ports.push(DeclaredPort {
            name: port.name.value.clone(),
            input,
            shape,
        });
    }

    let latency = match pipeline {
        Some(pipeline) => Some(pipeline::latency(pipeline, names)?),
        None => None,
    };
    Ok(Signature {
        inputs,
        outputs,
        clocks,
        inouts,
        ports,
        latency,
        takes_default: takes_default.get(),
    })
}

/// `NotAValue` for `inout` port `name` used as a value or assigned.
fn inout_value(name: &ast::Ident) -> ElabError {
    let kind = ElabErrorKind::NotAValue {
        name: name.value.clone(),
        what: error::Valueless::Inout,
    };
    error(kind, name.span)
}

/// How messages name a clock or reset: `clock`.
fn signal_name(signal: ClockSignal) -> &'static str {
    match signal {
        ClockSignal::Clock => "clock",
        ClockSignal::Reset => "reset",
    }
}

/// `InvalidDirection` for `inout` port `port`, whose type, `found`, is not `bool` or `u<N>`.
fn inout_type(port: &ast::Port, found: Symbol) -> ElabError {
    let problem = DirectionProblem::Type {
        port: port.name.value.clone(),
        found,
    };
    error(ElabErrorKind::InvalidDirection(problem), port.ty.span)
}

/// The name `path` is, where only a local name may be written, such as
/// an assignment target. A qualified path is `NotAssignable`.
fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single().ok_or_else(|| {
        let written = crate::resolve::path_text(&path.segments);
        error(ElabErrorKind::NotAssignable(written), path.span)
    })
}

fn is_next(field: &ast::FieldName) -> bool {
    matches!(field, ast::FieldName::Named(name) if name.as_str() == "next")
}

impl<'a> Lowerer<'a, '_> {
    /// The module's default domain, for something that is in it.
    fn default_domain(&self) -> DomainId {
        self.takes_default.set(true);
        self.domain
    }

    /// Adds a node. In a pipeline, its operands are first aligned to its stage.
    fn push(&mut self, kind: NodeKind, width: u32, span: Span) -> NodeId {
        let (kind, stage) = self.align_operands(kind);
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            kind,
            width,
            span,
            name: None,
            generated: false,
            pinned: false,
            domain: None,
            iteration: Vec::new(),
            label: None,
            attributes: Vec::new(),
        });
        self.record_stage(id, stage);
        id
    }

    /// The values of the `for` loops around the code being lowered, outermost first.
    fn iteration(&self) -> Vec<BigInt> {
        match &self.pipeline {
            Some(pipeline) if !self.isolated() => pipeline.iteration.clone(),
            _ => self.module.iteration(self.current),
        }
    }

    /// Records `node`, a condition, arm test or guard of an `if` or `match`,
    /// where the code being lowered runs.
    fn decide(&mut self, node: NodeId, span: Span) {
        let (node, path) = self.aligned_path(node);
        self.decisions.push(Decision { node, path, span });
    }

    /// Runs `lower` where `condition` holds `value`.
    fn on_path<T>(
        &mut self,
        condition: NodeId,
        value: bool,
        lower: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.path.push((condition, value));
        let lowered = lower(self);
        self.path.pop();
        lowered
    }

    /// The id node labels name enum `ty` by.
    fn enumeration(&mut self, ty: Ty) -> EnumId {
        let elaborator = &mut *self.elaborator;
        if let Some(&id) = elaborator.enum_ids.get(&ty) {
            return id;
        }
        let definition = ty.as_enum().expect("an enum type");
        let item = definition.origin.item.clone();
        let name = item.as_str().rsplit("::").next().unwrap_or_default();
        let prefix = format!("{}{name}", name.len());
        let arguments = definition
            .mangled
            .as_str()
            .strip_prefix(&prefix)
            .expect("a mangled name starts with the item's name")
            .to_string();
        let id = EnumId(elaborator.enums.len() as u32);
        elaborator.enums.push(ir::Enum {
            name: Symbol::from(name),
            item,
            arguments,
            variants: definition
                .variants
                .iter()
                .map(|variant| (variant.name.clone(), variant.tag.clone()))
                .collect(),
        });
        elaborator.enum_ids.insert(ty, id);
        id
    }

    /// The tag of variant `index` of enum `ty`, a labelled `Const`.
    fn push_tag(&mut self, ty: Ty, index: usize, span: Span) -> NodeId {
        let enumeration = self.enumeration(ty);
        let tag = self.elaborator.enums[enumeration.0 as usize].variants[index]
            .1
            .clone();
        let node = self.push_const(tag, span);
        self.nodes[node.0 as usize].label = Some(Label::Variant {
            enumeration,
            variant: index as u32,
        });
        node
    }

    /// The tag of `value`, of enum type: a labelled `Slice`, or the value
    /// itself for an enum without a payload.
    fn tag_of(&mut self, value: Value, span: Span) -> Value {
        let definition = value.ty.as_enum().expect("an enum type");
        let tag = self.slice(
            value,
            definition.payload_width(),
            Ty::U(definition.tag_width),
            span,
        );
        if tag.node != value.node {
            let enumeration = self.enumeration(value.ty);
            self.nodes[tag.node.0 as usize].label = Some(Label::Tag(enumeration));
        }
        tag
    }

    /// Whether `node` is the constant 1 of one bit.
    fn is_true(&self, node: NodeId) -> bool {
        match self.nodes[node.0 as usize].kind {
            NodeKind::Const(constant) => {
                self.constants[constant.0 as usize] == Bits::from_bool(true)
            }
            _ => false,
        }
    }

    /// Bits `lo .. lo + width` of `node`: `node` itself where that is all of it.
    fn bits_of(&mut self, node: NodeId, lo: u32, width: u32, span: Span) -> NodeId {
        match lo == 0 && width == self.nodes[node.0 as usize].width {
            true => node,
            false => self.push(NodeKind::Slice { value: node, lo }, width, span),
        }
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

    /// The compile-time names visible here. A function body sees its
    /// parameters, its locals and the file's items, never the module's names.
    fn names(&self) -> Names<'_> {
        let isolated = self.isolated();
        Names {
            params: match &self.function {
                Some(called) => &called.params,
                None => &self.params,
            },
            domains: &self.elaborator.domains,
            constants: &self.elaborator.constants,
            resolver: self.elaborator.resolver,
            file: self.file,
            types: &self.elaborator.types,
            functions: &self.elaborator.functions,
            module: (!isolated).then_some(&self.module),
            scope: if isolated { BODY } else { self.current },
            comb: self.comb.as_ref(),
            locals: &self.locals,
            block: None,
            budget: &self.budget,
            owner: &self.written,
        }
    }

    /// Opens a scope for block-local names: a scope of the `comb` block being
    /// lowered, else part of `locals`. Returns what `close_locals` needs.
    fn open_locals(&mut self) -> usize {
        match &mut self.comb {
            Some(comb) => {
                comb.scopes.push(HashMap::new());
                comb.scopes.len()
            }
            None => self.locals.len(),
        }
    }

    /// Closes the scope `open_locals` opened, which returned `mark`.
    fn close_locals(&mut self, mark: usize) {
        match &mut self.comb {
            Some(comb) => comb.scopes.truncate(mark - 1),
            None => self.locals.truncate(mark),
        }
    }

    /// Records that the block local declared at `name` holds `value`.
    fn read_local(&mut self, name: Span, value: Value) {
        if facts::recording() {
            self.read_values.push((name, value));
        }
    }

    /// Binds `name` to `local` in the innermost scope of block-local names.
    fn bind_local(&mut self, name: Symbol, local: Local) {
        match &mut self.comb {
            Some(comb) => {
                let scope = comb.scopes.last_mut().expect("a block is open");
                scope.insert(name, local);
            }
            None => self.locals.push((name, local)),
        }
    }

    /// Checks the declaration of `name` for reads, as `reads` tells them,
    /// unless `allowed` or its name starts with `_`.
    fn check_unused(&mut self, kind: SignalKind, name: &ast::Ident, allowed: bool, reads: Reads) {
        if allowed || !checked_name(&name.value) {
            return;
        }
        let (warning, ineffective) = unused_signal(kind, &name.value, name.span);
        self.elaborator.usage.add(warning, Some(ineffective), reads);
    }

    /// Binds block-local `let` `name` to the hardware value `value`. One of
    /// a `comb` block or a pipeline's body is checked for reads, unless
    /// `allowed` or its name starts with `_`.
    fn bind_let(&mut self, name: &ast::Ident, value: Value, allowed: bool) {
        let local = match self.tracks_lets() && !allowed && checked_name(&name.value) {
            true => Local::Let(value, self.track_let(name)),
            false => Local::Value(value),
        };
        self.bind_local(name.value.clone(), local);
    }

    /// Whether the `let`s being lowered are checked for reads: those of a
    /// `comb` block or a pipeline's body, outside the functions it calls.
    fn tracks_lets(&self) -> bool {
        !self.isolated() && (self.comb.is_some() || self.pipeline.is_some())
    }

    /// Starts checking block-local `let` `name` for reads. Returns its index.
    fn track_let(&mut self, name: &ast::Ident) -> usize {
        self.local_lets.push((name.clone(), Cell::new(false)));
        self.local_lets.len() - 1
    }

    /// Records that the expression at `at` reads block-local `let` `index`,
    /// unless `at` is the name a `comb` block is storing into part of.
    fn read_let(&self, index: usize, at: Span) {
        if self.store_root != Some(at) {
            self.local_lets[index].1.set(true);
        }
    }

    /// Checks the block-local `let`s tracked from `mark` on.
    fn settle_lets(&mut self, mark: usize) {
        for (name, read) in self.local_lets.split_off(mark) {
            let (warning, _) = unused_signal(SignalKind::Signal, &name.value, name.span);
            self.elaborator
                .usage
                .add(warning, None, Reads::Known(read.get()));
        }
    }

    /// Records `failure` as an error of the instance, unless it follows
    /// from one already reported: a `Reported`, or an unknown name the
    /// instance has reported.
    fn record(&mut self, failure: ElabError) {
        self.failed = true;
        match &failure.kind {
            ElabErrorKind::Reported => {}
            ElabErrorKind::UnknownName(name) if !self.unknown.insert(name.clone()) => {}
            _ => self.elaborator.errors.push(failure),
        }
    }

    /// Runs `lower`, which lowers one part of the module body. Its error is
    /// recorded, unless it looked up a failed name, the state it leaves is
    /// undone, and the value-less `let`s it declared are not checked for
    /// drivers. Fails only with an error that stops the instance.
    fn recover<T>(
        &mut self,
        lower: impl FnOnce(&mut Self) -> ElabResult<T>,
    ) -> ElabResult<Option<T>> {
        let current = self.current;
        let path = self.path.len();
        let locals = self.locals.len();
        let inferred = self.inferred.len();
        let inferred_interfaces = self.inferred_interfaces.len();
        let let_stack = self.let_stack.len();
        let slots = self.let_slots.len();
        let depth = self.budget.depth();
        let loop_span = self.loop_span;
        let outside = (
            self.comb.is_none(),
            self.function.is_none(),
            self.pipeline.is_none(),
        );
        let touched = self.touched.replace(false);

        let lowered = lower(self);
        let inner = self.touched.replace(touched);
        let failure = match lowered {
            Ok(value) => {
                // The enclosing part has read what this part read.
                self.touched.set(touched || inner);
                return Ok(Some(value));
            }
            Err(failure) if failure.stops() => return Err(failure),
            Err(_) if inner => reported(Span::command_line()),
            Err(failure) => failure,
        };
        self.current = current;
        self.path.truncate(path);
        self.locals.truncate(locals);
        self.inferred.truncate(inferred);
        self.inferred_interfaces.truncate(inferred_interfaces);
        self.let_stack.truncate(let_stack);
        self.budget.set_depth(depth);
        self.loop_span = loop_span;
        if outside.0 {
            self.comb = None;
        }
        if outside.1 {
            self.function = None;
        }
        if outside.2 {
            self.pipeline = None;
        }
        for slot in &self.let_slots[slots..] {
            self.undriven.insert(root_name(&slot.name));
        }
        self.record(failure);
        Ok(None)
    }

    /// Marks what `statement`, which has an error, declares and drives: its
    /// names are failed, and the signals it assigns or connects, or passes
    /// to an instance, are not checked for drivers.
    fn fail_statement(&mut self, statement: Statement) {
        let mut declared = Vec::new();
        let mut driven = Vec::new();
        match statement {
            Statement::Stmt(statement) => statement_names(statement, &mut declared, &mut driven),
            Statement::Tail(tail) => expr_names(tail, &mut driven),
        }
        for name in declared {
            self.fail_name(name);
        }
        self.undriven.extend(driven);
    }

    /// Marks the signals `arguments`, the arguments of an instance whose
    /// connection has an error, name as not checked for drivers.
    fn fail_arguments(&mut self, arguments: &[ast::Argument]) {
        let mut driven = Vec::new();
        for argument in arguments {
            expr_names(&argument.value, &mut driven);
        }
        self.undriven.extend(driven);
    }

    /// Makes `name`, declared by a statement with an error, a failed name
    /// in the current scope, unless another declaration has it there.
    fn fail_name(&mut self, name: &ast::Ident) {
        match self.definition(&name.value) {
            Some(span) if span != name.span => {}
            _ => {
                let scope = &mut self.scopes[self.current.0];
                scope.definitions.insert(name.value.clone(), name.span);
                scope.bindings.insert(name.value.clone(), Binding::Failed);
            }
        }
    }

    /// Whether `signal` is checked for drivers: no statement with an error assigns it.
    fn drivers_checked(&self, signal: &Signal) -> bool {
        !self.undriven.contains(&root_name(&signal.name))
    }

    /// Whether an instance elaborated so far has an error.
    fn has_broken_instance(&self) -> bool {
        self.instances.iter().any(|slot| {
            slot.module
                .is_some_and(|id| self.elaborator.broken[id.0 as usize])
        })
    }

    /// The error for assigning to `name`, which is neither an output nor a value-less `let`.
    fn assignment_error(&self, name: &ast::Ident) -> ElabError {
        if let Some(Binding::Inout(_)) = self.binding(&name.value) {
            return inout_value(name);
        }
        let defined = self.binding(&name.value).is_some() || self.names().is_comptime(&name.value);
        let kind = if defined {
            ElabErrorKind::NotAssignable(name.value.clone())
        } else {
            ElabErrorKind::UnknownName(name.value.clone())
        };
        error(kind, name.span)
    }

    /// Claims the current scope's `const` names. Each is evaluated on entering the scope.
    fn declare_constants(&mut self, statements: &[ast::Stmt]) -> ElabResult<()> {
        for statement in statements {
            let StmtKind::Const(constant) = &statement.kind else {
                continue;
            };
            self.recover(|lowerer| {
                lowerer.reserve(&constant.name)?;
                check_item_name(&constant.name, lowerer.elaborator.resolver, lowerer.file)
            })?;
        }
        Ok(())
    }

    /// Claims `name` in the current scope. It may not repeat a name of an
    /// enclosing or nested one, nor be a reserved word.
    fn reserve(&mut self, name: &ast::Ident) -> ElabResult<()> {
        check_reserved_word(name)?;
        let inner = self.scopes[self.current.0].inner.get(&name.value).copied();
        if let Some(previous) = self.definition(&name.value).or(inner) {
            return Err(duplicate(&name.value, previous, name.span));
        }

        self.scopes[self.current.0]
            .definitions
            .insert(name.value.clone(), name.span);
        for scope in self.module.chain(self.current).skip(1) {
            let inner = &mut self.scopes[scope.0].inner;
            inner.entry(name.value.clone()).or_insert(name.span);
        }
        Ok(())
    }

    fn define(&mut self, name: &ast::Ident, binding: Binding) -> ElabResult<()> {
        self.reserve(name)?;
        self.scopes[self.current.0]
            .bindings
            .insert(name.value.clone(), binding);
        Ok(())
    }

    /// What `name` is bound to in the current scope or one enclosing it.
    /// A function body sees none of the module's names.
    fn binding(&self, name: &Symbol) -> Option<Binding> {
        if self.isolated() {
            return None;
        }
        let binding = self
            .module
            .chain(self.current)
            .find_map(|scope| self.scopes[scope.0].bindings.get(name).copied());
        if let Some(Binding::Failed) = binding {
            self.touched.set(true);
        }
        binding
    }

    /// Where `name` is defined in the current scope or one enclosing it.
    fn definition(&self, name: &Symbol) -> Option<Span> {
        self.module
            .chain(self.current)
            .find_map(|scope| self.scopes[scope.0].definitions.get(name).copied())
    }

    /// Gives `node` its source name, or the name pinned for it, and the
    /// values of the loops around the current scope.
    fn name_node(&mut self, node: NodeId, name: &Symbol) {
        let iteration = self.module.iteration(self.current);
        let pinned = self.take_pin(name, None);
        let attributes = self.take_attributes(name);
        let node = &mut self.nodes[node.0 as usize];
        node.attributes = attributes;
        node.pinned = pinned.is_some();
        node.name = Some(pinned.unwrap_or_else(|| name.clone()));
        node.iteration = iteration;
    }

    /// The output or value-less `let` that `name` refers to.
    fn driven(&self, name: &Symbol) -> Option<Target> {
        if self.isolated() {
            return None;
        }
        if let Some(Binding::Slot(index)) = self.binding(name) {
            return Some(Target::Let(index));
        }
        self.outputs
            .iter()
            .position(|slot| slot.signal.name == *name)
            .map(Target::Output)
    }

    /// The output or value-less `let` that `target` names.
    fn signal(&self, target: Target) -> &Signal {
        match target {
            Target::Output(index) => &self.outputs[index].signal,
            Target::Let(index) => &self.let_slots[index],
            Target::Next(_) | Target::Local | Target::Write(..) => {
                unreachable!("not an output or a `let`")
            }
        }
    }

    fn signal_mut(&mut self, target: Target) -> &mut Signal {
        match target {
            Target::Output(index) => &mut self.outputs[index].signal,
            Target::Let(index) => &mut self.let_slots[index],
            Target::Next(_) | Target::Local | Target::Write(..) => {
                unreachable!("not an output or a `let`")
            }
        }
    }

    fn declare(&mut self, statement: &'a ast::Stmt) -> ElabResult<()> {
        if let StmtKind::Mem { name, ty, init } = &statement.kind {
            return self.declare_memory(statement, name, ty, init.as_ref());
        }
        let attributes = &statement.attributes;
        match &statement.kind {
            StmtKind::Reg { init: Some(_), .. } => {
                check_names(attributes, &["name", "reset", "allow", "verilog"])?
            }
            StmtKind::Reg { .. } | StmtKind::Let { .. } => {
                check_names(attributes, &["name", "allow", "verilog"])?
            }
            _ => check_attributes(attributes, &[], &[])?,
        }
        let allowed = allows_unused(attributes)?;
        match &statement.kind {
            StmtKind::Reg { name, ty, init } => {
                self.request_pin(attributes, name)?;
                self.request_attributes(attributes, &[name], name.span)?;
                self.declare_register(statement, name, ty, init)?;
                let Some(Binding::Value(register)) = self.binding(&name.value) else {
                    unreachable!("a register is bound to its node");
                };
                let reads = Reads::Nodes(vec![register.node]);
                self.check_unused(SignalKind::Signal, name, allowed, reads);
                Ok(())
            }
            StmtKind::Let { pattern, ty, value } => {
                let name = match &pattern.kind {
                    ast::PatternKind::Path(path) if path.as_single().is_some() => {
                        single_name(path)?
                    }
                    _ => {
                        Lowerer::reject_destructured_pin(attributes, pattern)?;
                        let mut bound = Vec::new();
                        pattern_names(pattern, &mut bound);
                        self.request_attributes(attributes, &bound, pattern.span)?;
                        let value = value.as_ref().expect("the parser requires a value");
                        return self.declare_destructured(pattern, ty.as_ref(), value, allowed);
                    }
                };
                self.request_pin(attributes, name)?;
                self.request_attributes(attributes, &[name], name.span)?;

                let Some(value) = value else {
                    return self.declare_valueless(name, ty.as_ref(), allowed);
                };

                if let ExprKind::Call { arguments, .. } = &value.kind
                    && let Some(module) = self.module_callee(value)
                {
                    // An annotation is the type of the single output.
                    let annotation = ty.as_ref().map(|ty| self.let_type(ty)).transpose()?;
                    let partial = self.explicit_arguments(module)?;
                    if self.infers_from_inputs(module, &partial) {
                        let open = partial.first_open().expect("an open parameter");
                        let index = self.deferred.len();
                        self.deferred.push(DeferredInstance {
                            callee: module,
                            name,
                            arguments,
                            span: value.span,
                            scope: self.current,
                            open,
                            annotation,
                            state: DeferredState::Pending(partial),
                        });
                        return self.define(name, Binding::Deferred(index));
                    }
                    let expected = annotation.map(|(ty, _)| ty);
                    let instance = self.create_with(
                        module,
                        partial,
                        Some(name),
                        value.span,
                        arguments,
                        expected,
                    )?;
                    if let Some(annotation) = annotation {
                        self.check_annotation(instance, annotation, name, value.span)?;
                    }
                    let connection = (instance, arguments.as_slice(), value.span, self.current);
                    self.connections.push(connection);
                    return self.define(name, Binding::Instance(instance));
                }

                let index = self.lets.len();
                self.lets.push(PendingLet {
                    name,
                    ty: ty.as_ref(),
                    value,
                    state: LetState::Pending,
                    scope: self.current,
                    allowed,
                });
                self.define(name, Binding::Let(index))
            }

            _ => Ok(()),
        }
    }

    /// `let pattern = value;`: each name the pattern binds is lowered when first read.
    fn declare_destructured(
        &mut self,
        pattern: &'a ast::Pattern,
        ty: Option<&'a ast::Type>,
        value: &'a ast::Expr,
        allowed: bool,
    ) -> ElabResult<()> {
        let index = self.destructured.len();
        self.destructured.push(Destructured {
            pattern,
            ty,
            value,
            scope: self.current,
            state: PatternState::Pending,
            allowed,
        });

        let mut bound = Vec::new();
        pattern_names(pattern, &mut bound);
        for name in bound {
            self.define(name, Binding::Part(index))?;
        }
        Ok(())
    }

    /// `let name: T;`: a placeholder wire, split per part if driven one part at a time.
    fn declare_valueless(
        &mut self,
        name: &ast::Ident,
        ty: Option<&ast::Type>,
        allowed: bool,
    ) -> ElabResult<()> {
        let Some(ty) = ty else {
            unreachable!("the parser requires a type or a value");
        };
        let fields = self.let_slots.len();
        if self.declare_bundle(name, ty)? {
            let attributes = self.take_attributes(&name.value);
            for slot in &self.let_slots[fields..] {
                self.nodes[slot.wire.node.0 as usize].attributes = attributes.clone();
            }
            let nodes = self.let_slots[fields..].iter().map(|slot| slot.wire.node);
            let reads = Reads::Nodes(nodes.collect());
            self.check_unused(SignalKind::Signal, name, allowed, reads);
            return Ok(());
        }
        let index = self.let_slots.len();
        self.define(name, Binding::Slot(index))?;

        let (ty, domain) = self.let_type(ty)?;
        let wire = self.push_placeholder_wire(ty, name.span);
        self.name_node(wire.node, &name.value);
        if let Some(domain) = domain {
            self.domain_pins
                .insert(wire.node, domain::Pin::new(domain, name, None));
        }

        self.let_slots.push(Signal {
            name: name.value.clone(),
            wire,
            drivers: Drivers::default(),
            span: name.span,
        });
        self.split_elements(Target::Let(index));

        // A `let` driven one element at a time is read through its elements.
        let elements = self.let_slots[index].drivers.elements.iter().flatten();
        let parts = elements.map(|&(element, _)| element);
        let reads = Reads::Nodes(std::iter::once(wire.node).chain(parts).collect());
        self.check_unused(SignalKind::Signal, name, allowed, reads);
        Ok(())
    }

    /// A field of a bundle: a value-less `let` of type `ty`, named `name`
    /// in Verilog and `written` in messages, driven whole.
    fn bundle_signal(&mut self, ty: Ty, name: &str, written: &str, span: Span) -> Target {
        let wire = self.push_placeholder_wire(ty, span);
        let iteration = self.module.iteration(self.current);
        let node = &mut self.nodes[wire.node.0 as usize];
        node.name = Some(Symbol::from(name));
        node.iteration = iteration;
        self.let_slots.push(Signal {
            name: Symbol::from(written),
            wire,
            drivers: Drivers::default(),
            span,
        });
        Target::Let(self.let_slots.len() - 1)
    }

    fn declare_register(
        &mut self,
        statement: &ast::Stmt,
        name: &ast::Ident,
        ty: &ast::Type,
        init: &Option<ast::Expr>,
    ) -> ElabResult<()> {
        let (ty, domain) = self.domain_type(ty)?;
        let init = match init {
            Some(init) => {
                let bits = constant(init, ty, self.names())?;
                Some(self.add_constant(bits))
            }
            None => None,
        };

        // Reads itself as `next`, so it holds unless `.next` is assigned.
        let node = NodeId(self.nodes.len() as u32);
        self.push(
            NodeKind::Reg {
                domain,
                init,
                next: node,
                reset: None,
            },
            ty.width(),
            statement.span,
        );
        self.name_node(node, &name.value);
        self.define(name, Binding::Value(Value { node, ty }))
    }

    fn connect(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        match &statement.kind {
            StmtKind::Reg { name, .. } => self.connect_reset(&statement.attributes, name),
            StmtKind::Mem { .. } | StmtKind::Let { .. } | StmtKind::Const(_) | StmtKind::Empty => {
                Ok(())
            }
            StmtKind::Assign { target, value } => self.lower_assign(target, value),
            StmtKind::Connect { left, right } => self.lower_connect(left, right, statement.span),
            StmtKind::Expr(expr) => self.connect_expr(expr),
            StmtKind::Return(_) => Err(error(ElabErrorKind::ReturnOutsideFunction, statement.span)),
            StmtKind::Assertion {
                kind,
                condition,
                message,
            } => self.lower_assertion(*kind, condition, message.as_ref()),
            StmtKind::Stage => Err(error(ElabErrorKind::StageOutsidePipeline, statement.span)),
            StmtKind::For { .. } => unreachable!("`for` statements are expanded before lowering"),
        }
    }

    /// A block-like statement in a module body, or a module call.
    fn connect_expr(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        if let ExprKind::Call { arguments, .. } = &expr.kind
            && let Some(module) = self.module_callee(expr)
        {
            self.instantiate_call(module, arguments, expr.span, None)?;
            return Ok(());
        }
        if self.is_memory_write(expr) {
            return self.lower_memory_write(expr);
        }
        if self.is_memory_read(expr) || self.pipeline_callee(expr).is_some() {
            self.lower_expr(expr, None)?;
            return Ok(());
        }
        match &expr.kind {
            ExprKind::Comb(block) => self.lower_comb(block, expr.span),
            ExprKind::Call { callee, .. }
                if matches!(self.function_callee(callee), Ok(Some(_))) =>
            {
                self.lower_statement_expr(expr)
            }
            ExprKind::If { .. } | ExprKind::Match { .. } => {
                unreachable!("`if` and `match` statements are expanded before lowering")
            }
            ExprKind::Block(block) => {
                self.run_branch(block, false)?;
                Ok(())
            }
            _ => {
                function::check_expression_statement(expr)?;
                self.lower_statement_expr(expr)
            }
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

    /// Makes `next` the value `register` takes at its domain's edge.
    fn set_next(&mut self, register: NodeId, next: NodeId) {
        let NodeKind::Reg { next: slot, .. } = &mut self.nodes[register.0 as usize].kind else {
            unreachable!("only registers have a next value");
        };
        *slot = next;
        if let Some(wire) = self.next_wires.get(&register) {
            self.nodes[wire.node.0 as usize].kind = NodeKind::Wire { driver: next };
        }
    }

    /// The wire carrying `register`'s final next value, read at `span`.
    fn next_wire(&mut self, register: Value, span: Span) -> Value {
        if let Some(&wire) = self.next_wires.get(&register.node) {
            return wire;
        }
        let NodeKind::Reg { next, .. } = self.nodes[register.node.0 as usize].kind else {
            unreachable!("only registers have a next value");
        };
        let wire = self.push_value(NodeKind::Wire { driver: next }, register.ty, span);
        self.next_wires.insert(register.node, wire);
        wire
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

    /// The hardware value `name` refers to: a local of the `comb` block being
    /// lowered, another local, or a name of the module.
    fn lookup(&mut self, name: &ast::Ident) -> ElabResult<Value> {
        if let Some(value) = self.lookup_comb(name)? {
            return Ok(value);
        }
        let local = self
            .locals
            .iter()
            .rev()
            .find(|(bound, _)| *bound == name.value);
        match local {
            Some(&(_, Local::Value(value))) => return Ok(self.read_in_stage(value)),
            Some(&(_, Local::Let(value, index))) => {
                self.read_let(index, name.span);
                return Ok(self.read_in_stage(value));
            }
            _ => {}
        }
        match self.binding(&name.value) {
            Some(Binding::Value(value)) => Ok(value),
            Some(Binding::Let(index)) => self.force_let(index),
            Some(Binding::Slot(index)) => Ok(self.let_slots[index].wire),
            None => Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            )),
            Some(Binding::Instance(index)) => self.instance_value(index, name.span),
            Some(Binding::Deferred(index)) => {
                let index = self.force_deferred(index)?;
                self.instance_value(index, name.span)
            }
            Some(Binding::Part(index)) => self.force_part(index, &name.value),
            Some(Binding::Memory(index)) => Err(self.memory_value(index, name.span)),
            Some(Binding::Interface(index)) => {
                Err(not_a_value(self.interfaces[index].ty, name.span))
            }
            Some(Binding::Inout(_)) => Err(inout_value(name)),
            Some(Binding::Failed) => Err(reported(name.span)),
        }
    }

    /// Records the facts of each name the module declares and each field
    /// it reads, once domains are inferred and instances elaborated.
    fn record_facts(&self) {
        for scope in &self.scopes {
            for (name, binding) in &scope.bindings {
                if let Some(&span) = scope.definitions.get(name)
                    && let Some(fact) = self.binding_fact(name, *binding)
                {
                    facts::record(span, fact);
                }
            }
        }
        for &(span, value) in &self.read_values {
            facts::record(span, self.value_fact(value));
        }
        for &(span, ty) in &self.slot_types {
            let fact = self.type_fact(ty, Some(ty.width()), None, facts::methods(ty, false));
            facts::record(span, fact);
        }
    }

    /// The fact of the value `name` is bound to.
    fn binding_fact(&self, name: &Symbol, binding: Binding) -> Option<facts::Fact> {
        let value = match binding {
            Binding::Value(value) => value,
            Binding::Let(index) => match self.lets[index].state {
                LetState::Done(value) => value,
                _ => return None,
            },
            Binding::Slot(index) => self.let_slots[index].wire,
            Binding::Part(index) => match &self.destructured[index].state {
                PatternState::Done(values) => *values.get(name)?,
                _ => return None,
            },
            Binding::Instance(index) => return Some(self.instance_fact(index)),
            Binding::Deferred(index) => match self.deferred[index].state {
                DeferredState::Done(instance) => return Some(self.instance_fact(instance)),
                _ => return None,
            },
            Binding::Memory(index) => {
                let ty = self.memories[index].ty;
                return Some(self.type_fact(ty, None, None, &facts::MEMORY));
            }
            Binding::Interface(index) => {
                let ty = self.interfaces[index].ty;
                return Some(self.type_fact(ty, None, None, &[]));
            }
            Binding::Inout(index) => {
                let ty = self.inouts[index].0;
                return Some(self.type_fact(ty, Some(ty.width()), None, &[]));
            }
            Binding::Failed => return None,
        };
        Some(self.value_fact(value))
    }

    fn value_fact(&self, value: Value) -> facts::Fact {
        let node = &self.nodes[value.node.0 as usize];
        let register = matches!(node.kind, NodeKind::Reg { .. });
        let width = (!value.ty.is_interface()).then(|| value.ty.width());
        let methods = facts::methods(value.ty, register);
        self.type_fact(value.ty, width, node.domain, methods)
    }

    fn type_fact(
        &self,
        ty: Ty,
        width: Option<u32>,
        domain: Option<DomainId>,
        methods: &'static [&'static str],
    ) -> facts::Fact {
        let resolver = self.elaborator.resolver;
        let named = |ty: Ty| {
            ty.origin()
                .and_then(|(key, _)| resolver.by_key(&key))
                .map(|item| resolver.item(item).at.2)
        };
        let mut element = ty;
        while let Some(array) = element.as_array() {
            element = array.element;
        }
        facts::Fact {
            instance: self.written.clone(),
            ty: ty.to_string(),
            width,
            domain: domain.map(|domain| self.elaborator.domains.get(domain).name.clone()),
            item: named(ty),
            element: (element != ty).then(|| named(element)).flatten(),
            methods,
            value: None,
        }
    }

    fn instance_fact(&self, index: usize) -> facts::Fact {
        let slot = &self.instances[index];
        facts::Fact {
            instance: self.written.clone(),
            ty: slot.module_name.to_string(),
            width: None,
            domain: None,
            item: slot
                .module
                .map(|module| self.elaborator.spans[module.0 as usize]),
            element: None,
            methods: &[],
            value: None,
        }
    }

    /// Whether `expr` names a register, whose `.next` is its next value rather than a field.
    fn is_register(&self, expr: &ast::Expr) -> bool {
        let ExprKind::Path(path) = &expr.kind else {
            return false;
        };
        path.as_single().is_some_and(|name| {
            matches!(
                self.binding(&name.value),
                Some(Binding::Value(value))
                    if matches!(self.nodes[value.node.0 as usize].kind, NodeKind::Reg { .. })
            )
        })
    }

    fn force_let(&mut self, index: usize) -> ElabResult<Value> {
        let pending = self.lets[index];
        match pending.state {
            LetState::Done(wire) => return Ok(wire),
            LetState::InProgress { wire: Some(wire) } => return Ok(wire),
            LetState::InProgress { wire: None } => return Err(self.let_loop(index)),
            LetState::Failed => return Err(reported(pending.name.span)),
            LetState::Pending => {}
        }

        let outer = std::mem::replace(&mut self.current, pending.scope);
        let lowered = self.lower_let(index, pending);
        self.current = outer;
        if lowered.is_err() {
            self.lets[index].state = LetState::Failed;
        }
        lowered
    }

    /// Lowers pending let `index`, whose scope `force_let` has entered.
    fn lower_let(&mut self, index: usize, pending: PendingLet<'a>) -> ElabResult<Value> {
        let (wire, domain) = match pending.ty {
            Some(ty) => {
                let (ty, domain) = self.let_type(ty)?;
                (
                    Some(self.push_placeholder_wire(ty, pending.name.span)),
                    domain,
                )
            }
            None => (None, None),
        };
        self.lets[index].state = LetState::InProgress { wire };
        self.let_stack.push(index);

        // Module-level names don't see the locals around the read.
        let comb = self.comb.take();
        let locals = std::mem::take(&mut self.locals);
        let path = std::mem::take(&mut self.path);
        let value = self.lower_expr(pending.value, wire.map(|wire| wire.ty));
        self.comb = comb;
        self.locals = locals;
        self.path = path;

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

        self.name_node(wire.node, &pending.name.value);
        let reads = Reads::Nodes(vec![wire.node]);
        self.check_unused(SignalKind::Signal, pending.name, pending.allowed, reads);
        if let Some(domain) = domain {
            let pin = domain::Pin::new(domain, pending.name, Some(pending.value.span));
            self.domain_pins.insert(wire.node, pin);
        }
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

    fn claim_driver(&mut self, target: Target, name: &ast::Ident, span: Span) -> ElabResult<()> {
        let first = match target {
            Target::Output(_) | Target::Let(_) => {
                let drivers = &mut self.signal_mut(target).drivers;
                let first = drivers.first();
                if first.is_none() {
                    drivers.whole = Some(span);
                }
                first
            }
            Target::Next(register) => self.assigned_next.insert(register, span),
            Target::Local | Target::Write(..) => {
                unreachable!("block-local lets and write ports have no driver to claim")
            }
        };

        match first {
            Some(_) if self.undriven.contains(&name.value) => Ok(()),
            Some(first) => Err(
                error(ElabErrorKind::MultipleDrivers(name.value.clone()), span)
                    .with_label(first, "first driven here"),
            ),
            None => Ok(()),
        }
    }

    fn lower_assign(&mut self, target: &ast::Expr, value: &ast::Expr) -> ElabResult<()> {
        // An interface field is driven whole.
        if let Some((member, name, root)) = self.member_root(target)? {
            if !std::ptr::eq(root, target) {
                return Err(error(ElabErrorKind::NotAssignable(name), target.span));
            }
            return self.assign_member(member, name, target.span, |lowerer, ty| {
                let driver = lowerer.lower_expr(value, Some(ty))?;
                lowerer.expect_type(driver, ty, value.span)?;
                Ok(driver)
            });
        }
        match &target.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                let Some(driven) = self.driven(&name.value) else {
                    return Err(self.assignment_error(name));
                };

                self.claim_driver(driven, name, target.span)?;

                let wire = self.signal(driven).wire;
                let driver = self.lower_expr(value, Some(wire.ty))?;
                self.expect_type(driver, wire.ty, value.span)?;
                self.nodes[wire.node.0 as usize].kind = NodeKind::Wire {
                    driver: driver.node,
                };
                Ok(())
            }
            ExprKind::Field { value: base, field } => {
                if let Some((driven, name)) = self.element_target(base) {
                    let projection = Projection::Field(field);
                    return self.lower_element_assign(driven, name, projection, value, target.span);
                }
                self.check_nested_part(target)?;

                let ExprKind::Path(path) = &base.kind else {
                    if let Some(register) = self.next_register(base) {
                        let projection = Projection::Field(field);
                        return self.lower_next_part_assign(target, register, projection, value);
                    }
                    return Err(self.part_assignment_error(target));
                };
                if self.is_instance(base) {
                    return Err(self.field_assignment_error(target));
                }

                let name = single_name(path)?;
                if !(is_next(&field.value) && self.is_register(base)) {
                    // Signals with parts are split, so this one's type has no such field.
                    if let Some(driven) = self.driven(&name.value) {
                        self.part(self.signal(driven).wire.ty, field)?;
                    }
                    return Err(self.part_assignment_error(target));
                }
                let register = self.lookup(name)?;

                self.claim_driver(Target::Next(register.node), name, target.span)?;

                let next = self.lower_expr(value, Some(register.ty))?;
                self.expect_type(next, register.ty, value.span)?;
                self.set_next(register.node, next.node);
                Ok(())
            }
            ExprKind::Index { .. } | ExprKind::Slice { .. } => {
                if let ExprKind::Index { value: base, index } = &target.kind
                    && let Some((driven, name)) = self.element_target(base)
                {
                    let projection = Projection::Index(index);
                    return self.lower_element_assign(driven, name, projection, value, target.span);
                }
                if let ExprKind::Index { value: base, index } = &target.kind
                    && let Some(register) = self.next_register(base)
                {
                    let projection = Projection::Index(index);
                    return self.lower_next_part_assign(target, register, projection, value);
                }
                self.check_nested_part(target)?;

                // Assigning part of a signal that can't be assigned is the same error as assigning all of it.
                let mut whole = target;
                loop {
                    whole = match &whole.kind {
                        ExprKind::Index { value: inner, .. }
                        | ExprKind::Slice { value: inner, .. } => inner,
                        ExprKind::Field {
                            value: inner,
                            field,
                        } if !self.is_instance(inner)
                            && !(is_next(&field.value) && self.is_register(inner)) =>
                        {
                            inner
                        }
                        _ => break,
                    };
                }
                if let ExprKind::Path(path) = &whole.kind
                    && let Some(name) = path.as_single()
                    && self.driven(&name.value).is_none()
                {
                    return Err(self.assignment_error(name));
                }
                Err(self.part_assignment_error(target))
            }
            _ => unreachable!("an assignment target is a path with projections"),
        }
    }

    /// The register `expr` reads the next value of, if it is `register.next`.
    fn next_register<'e>(&self, expr: &'e ast::Expr) -> Option<&'e ast::Ident> {
        let ExprKind::Field { value, field } = &expr.kind else {
            return None;
        };
        let ExprKind::Path(path) = &value.kind else {
            return None;
        };
        (is_next(&field.value) && self.is_register(value))
            .then(|| path.as_single())
            .flatten()
    }

    /// `NotAssignable` for assigning `target`, a part outside a `comb`
    /// block that can't be driven on its own: a bit or slice of an
    /// integer, or a part of a part. A part of something that can't be
    /// assigned at all is the same error as assigning all of it.
    fn part_assignment_error(&self, target: &ast::Expr) -> ElabError {
        let mut root = target;
        while self.next_register(root).is_none()
            && let ExprKind::Field { value, .. }
            | ExprKind::Index { value, .. }
            | ExprKind::Slice { value, .. } = &root.kind
        {
            root = value;
        }
        if let ExprKind::Path(path) = &root.kind
            && let Some(name) = path.as_single()
            && self.driven(&name.value).is_none()
        {
            return self.assignment_error(name);
        }
        match self.written_target(target) {
            Ok(written) => error(
                ElabErrorKind::NotAssignable(Symbol::from(written.as_str())),
                target.span,
            ),
            Err(failure) => failure,
        }
    }
}

#[cfg(test)]
mod tests {
    mod aggregates;
    mod arithmetic;
    mod arrays;
    mod assertions;
    mod bits;
    mod branches;
    mod bundles;
    mod comb;
    mod comptime;
    mod comptime_methods;
    mod comptime_values;
    mod default_domain;
    mod diagnostics;
    mod domain;
    mod extern_modules;
    mod functions;
    mod generate;
    mod generics;
    mod imports;
    mod index;
    mod inference;
    mod instance;
    mod interfaces;
    mod lets;
    mod masked_write;
    mod matching;
    mod memory;
    mod memory_domains;
    mod methods;
    mod module;
    mod naming;
    mod next_values;
    mod packages;
    mod pipelines;
    mod poison;
    mod port_names;
    mod recovery;
    mod reset;
    mod signed;
    mod statements;
    mod stdlib;
    mod test_clocks;
    mod type_parameters;
    mod uncalled;
    mod unreachable;
    mod unused;
    mod verilog_attributes;
    mod wide;

    use super::*;
    use crate::compile::{CompileError, compile, first_error};
    use crate::elab::error::ComptimeMismatch;
    use crate::sim::tests::{mask, step_u64, to_signed};
    use crate::source::SourceId;

    /// Lowers `source`, which must lex and parse.
    fn lower_source(source: &str) -> ElabResult<Design> {
        match compile(SourceId::new(0), source).map_err(first_error) {
            Ok(design) => Ok(design),
            Err(CompileError::Elab(error)) => Err(error),
            Err(error) => panic!("source should lex and parse: {error}"),
        }
    }

    fn lower_error(source: &str) -> ElabErrorKind {
        lower_source(source)
            .expect_err("source should fail to lower")
            .kind
    }

    /// The error for the defined attribute `name` written where it is not defined.
    fn misplaced(name: &str) -> ElabErrorKind {
        let (_, place) = ATTRIBUTES
            .iter()
            .find(|(attribute, _)| *attribute == name)
            .expect("a defined attribute");
        ElabErrorKind::MisplacedAttribute {
            name: Symbol::from(name),
            place,
        }
    }

    fn simulate(source: &str, inputs: &[u64]) -> Vec<u64> {
        let module = lower_source(source).unwrap();
        step_u64(&mut crate::sim::Simulator::new(&module), inputs)
    }

    /// `value` as a `width`-bit two's-complement pattern.
    fn bits(value: i64, width: u32) -> u64 {
        value as u64 & mask(width)
    }
}
