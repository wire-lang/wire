mod array;
mod comb;
mod comptime;
mod domain;
mod error;
mod expr;
mod generics;
mod instance;
mod literal;
mod types;

use std::collections::{HashMap, HashSet};

use crate::ast::{self, ExprKind, StmtKind};
use crate::bits::Bits;
use crate::elab::generics::{NO_PARAMS, Params};
use crate::ir::{
    self, ConstId, Design, DomainId, Instance, Module, ModuleId, Node, NodeId, NodeKind, Output,
    Port,
};
use crate::lexer::Symbol;
use crate::source::Span;

use comb::{Comb, Target};
use comptime::{Constants, Eval, ModuleNames, Names, evaluate};
use domain::{Domains, SYS, Term, Var, Variable};
pub use error::ElabError;
use error::{ElabErrorKind, ElabResult, Limit, error, loop_error, unsupported};
use literal::constant;
use types::{Ty, Types, lower_type};

struct OutputSlot {
    name: Symbol,
    ty: Ty,
    domain: DomainId,
    node: NodeId,
    driven_at: Option<Span>,
    span: Span,
}

#[derive(Debug, Clone, Copy)]
enum Binding {
    Value(Value),
    Let(usize),
    Instance(usize),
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

/// A port of a module instance.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SignaturePort {
    name: Symbol,
    ty: Ty,
    /// A variable while its domain parameter is being inferred.
    domain: Term,
}

/// The ports of a module instance, with their types and domains.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Signature {
    inputs: Vec<SignaturePort>,
    outputs: Vec<SignaturePort>,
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
        Self {
            inputs: resolve(&self.inputs),
            outputs: resolve(&self.outputs),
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
    name: Option<Symbol>,
    span: Span,
}

impl InstanceSlot {
    fn into_instance(self) -> Instance {
        Instance {
            module: self
                .module
                .expect("instances are elaborated once their domains are inferred"),
            inputs: self.inputs,
            outputs: self.outputs,
            name: self.name,
            span: self.span,
        }
    }
}

/// An instance elaborated once its domain parameters are inferred.
struct PendingInstance<'a> {
    /// Its index in `Lowerer::instances`.
    index: usize,
    item: &'a ast::ModuleItem,
    params: Params,
    variables: Vec<(Symbol, Var)>,
    /// The callee: `Inv` or `Inv::<_>`.
    site: Span,
}

/// State shared by the elaboration of every module.
struct Elaborator<'a> {
    items: HashMap<Symbol, &'a ast::ModuleItem>,
    /// The modules marked `#[crossing]`.
    crossing: HashSet<Symbol>,
    domains: Domains,
    constants: Constants<'a>,
    modules: Vec<Module>,
    /// The ports of each module in `modules`.
    signatures: Vec<Signature>,
    /// Each module in `modules` as messages name it: `Delay::<8>`.
    written: Vec<Symbol>,
    /// Where each module in `modules` is defined.
    spans: Vec<Span>,
    ids: HashMap<(Symbol, Params), ModuleId>,
    /// The instances being elaborated, outermost first.
    active: Vec<(Symbol, Params)>,
}

