//! Extern modules: black boxes emitted as instances of their external
//! name, with `clock` and `reset` ports and a model for simulation.

use std::collections::HashMap;

use crate::ast::{self, ExprKind};
use crate::ir::{
    ClockPort, Clocking, Extern, Inout, Model, Module, ModuleId, ModuleKind, Output, Param, Port,
    Signal as ClockSignal,
};
use crate::lexer::Symbol;
use crate::source::Span;

use super::comptime::{Budget, ModuleNames, Names, typed_argument};
use super::domain::Domains;
use super::error::{
    ClockClash, ElabError, ElabErrorKind, ElabResult, GenericProblem, ModelProblem, TestProblem,
    error,
};
use super::generics::{NO_PARAMS, Open, Params, Partial, Unbound};
use super::interface::Shape;
use super::types::Ty;
use super::value::{Comptime, to_bits};
use super::{
    Elaborator, Lowerer, Signature, attribute_name, declared_ports, duplicate,
    invalid_attribute_arguments, module_ports,
};

/// What `#[name]` takes.
pub(super) const NAME_ARGUMENTS: &str = "one name, a `str`";

/// What `#[params]` takes.
const PARAMS_ARGUMENTS: &str = "parameter overrides, `NAME = value, ...`";

/// What `#[sim]` takes.
const SIM_ARGUMENTS: &str = "one module, `M` or `M::<...>`";

/// Whether `ty` is `clock` or `reset`, and the domain written after it with `@`.
pub(super) fn clock_type(ty: &ast::Type) -> Option<(ClockSignal, Option<&ast::Ident>)> {
    let (ty, domain) = match &ty.kind {
        ast::TypeKind::Domain { ty, domain } => (ty.as_ref(), Some(domain)),
        _ => (ty, None),
    };
    let ast::TypeKind::Path { path, arguments } = &ty.kind else {
        return None;
    };
    let signal = match path.as_single()?.value.as_str() {
        "clock" => ClockSignal::Clock,
        "reset" => ClockSignal::Reset,
        _ => return None,
    };
    arguments.is_empty().then_some((signal, domain))
}

/// How messages name a domain's clock or reset: "the clock of `Pix`".
pub(super) fn clocking_name(domains: &Domains, clocking: Clocking) -> String {
    let signal = match clocking.signal {
        ClockSignal::Clock => "clock",
        ClockSignal::Reset => "reset",
    };
    format!("the {signal} of `{}`", domains.get(clocking.domain).name)
}

/// Rejects attributes an extern module and its ports don't define: the
/// item takes `#[name]`, `#[params]` and `#[sim]`, its ports `#[name]`.
/// Their arguments are checked when the module is instantiated.
pub(super) fn check_extern_attributes(
    item: &ast::Item,
    signature: &ast::ModuleSignature,
) -> ElabResult<()> {
    check_names(&item.attributes, &["name", "params", "sim"])?;
    for (port, _) in declared_ports(signature) {
        check_names(&port.attributes, &["name"])?;
    }
    Ok(())
}

/// `UnknownName` for an attribute other than `defined`, and `DuplicateName` for one given twice.
pub(super) fn check_names(attributes: &[ast::Attribute], defined: &[&str]) -> ElabResult<()> {
    for attribute in attributes {
        let name = attribute_name(attribute)?;
        if !defined.contains(&name.value.as_str()) {
            return Err(super::unknown_attribute(name, name.span));
        }
    }
    super::check_unique(attributes)
}

/// The attribute of `attributes` called `name`.
pub(super) fn find<'s>(attributes: &'s [ast::Attribute], name: &str) -> Option<&'s ast::Attribute> {
    attributes.iter().find(|attribute| {
        attribute
            .path
            .as_single()
            .is_some_and(|path| path.value.as_str() == name)
    })
}