struct Lowerer<'a, 'd> {
    elaborator: &'d mut Elaborator<'a>,
    domain: DomainId,
    /// Whether the module is marked `#[crossing]`.
    crossing: bool,
    params: Params,
    module: ModuleNames<'a>,
    nodes: Vec<Node>,
    scope: HashMap<Symbol, Binding>,
    outputs: Vec<OutputSlot>,
    definitions: HashMap<Symbol, Span>,
    assigned_next: HashMap<NodeId, Span>,
    lets: Vec<PendingLet<'a>>,
    let_stack: Vec<usize>,
    comb: Option<Comb>,
    constants: Vec<Bits>,
    instances: Vec<InstanceSlot>,
    /// `let name = Module(...)` connections, lowered when the connect pass starts.
    connections: Vec<(usize, &'a [ast::Argument], Span)>,
    pending: Vec<PendingInstance<'a>>,
    /// The domain parameters of `pending`, as `Var(index)`.
    variables: Vec<Variable>,
}

impl<'a, 'd> Lowerer<'a, 'd> {
    fn new(
        elaborator: &'d mut Elaborator<'a>,
        domain: DomainId,
        crossing: bool,
        params: Params,
        module: ModuleNames<'a>,
    ) -> Self {
        Self {
            elaborator,
            domain,
            crossing,
            params,
            module,
            nodes: Vec::new(),
            scope: HashMap::new(),
            outputs: Vec::new(),
            definitions: HashMap::new(),
            assigned_next: HashMap::new(),
            lets: Vec::new(),
            let_stack: Vec::new(),
            comb: None,
            constants: Vec::new(),
            instances: Vec::new(),
            connections: Vec::new(),
            pending: Vec::new(),
            variables: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Value {
    node: NodeId,
    ty: Ty,
}

/// Elaborates the file's top module and every module it instantiates.
pub fn lower_design(file: &ast::SourceFile) -> ElabResult<Design> {
    Types::scope(|| elaborate(file).map_err(ElabError::rendered))
}

fn elaborate(file: &ast::SourceFile) -> ElabResult<Design> {
    let mut items: HashMap<Symbol, &ast::ModuleItem> = HashMap::new();
    let mut crossing = HashSet::new();

    for item in &file.items {
        let ast::ItemKind::Module(module) = &item.kind else {
            continue;
        };
        check_attributes(
            &item.attributes,
            &["top", "crossing"],
            &[("test", "`#[test]` modules")],
        )?;
        let name = &module.signature.name;
        if let Some(previous) = items.insert(name.value.clone(), module) {
            return Err(
                error(ElabErrorKind::DuplicateName(name.value.clone()), name.span)
                    .with_label(previous.signature.name.span, "first defined here"),
            );
        }

        if has_attribute(item, "crossing") {
            crossing.insert(name.value.clone());
        }
    }

    let mut domains = Domains::new();
    for item in &file.items {
        let ast::ItemKind::Domain(domain) = &item.kind else {
            continue;
        };
        if let Some(module) = items.get(&domain.name.value) {
            let module = module.signature.name.span;
            return Err(duplicate(&domain.name.value, module, domain.name.span));
        }
        check_attributes(&item.attributes, &[], &[])?;
        domains.declare(domain)?;
    }

    let mut constants = Constants::default();
    for item in &file.items {
        let ast::ItemKind::Const(constant) = &item.kind else {
            continue;
        };
        check_attributes(&item.attributes, &[], &[])?;
        check_item_name(&constant.name, &items, &domains, &constants)?;
        constants.insert(constant);
    }

    let names = Names {
        params: &NO_PARAMS,
        domains: &domains,
        file: &constants,
        module: None,
        comb: None,
    };
    constants.evaluate_all(names)?;

    for item in &file.items {
        let ast::ItemKind::Module(module) = &item.kind else {
            continue;
        };
        for generic in &module.signature.generics {
            check_item_name(generic.name(), &items, &domains, &constants)?;
        }
    }

    let top = top_module(file)?;
    let mut elaborator = Elaborator {
        items,
        crossing,
        domains,
        constants,
        modules: Vec::new(),
        signatures: Vec::new(),
        written: Vec::new(),
        spans: Vec::new(),
        ids: HashMap::new(),
        active: Vec::new(),
    };
    let top = elaborator.instantiate_top(top)?;

    Ok(Design {
        modules: elaborator.modules,
        domains: elaborator.domains.list,
        top,
    })
}

/// The single module marked `#[top]`, else the file's only module.
fn top_module(file: &ast::SourceFile) -> ElabResult<&ast::ModuleItem> {
    let modules = || {
        file.items.iter().filter_map(|item| match &item.kind {
            ast::ItemKind::Module(module) => Some((item, module)),
            _ => None,
        })
    };
    let marked: Vec<&ast::ModuleItem> = modules()
        .filter(|(item, _)| has_attribute(item, "top"))
        .map(|(_, module)| module)
        .collect();
    let candidates = if marked.is_empty() {
        modules().map(|(_, module)| module).collect()
    } else {
        marked
    };

    match candidates.as_slice() {
        [top] => Ok(top),
        [] => unreachable!("compile rejects files without modules"),
        [first, rest @ ..] => {
            let mut ambiguous = error(ElabErrorKind::AmbiguousTop, first.signature.name.span);
            for other in rest {
                ambiguous = ambiguous.with_label(other.signature.name.span, "also a candidate");
            }
            Err(ambiguous)
        }
    }
}

/// `DuplicateName` if `name` is also the name of an item in the file.
fn check_item_name(
    name: &ast::Ident,
    items: &HashMap<Symbol, &ast::ModuleItem>,
    domains: &Domains,
    constants: &Constants,
) -> ElabResult<()> {
    let defined_at = if let Some(module) = items.get(&name.value) {
        Some(module.signature.name.span)
    } else if let Some(id) = domains.find(&name.value) {
        domains.span(id)
    } else if let Some(constant) = constants.get(&name.value) {
        Some(constant.name.span)
    } else {
        return Ok(());
    };

    Err(match defined_at {
        Some(span) => duplicate(&name.value, span, name.span),
        None => error(ElabErrorKind::DuplicateName(name.value.clone()), name.span),
    })
}

/// `DuplicateName` at whichever of `a` and `b` comes later, with the earlier labelled.
fn duplicate(name: &Symbol, a: Span, b: Span) -> ElabError {
    let (first, second) = if a.start <= b.start { (a, b) } else { (b, a) };
    error(ElabErrorKind::DuplicateName(name.clone()), second)
        .with_label(first, "first defined here")
}

fn has_attribute(item: &ast::Item, name: &str) -> bool {
    item.attributes.iter().any(|attribute| {
        attribute
            .path
            .as_single()
            .is_some_and(|path| path.value.as_str() == name)
    })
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
        let name = single_name(&attribute.path)?;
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
            return Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            ));
        }
    }
    Ok(())
}