/// The parameter value `expr` gives, or `None` if it is not an integer,
/// a `bool`, a string or a constant of a `u`, `s` or `bool` type.
pub(super) fn param_value(expr: &ast::Expr, names: Names) -> Option<ElabResult<Param>> {
    let (value, ty) = match typed_argument(expr, names) {
        Ok(typed) => typed,
        Err(failure) => return Some(Err(failure)),
    };
    let param = match (value, ty) {
        (Comptime::Int(value), Some(ty @ (Ty::U(_) | Ty::S(_)))) => {
            let bits = to_bits(&Comptime::Int(value), ty, expr.span);
            return Some(bits.map(|bits| Param::Constant {
                bits,
                signed: ty.is_signed(),
            }));
        }
        (Comptime::Int(value), None) => Param::Int(value),
        (Comptime::Bool(value), None | Some(Ty::Bool)) => Param::Bool(value),
        (Comptime::Str(value), None) => Param::Str(value.to_string()),
        (Comptime::Constant { ty, bits }, _) => match ty {
            Ty::U(_) | Ty::S(_) => Param::Constant {
                signed: ty.is_signed(),
                bits,
            },
            Ty::Bool => Param::Bool(bits.bit(0)),
            _ => return None,
        },
        _ => return None,
    };
    Some(Ok(param))
}

/// Where `item`'s `#[name("...")]` gives its external name, if it does.
pub(super) fn external_name_span(item: &ast::Item) -> Option<Span> {
    let attribute = find(&item.attributes, "name")?;
    super::attribute_argument(attribute, NAME_ARGUMENTS)
        .ok()
        .map(|expr| expr.span)
}