impl<'a> Elaborator<'a> {
    /// The top module, with every generic parameter at its default.
    fn instantiate_top(&mut self, item: &'a ast::ModuleItem) -> ElabResult<ModuleId> {
        let params = self.bind(item, &[], self.signature_names(&NO_PARAMS), None)?;
        self.elaborate_instance(item, params, None)
    }

    /// The names generic arguments and defaults see: `params`, and the file's constants and domains.
    fn signature_names<'n>(&'n self, params: &'n Params) -> Names<'n> {
        Names {
            params,
            domains: &self.domains,
            file: &self.constants,
            module: None,
            comb: None,
        }
    }

    /// The instance of `item` with `params`, elaborated on first use. `site`
    /// is where it is instantiated, or `None` for the top module.
    fn elaborate_instance(
        &mut self,
        item: &'a ast::ModuleItem,
        params: Params,
        site: Option<Span>,
    ) -> ElabResult<ModuleId> {
        let key = (item.signature.name.value.clone(), params);

        if let Some(&id) = self.ids.get(&key) {
            return Ok(id);
        }

        let written = key.1.written(&key.0, &self.domains);

        if self.active.contains(&key) {
            return Err(error(
                ElabErrorKind::ElaborationLimit(Limit::Instantiation(written)),
                site.unwrap_or(item.signature.name.span),
            ));
        }

        self.active.push(key.clone());
        let lowered = lower(self, item, key.1.clone());
        self.active.pop();

        let trace = |failure: ElabError| match site {
            Some(site) => failure.with_label(site, format!("in `{written}`, instantiated here")),
            None => failure,
        };
        let span = item.signature.name.span;

        let (module, signature) = lowered.map_err(trace)?;
        self.check_verilog_name(&module, &written, span)
            .map_err(trace)?;

        let id = ModuleId(self.modules.len() as u32);
        self.modules.push(module);
        self.signatures.push(signature);
        self.written.push(written);
        self.spans.push(span);
        self.ids.insert(key, id);
        Ok(id)
    }

    /// Rejects `module` if another module in the output has its Verilog name.
    fn check_verilog_name(&self, module: &Module, written: &Symbol, span: Span) -> ElabResult<()> {
        match self
            .modules
            .iter()
            .position(|other| other.name == module.name)
        {
            Some(other) => Err(error(ElabErrorKind::DuplicateName(written.clone()), span)
                .with_label(
                    span,
                    format!(
                        "`{written}` gets the same Verilog name as `{}`",
                        self.written[other]
                    ),
                )
                .with_label(
                    self.spans[other],
                    format!("`{}` has the same Verilog name", self.written[other]),
                )),
            None => Ok(()),
        }
    }
}