/// The extern module `item` with `params`: its ports, external name and
/// parameters, and its model, elaborated now. `attributes` are the item's.
/// Also whether its signature gives no default domain and it takes none.
/// With `probe`, the default domain in `params` is a guess: only the
/// ports, the external names and the parameters are checked, and nothing
/// is returned if they have no error.
pub(super) fn lower_extern<'a>(
    elaborator: &mut Elaborator<'a>,
    key: &Symbol,
    item: &'a ast::ModuleItem,
    attributes: &'a [ast::Attribute],
    params: Params,
    budget: Budget,
    probe: bool,
) -> ElabResult<Option<(Module, Signature, bool)>> {
    let signature = &item.signature;
    let mut name = params.mangled(&signature.name.value, &elaborator.domains);
    // A guessed domain is not part of the name.
    let named = match probe {
        true => &params.without_default(),
        false => &params,
    };
    let mut written = named.written(&signature.name.value, &elaborator.domains);
    let domain = match &signature.domain {
        Some(domain) => {
            let names = elaborator.signature_names(key, &params, &budget, &written);
            names.domain(domain)?
        }
        None => params.default_domain(),
    };

    let module = ModuleNames::new(item);
    let mut lowerer = Lowerer::new(
        elaborator,
        key,
        domain,
        params,
        written.clone(),
        module,
        budget,
    );
    for generic in &signature.generics {
        lowerer.reserve(generic.name())?;
    }
    lowerer.declare_constants(&item.body.statements)?;
    let mut errors = Vec::new();
    let ports = module_ports(item, lowerer.names(), &[], None, true, &mut errors);
    for failure in errors {
        lowerer.record(failure);
    }
    let ports = ports?;

    // Each port's external name, with the span that gives it.
    let mut names = ExternalNames {
        inputs: Vec::new(),
        outputs: Vec::new(),
        clocks: Vec::new(),
        inouts: Vec::new(),
        seen: HashMap::new(),
    };
    for ((port, _), declared) in declared_ports(signature).zip(&ports.ports) {
        // The flattened names already carry the port's `#[name]`.
        let span = super::interface::port_name_span(port);
        let mut leaves = Vec::new();
        declared.shape.leaves(&mut leaves);
        for (input, index) in leaves {
            let external = match input {
                true => ports.inputs[index].name.clone(),
                false => ports.outputs[index].name.clone(),
            };
            names.add(external.clone(), span)?;
            match input {
                true => names.inputs.push(external),
                false => names.outputs.push(external),
            }
        }
        match declared.shape {
            Shape::Clock { .. } => {
                let external = match find(&port.attributes, "name") {
                    Some(attribute) => lowerer.external_name(attribute)?.0,
                    None => declared.name.clone(),
                };
                names.add(external.clone(), span)?;
                names.clocks.push(external);
            }
            Shape::Inout { index } => {
                let external = ports.inouts[index].name.clone();
                names.add(external.clone(), span)?;
                names.inouts.push(external);
            }
            _ => {}
        }
    }

    if probe {
        if let Some(attribute) = find(attributes, "name") {
            lowerer.external_name(attribute)?;
        }
        if let Some(attribute) = find(attributes, "params") {
            lowerer.params(attribute)?;
        }
        if let Some(attribute) = find(attributes, "sim") {
            lowerer.model(attribute, &ports, &[], true)?;
        }
        return Ok(None);
    }

    let mut clocks: Vec<ClockPort> = Vec::new();
    // Where each clock or reset output is declared.
    let mut sourced: Vec<(Clocking, Span)> = Vec::new();
    for (clock, external) in ports.clocks.iter().zip(&names.clocks) {
        let domain = clock.domain.known();
        let clocking = Clocking {
            domain,
            signal: clock.signal,
        };
        let port = declared_ports(signature)
            .map(|(port, _)| port)
            .find(|port| port.name.value == clock.name)
            .expect("each clock is a declared port");
        if clock.output {
            if let Some(&(_, first)) = sourced.iter().find(|(other, _)| *other == clocking) {
                let what = clocking_name(&lowerer.elaborator.domains, clocking);
                let kind = ElabErrorKind::MultipleClockSources(ClockClash::Sources(what));
                return Err(error(kind, port.ty.span).with_label(first, "first sourced here"));
            }
            sourced.push((clocking, port.ty.span));
        }
        let has_reset = lowerer.elaborator.domains.get(domain).reset.is_some();
        if clock.signal == ClockSignal::Reset && !has_reset {
            let domains = &lowerer.elaborator.domains;
            return Err(super::reset::missing_reset(domains, domain, port.ty.span));
        }
        clocks.push(ClockPort {
            name: external.clone(),
            clocking,
            output: clock.output,
        });
    }

    let external_name = match find(attributes, "name") {
        Some(attribute) => lowerer.external_name(attribute)?.0,
        None => signature.name.value.clone(),
    };
    let overrides = match find(attributes, "params") {
        Some(attribute) => lowerer.params(attribute)?,
        None => Vec::new(),
    };

    let model = match find(attributes, "sim") {
        Some(attribute) => lowerer.model(attribute, &ports, &clocks, false)?,
        None => None,
    };

    // An instance that takes its default domain nowhere is named without one.
    let takes_default = ports.takes_default || lowerer.takes_default.get();
    let free = signature.domain.is_none() && !takes_default;
    if free && lowerer.params.has_default() {
        let plain = lowerer.params.without_default();
        let domains = &lowerer.elaborator.domains;
        name = plain.mangled(&signature.name.value, domains);
        written = plain.written(&signature.name.value, domains);
    }

    let inputs: Vec<Port> = ports
        .inputs
        .iter()
        .zip(names.inputs)
        .map(|(input, name)| Port {
            name,
            width: input.ty.width(),
            signed: input.ty.is_signed(),
            domain: input.domain.known(),
            limits: input.ty.limits(0),
            layout: input.ty.layout(),
            attributes: Vec::new(),
        })
        .collect();
    let outputs: Vec<Output> = ports
        .outputs
        .iter()
        .zip(names.outputs)
        .map(|(output, name)| Output {
            name,
            width: output.ty.width(),
            signed: output.ty.is_signed(),
            domain: output.domain.known(),
            driver: None,
            reset: false,
            passed: false,
            layout: output.ty.layout(),
            attributes: Vec::new(),
        })
        .collect();
    let inouts = ports
        .inouts
        .iter()
        .zip(names.inouts)
        .map(|(inout, name)| Inout {
            name,
            width: inout.ty.width(),
            attributes: Vec::new(),
        })
        .collect();

    // Without a model, every output reads every input and no async reset.
    let (summary, reset_summary) = match &model {
        Some(model) => {
            let modeled = &lowerer.elaborator.modules[model.module.0 as usize];
            let summary = model
                .outputs
                .iter()
                .map(|&output| {
                    (0..inputs.len())
                        .filter(|&input| modeled.summary[output].contains(&model.inputs[input]))
                        .collect()
                })
                .collect();
            let resets = model.outputs.iter();
            let resets = resets.map(|&output| modeled.reset_summary[output].clone());
            (summary, resets.collect())
        }
        None => (
            vec![(0..inputs.len()).collect(); outputs.len()],
            vec![Vec::new(); outputs.len()],
        ),
    };

    let mut needs: Vec<Clocking> = clocks
        .iter()
        .filter(|clock| !clock.output)
        .map(|clock| clock.clocking)
        .collect();
    needs.sort_unstable();
    needs.dedup();

    let file = elaborator.program.files[elaborator.file_of(key).0 as usize]
        .file
        .clone();
    let definition = Extern {
        name: external_name,
        written: written.clone(),
        params: overrides,
        clocks,
        model,
    };
    let module = Module {
        name,
        declared: signature.name.value.clone(),
        written,
        file,
        kind: ModuleKind::Extern(Box::new(definition)),
        attributes: Vec::new(),
        inputs,
        outputs,
        inouts,
        nodes: Vec::new(),
        order: Vec::new(),
        constants: Vec::new(),
        memories: Vec::new(),
        assertions: Vec::new(),
        instances: Vec::new(),
        summary,
        needs,
        sources: Vec::new(),
        driven: Vec::new(),
        inherited: Vec::new(),
        reset_summary,
    };
    Ok(Some((module, ports, free)))
}

/// The external names of an extern module's ports, by kind, in declaration order.
struct ExternalNames {
    inputs: Vec<Symbol>,
    outputs: Vec<Symbol>,
    clocks: Vec<Symbol>,
    inouts: Vec<Symbol>,
    /// Where each name is given.
    seen: HashMap<Symbol, Span>,
}

impl ExternalNames {
    /// `DuplicateName` if another port already has external name `name`.
    fn add(&mut self, name: Symbol, span: Span) -> ElabResult<()> {
        match self.seen.insert(name.clone(), span) {
            Some(first) => Err(duplicate(&name, first, span)),
            None => Ok(()),
        }
    }
}

impl<'a> Lowerer<'a, '_> {
    /// The external name `#[name("NAME")]` gives, a compile-time `str` that
    /// is a Verilog identifier, else `InvalidAttributeArguments`, and not a
    /// reserved name, else `ReservedName`.
    pub(super) fn external_name(&self, attribute: &ast::Attribute) -> ElabResult<(Symbol, Span)> {
        let expr = super::attribute_argument(attribute, NAME_ARGUMENTS)?;
        match super::comptime::require(expr, self.names())? {
            Comptime::Str(name) if crate::verilog::is_identifier(name.as_str()) => {
                super::check_reserved_text(&name, expr.span)?;
                Ok((name, expr.span))
            }
            _ => Err(invalid_attribute_arguments(attribute, NAME_ARGUMENTS)),
        }
    }

    /// The parameter overrides `#[params(...)]` gives, in the order written.
    fn params(&self, attribute: &ast::Attribute) -> ElabResult<Vec<(Symbol, Param)>> {
        let invalid = || invalid_attribute_arguments(attribute, PARAMS_ARGUMENTS);
        let arguments = match attribute.arguments.as_deref() {
            Some(arguments) if !arguments.is_empty() => arguments,
            _ => return Err(invalid()),
        };
        let mut list = Vec::new();
        let mut seen: HashMap<&Symbol, Span> = HashMap::new();
        for argument in arguments {
            let Some(param) = &argument.name else {
                return Err(invalid());
            };
            let expr = &argument.value;
            if let Some(first) = seen.insert(&param.value, param.span) {
                return Err(duplicate(&param.value, first, param.span));
            }
            let value = param_value(expr, self.names()).ok_or_else(invalid)?;
            list.push((param.value.clone(), value?));
        }
        Ok(list)
    }

    /// The model `#[sim(M)]` names, elaborated, checked against the extern
    /// module's `ports` and `clocks`. With `probe`, the extern module's
    /// domain is a guess: the model is probed, and nothing is returned.
    fn model(
        &mut self,
        attribute: &ast::Attribute,
        ports: &Signature,
        clocks: &[ClockPort],
        probe: bool,
    ) -> ElabResult<Option<Model>> {
        let expr = super::attribute_argument(attribute, SIM_ARGUMENTS)?;
        let (target, arguments): (&ast::Expr, &[ast::GenericArg]) = match &expr.kind {
            ExprKind::Generic { target, arguments } => (target, arguments),
            _ => (expr, &[]),
        };
        let ExprKind::Path(path) = &target.kind else {
            return Err(invalid_attribute_arguments(attribute, SIM_ARGUMENTS));
        };
        let names = self.names();
        let (key, name) = match names.path_item(path)? {
            Some(found) if found.rest.is_empty() => (found.key, found.name),
            _ => return Err(super::aggregate::unknown_path(path, names)),
        };

        let elaborator = &*self.elaborator;
        let problem = if elaborator.externs.contains_key(&key) {
            Some(ModelProblem::Extern(name.value.clone()))
        } else if elaborator.pipelines.contains_key(&key) {
            Some(ModelProblem::Pipeline(name.value.clone()))
        } else {
            None
        };
        if let Some(problem) = problem {
            let kind = ElabErrorKind::IncompatibleSimModel(Box::new(problem));
            return Err(error(kind, name.span));
        }
        if elaborator.tests.contains(&key) {
            let problem = TestProblem::Instantiated(name.value.clone());
            return Err(error(ElabErrorKind::InvalidTest(problem), name.span));
        }
        let Some(&item) = elaborator.items.get(&key) else {
            return Err(error(
                ElabErrorKind::UnknownName(name.value.clone()),
                name.span,
            ));
        };

        // Arguments see the extern module's parameters. Left out, they take defaults.
        let generics = &item.signature.generics;
        let partial = Partial::explicit(&name.value, &key, generics, arguments, self.names())?;
        let budget = Budget::default();
        let mut params = {
            let base = self
                .elaborator
                .signature_names(&key, &NO_PARAMS, &budget, &name.value);
            let trace = |failure: ElabError| {
                failure.with_label(expr.span, format!("in `{}`, the model", name.value))
            };
            partial.finish(Some(expr.span), Unbound::Missing, true, base, &trace)?
        };
        if let Some(Open::Param(param)) = params.inferred().next() {
            let problem = GenericProblem::Missing(param);
            return Err(error(
                ElabErrorKind::InvalidGenericArgument(problem),
                expr.span,
            ));
        }
        // A model that names no domain runs in the extern module's.
        if item.signature.domain.is_none() {
            params.bind_default(self.domain);
        }
        if probe {
            let elaborator = &mut *self.elaborator;
            elaborator.probe_instance(key, item, params, budget, expr.span)?;
            return Ok(None);
        }

        let id = self
            .elaborator
            .elaborate_instance(key, item, params, budget, Some(expr.span))?;
        if self.elaborator.takes_default[id.0 as usize] {
            self.takes_default.set(true);
        }
        self.check_model(id, item, expr.span, ports, clocks)
            .map(Some)
    }

    /// The port mapping of model `id`, whose item is `item`, if it is
    /// compatible with an extern module with `ports` and `clocks`, else
    /// `IncompatibleSimModel` at `span`.
    fn check_model(
        &self,
        id: ModuleId,
        item: &ast::ModuleItem,
        span: Span,
        ports: &Signature,
        clocks: &[ClockPort],
    ) -> ElabResult<Model> {
        let elaborator = &*self.elaborator;
        let model = &elaborator.signatures[id.0 as usize];
        let written = elaborator.written[id.0 as usize].clone();
        let domains = &elaborator.domains;
        let incompatible = |problem: ModelProblem| {
            error(ElabErrorKind::IncompatibleSimModel(Box::new(problem)), span)
        };
        let model_port = |port: &Symbol| {
            declared_ports(&item.signature)
                .map(|(declared, _)| declared)
                .find(|declared| declared.name.value == *port)
                .map(|declared| declared.name.span)
        };
        let labelled = |failure: ElabError, port: &Symbol| match model_port(port) {
            Some(at) => failure.with_label(at, "the model's port"),
            None => failure,
        };

        let mut inputs = vec![0; ports.inputs.len()];
        let mut outputs = vec![0; ports.outputs.len()];
        let data = |shape: &Shape| matches!(shape, Shape::Leaf { .. } | Shape::Interface { .. });
        // The model's `reset` output of this shape, by index.
        let reset_output = |shape: &Shape| match *shape {
            Shape::Leaf {
                input: false,
                index,
            } if model.outputs[index].reset => Some(index),
            _ => None,
        };
        // The extern module's `reset` output named `name`.
        let extern_reset = |name: &Symbol| {
            ports.clocks.iter().find(|clock| {
                clock.output && clock.signal == ClockSignal::Reset && clock.name == *name
            })
        };
        for declared in ports.ports.iter().filter(|port| data(&port.shape)) {
            let Some(modeled) = model
                .ports
                .iter()
                .find(|port| port.name == declared.name && port.input == declared.input)
            else {
                return Err(incompatible(ModelProblem::MissingPort {
                    model: written,
                    port: declared.name.clone(),
                    input: declared.input,
                }));
            };
            if reset_output(&modeled.shape).is_some() {
                let problem = ModelProblem::ResetPort {
                    port: declared.name.clone(),
                    model: true,
                };
                return Err(labelled(incompatible(problem), &declared.name));
            }

            let ty = |signature: &Signature, shape: &Shape| match *shape {
                Shape::Leaf { input: true, index } => signature.inputs[index].ty,
                Shape::Leaf {
                    input: false,
                    index,
                } => signature.outputs[index].ty,
                Shape::Interface { ty, .. } => ty,
                Shape::Clock { .. } | Shape::Inout { .. } => unreachable!("a data port"),
            };
            let (expected, found) = (ty(ports, &declared.shape), ty(model, &modeled.shape));
            if expected != found {
                let problem = ModelProblem::PortType {
                    port: declared.name.clone(),
                    expected,
                    found,
                };
                return Err(labelled(incompatible(problem), &declared.name));
            }

            let (mut own, mut theirs) = (Vec::new(), Vec::new());
            declared.shape.leaves(&mut own);
            modeled.shape.leaves(&mut theirs);
            for ((input, index), (_, other)) in own.into_iter().zip(theirs) {
                let (port, modeled_port, map) = match input {
                    true => (&ports.inputs[index], &model.inputs[other], &mut inputs),
                    false => (&ports.outputs[index], &model.outputs[other], &mut outputs),
                };
                let (expected, found) = (port.domain.known(), modeled_port.domain.known());
                if expected != found {
                    let problem = ModelProblem::PortDomain {
                        port: port.written.clone(),
                        expected: domains.get(expected).name.clone(),
                        found: domains.get(found).name.clone(),
                    };
                    return Err(labelled(incompatible(problem), &declared.name));
                }
                map[index] = other;
            }
        }

        for modeled in &model.ports {
            let data_port =
                (ports.ports.iter()).any(|port| data(&port.shape) && port.name == modeled.name);
            let problem = match (reset_output(&modeled.shape), extern_reset(&modeled.name)) {
                (Some(index), Some(clock)) => {
                    let (expected, found) =
                        (clock.domain.known(), model.outputs[index].domain.known());
                    if expected == found {
                        continue;
                    }
                    ModelProblem::PortDomain {
                        port: modeled.name.clone(),
                        expected: domains.get(expected).name.clone(),
                        found: domains.get(found).name.clone(),
                    }
                }
                (None, Some(_)) if !modeled.input => ModelProblem::ResetPort {
                    port: modeled.name.clone(),
                    model: false,
                },
                (Some(_), None) if data_port => ModelProblem::ResetPort {
                    port: modeled.name.clone(),
                    model: true,
                },
                (None, _) if data_port => continue,
                _ => ModelProblem::ExtraPort {
                    model: written,
                    port: modeled.name.clone(),
                },
            };
            return Err(labelled(incompatible(problem), &modeled.name));
        }

        let module = &elaborator.modules[id.0 as usize];
        let provided = |clocking: Clocking| {
            clocks
                .iter()
                .any(|clock| !clock.output && clock.clocking == clocking)
        };
        if let Some(needed) = module.clock_ports().find(|&clocking| !provided(clocking)) {
            return Err(incompatible(ModelProblem::Needs {
                model: written,
                what: clocking_name(domains, needed),
            }));
        }

        Ok(Model {
            module: id,
            inputs,
            outputs,
        })
    }
}