fn lower<'a>(
    elaborator: &mut Elaborator<'a>,
    item: &'a ast::ModuleItem,
    params: Params,
) -> ElabResult<(Module, Signature)> {
    let signature = &item.signature;
    let name = params.mangled(&signature.name.value, &elaborator.domains);

    // The `@D` after the signature, else `Sys`.
    let domain = match &signature.domain {
        Some(domain) => elaborator.domains.resolve(domain, &params)?,
        None => SYS,
    };

    let crossing = elaborator.crossing.contains(&signature.name.value);
    let module = ModuleNames::new(item);
    let mut lowerer = Lowerer::new(elaborator, domain, crossing, params, module);
    for generic in &signature.generics {
        lowerer.reserve(generic.name())?;
    }
    lowerer.declare_constants(&item.body)?;

    let ports = module_ports(item, lowerer.names(), &[])?;

    let mut inputs = Vec::new();
    for (index, (port, input)) in signature.inputs.iter().zip(&ports.inputs).enumerate() {
        let ty = input.ty;
        let node = lowerer.push(NodeKind::Input(index), ty.width(), port.span);

        lowerer.define(&port.name, Binding::Value(Value { node, ty }))?;
        inputs.push(Port {
            name: input.name.clone(),
            width: ty.width(),
            signed: ty.is_signed(),
            domain: input.domain.known(),
        });
    }

    for (port, output) in signature.outputs.iter().zip(&ports.outputs) {
        let wire = lowerer.push_placeholder_wire(output.ty, port.span);

        lowerer.define(&port.name, Binding::Value(wire))?;
        lowerer.outputs.push(OutputSlot {
            name: output.name.clone(),
            ty: output.ty,
            domain: output.domain.known(),
            node: wire.node,
            driven_at: None,
            span: port.span,
        });
    }

    for statement in &item.body.statements {
        lowerer.declare(statement)?;
    }

    for (instance, arguments, span) in std::mem::take(&mut lowerer.connections) {
        lowerer.connect_instance(instance, arguments, span)?;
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
    let mut assignments = vec![];
    for slot in std::mem::take(&mut lowerer.outputs) {
        let Some(driven_at) = slot.driven_at else {
            return Err(error(ElabErrorKind::UndrivenSignal(slot.name), slot.span));
        };
        assignments.push(driven_at);
        outputs.push(Output {
            name: slot.name,
            width: slot.ty.width(),
            signed: slot.ty.is_signed(),
            domain: slot.domain,
            driver: slot.node,
        });
    }

    let inferred = lowerer.unify_domains(&inputs, &outputs, &assignments)?;
    lowerer.elaborate_pending(&inferred)?;

    let instances: Vec<Instance> = std::mem::take(&mut lowerer.instances)
        .into_iter()
        .map(InstanceSlot::into_instance)
        .collect();

    let domains = lowerer.domains_in_use(&instances);
    lowerer.check_clock_ports(&domains, &instances, signature)?;

    let dependencies = ir::dependencies(&lowerer.nodes, &instances, &lowerer.elaborator.modules);

    let order = ir::schedule(&dependencies).map_err(|cycle| {
        loop_error(
            cycle
                .iter()
                .map(|id| lowerer.nodes[id.0 as usize].span)
                .collect(),
        )
    })?;

    let summary = ir::summarize(&lowerer.nodes, &dependencies, &outputs);

    let module = Module {
        name,
        inputs,
        outputs,
        nodes: lowerer.nodes,
        order,
        constants: lowerer.constants,
        instances,
        summary,
        domains,
    };
    Ok((module, ports))
}

/// The ports of an instance of `item`, from its signature and body
/// constants alone. `names` sees the instance's parameters and constants, and
/// `variables` stand for its domain parameters still to infer.
fn module_ports(
    item: &ast::ModuleItem,
    names: Names,
    variables: &[(Symbol, Var)],
) -> ElabResult<Signature> {
    let module = names.module.expect("ports see the module's constants");
    module.constants.evaluate_all(names)?;

    let domain = |name: &ast::Ident| {
        let variable = variables.iter().find(|(param, _)| *param == name.value);
        match variable {
            Some(&(_, var)) => Ok(Term::Var(var)),
            None => names.domains.resolve(name, names.params).map(Term::Domain),
        }
    };
    let default = match &item.signature.domain {
        Some(name) => domain(name)?,
        None => Term::Domain(SYS),
    };

    let port = |port: &ast::Port| {
        let (ty, domain) = match &port.ty.kind {
            ast::TypeKind::Domain { ty, domain: name } => (lower_type(ty, names)?, domain(name)?),
            _ => (lower_type(&port.ty, names)?, default),
        };
        Ok(SignaturePort {
            name: port.name.value.clone(),
            ty,
            domain,
        })
    };

    Ok(Signature {
        inputs: item
            .signature
            .inputs
            .iter()
            .map(&port)
            .collect::<ElabResult<_>>()?,
        outputs: item
            .signature
            .outputs
            .iter()
            .map(&port)
            .collect::<ElabResult<_>>()?,
    })
}

fn single_name(path: &ast::Path) -> ElabResult<&ast::Ident> {
    path.as_single()
        .ok_or_else(|| unsupported("qualified names", path.span))
}

fn is_next(field: &ast::FieldName) -> bool {
    matches!(field, ast::FieldName::Named(name) if name.as_str() == "next")
}

impl<'a> Lowerer<'a, '_> {
    fn push(&mut self, kind: NodeKind, width: u32, span: Span) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            kind,
            width,
            span,
            name: None,
        });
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

    fn names(&self) -> Names<'_> {
        Names {
            params: &self.params,
            domains: &self.elaborator.domains,
            file: &self.elaborator.constants,
            module: Some(&self.module),
            comb: self.comb.as_ref(),
        }
    }

    /// Whether `name` is a generic parameter or a constant, which can't be assigned.
    fn is_comptime_name(&self, name: &Symbol) -> bool {
        !self.names().is_signal(name)
            && (self.params.contains(name)
                || self.module.constants.contains(name)
                || self.elaborator.constants.contains(name))
    }

    /// Claims the body's `const` names. `module_ports` evaluates each, so an
    /// unused one is still checked.
    fn declare_constants(&mut self, body: &ast::Block) -> ElabResult<()> {
        for statement in &body.statements {
            let StmtKind::Const(constant) = &statement.kind else {
                continue;
            };
            self.reserve(&constant.name)?;
            let elaborator = &self.elaborator;
            check_item_name(
                &constant.name,
                &elaborator.items,
                &elaborator.domains,
                &elaborator.constants,
            )?;
        }
        Ok(())
    }

    /// Claims `name` in the module's scope.
    fn reserve(&mut self, name: &ast::Ident) -> ElabResult<()> {
        if let Some(&previous) = self.definitions.get(&name.value) {
            return Err(duplicate(&name.value, previous, name.span));
        }
        self.definitions.insert(name.value.clone(), name.span);
        Ok(())
    }

    fn define(&mut self, name: &ast::Ident, binding: Binding) -> ElabResult<()> {
        self.reserve(name)?;
        self.scope.insert(name.value.clone(), binding);
        Ok(())
    }

    fn declare(&mut self, statement: &'a ast::Stmt) -> ElabResult<()> {
        check_attributes(
            &statement.attributes,
            &[],
            &[
                ("name", "`#[name]`"),
                ("read", "memories"),
                ("read_during_write", "memories"),
                ("init_file", "memories"),
            ],
        )?;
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

                if let ExprKind::Call { arguments, .. } = &value.kind
                    && let Some(module) = self.module_callee(value)
                {
                    if let Some(ty) = ty {
                        return Err(unsupported("a type annotation on an instance", ty.span));
                    }
                    let instance = self.create_instance(module, Some(name), value.span)?;
                    self.connections.push((instance, arguments, value.span));
                    return self.define(name, Binding::Instance(instance));
                }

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
        let (ty, domain) = self.domain_type(ty)?;
        let Some(init) = init else {
            return Err(unsupported(
                "registers without a reset value",
                statement.span,
            ));
        };

        let init = constant(init, ty, self.names())?;
        let init = self.add_constant(init);

        // Reads itself as `next`, so it holds unless `.next` is assigned.
        let node = NodeId(self.nodes.len() as u32);
        self.push(
            NodeKind::Reg {
                domain,
                init,
                next: node,
            },
            ty.width(),
            statement.span,
        );
        self.nodes[node.0 as usize].name = Some(name.value.clone());
        self.define(name, Binding::Value(Value { node, ty }))
    }

    fn connect(&mut self, statement: &ast::Stmt) -> ElabResult<()> {
        match &statement.kind {
            StmtKind::Reg { .. } | StmtKind::Let { .. } | StmtKind::Const(_) | StmtKind::Empty => {
                Ok(())
            }
            StmtKind::Assign { target, value } => self.lower_assign(target, value),
            StmtKind::Expr(expr) => self.connect_expr(expr),
            _ => Err(unsupported("this statement", statement.span)),
        }
    }

    /// A block-like statement in a module body, or a module call.
    fn connect_expr(&mut self, expr: &ast::Expr) -> ElabResult<()> {
        if let ExprKind::Call { arguments, .. } = &expr.kind
            && let Some(module) = self.module_callee(expr)
        {
            self.instantiate_call(module, arguments, expr.span)?;
            return Ok(());
        }
        if let ExprKind::If { condition, .. } = &expr.kind
            && let Eval::Value(_) = evaluate(condition, self.names())?
        {
            return Err(unsupported("compile-time `if`", expr.span));
        }
        match &expr.kind {
            ExprKind::Comb(block) => self.lower_comb(block, expr.span),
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

    /// Makes `next` the value `register` takes at its domain's edge.
    fn set_next(&mut self, register: NodeId, next: NodeId) {
        let NodeKind::Reg { next: slot, .. } = &mut self.nodes[register.0 as usize].kind else {
            unreachable!("only registers have a next value");
        };
        *slot = next;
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
            Some(Binding::Instance(index)) => self.instance_value(index, name.span),
        }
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
            Some(ty) => {
                let ty = lower_type(ty, self.names())?;
                Some(self.push_placeholder_wire(ty, pending.name.span))
            }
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

        self.nodes[wire.node.0 as usize].name = Some(pending.name.value.clone());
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

    fn lower_assign(&mut self, target: &ast::Expr, value: &ast::Expr) -> ElabResult<()> {
        match &target.kind {
            ExprKind::Path(path) => {
                let name = single_name(path)?;
                let Some(index) = self.outputs.iter().position(|slot| slot.name == name.value)
                else {
                    let kind = if self.scope.contains_key(&name.value)
                        || self.is_comptime_name(&name.value)
                    {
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
                if !is_next(&field.value) || self.is_instance(register) {
                    return Err(self.field_assignment_error(target));
                }

                let name = single_name(path)?;
                if self.is_comptime_name(&name.value) {
                    return Err(error(
                        ElabErrorKind::NotAssignable(name.value.clone()),
                        name.span,
                    ));
                }
                let register = self.lookup(name)?;

                if !matches!(
                    self.nodes[register.node.0 as usize].kind,
                    NodeKind::Reg { .. }
                ) {
                    return Err(error(
                        ElabErrorKind::NotAssignable(name.value.clone()),
                        name.span,
                    ));
                }

                self.claim_driver(Target::Next(register.node), name, target.span)?;

                let next = self.lower_expr(value, Some(register.ty))?;
                self.expect_type(next, register.ty, value.span)?;
                self.set_next(register.node, next.node);
                Ok(())
            }
            ExprKind::Index { .. } | ExprKind::Slice { .. } => Err(unsupported(
                "assigning part of a signal outside a `comb` block",
                target.span,
            )),
            _ => Err(unsupported("this assignment target", target.span)),
        }
    }
}

#[cfg(test)]
mod tests {
    mod arithmetic;
    mod arrays;
    mod bits;
    mod comb;
    mod comptime;
    mod domain;
    mod generics;
    mod index;
    mod inference;
    mod instance;
    mod lets;
    mod module;
    mod signed;
    mod wide;

    use super::*;
    use crate::compile::{CompileError, compile};
    use crate::sim::tests::{mask, step_u64, to_signed};
    use crate::source::SourceId;

    /// Lowers `source`, which must lex and parse.
    fn lower_source(source: &str) -> ElabResult<Design> {
        match compile(SourceId::new(0), source) {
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

    fn simulate(source: &str, inputs: &[u64]) -> Vec<u64> {
        let module = lower_source(source).unwrap();
        step_u64(&mut crate::sim::Simulator::new(&module), inputs)
    }

    /// `value` as a `width`-bit two's-complement pattern.
    fn bits(value: i64, width: u32) -> u64 {
        value as u64 & mask(width)
    }
}
