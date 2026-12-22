//! Module instances: creating them, connecting their inputs, and
//! reading their outputs.

use crate::ast::{self, ExprKind};
use crate::ir::{DomainId, InstanceId, NodeId, NodeKind, Signal as ClockSignal};
use crate::lexer::Symbol;
use crate::resolve::Resolver;
use crate::source::{Span, Spanned};

use super::comb::Target;
use super::comptime::{Budget, ModuleNames, Names, ScopeId};
use super::domain::{Var, Variable};
use super::error::{
    DirectionProblem, ElabError, ElabErrorKind, ElabResult, TestProblem, Valueless, error, reported,
};
use super::extern_module::clock_type;
use super::generics::{NO_PARAMS, Open, Partial, Unbound, uninferred};
use super::interface::{DeclaredPort, InterfaceValue, Member, Shape, not_a_value};
use super::types::Ty;
use super::{
    Binding, Drivers, InstanceSlot, Lowerer, PendingInstance, Signal, Value, item_inputs,
    item_outputs, module_ports, signal_name, single_name,
};

/// A call's module and its generic arguments.
#[derive(Debug, Clone, Copy)]
pub(super) struct Callee<'e> {
    /// The segment that names the module.
    pub(super) name: &'e ast::Ident,
    /// The module's item key.
    pub(super) key: &'e Symbol,
    pub(super) arguments: &'e [ast::GenericArg],
    /// The whole callee expression: `Delay::<8>`.
    pub(super) span: Span,
}

impl<'a> Lowerer<'a, '_> {
    /// The module a call instantiates, if its callee names one. A pipeline
    /// is not one: its call is a value.
    pub(super) fn module_callee<'e>(&self, expr: &'e ast::Expr) -> Option<Callee<'e>>
    where
        'a: 'e,
    {
        self.item_callee(expr)
            .filter(|callee| !self.elaborator.pipelines.contains_key(callee.key))
    }

    /// The module or pipeline a call instantiates, if its callee names one.
    pub(super) fn item_callee<'e>(&self, expr: &'e ast::Expr) -> Option<Callee<'e>>
    where
        'a: 'e,
    {
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return None;
        };
        let (target, arguments): (&ast::Expr, &[ast::GenericArg]) = match &callee.kind {
            ExprKind::Generic { target, arguments } => (target.as_ref(), arguments.as_slice()),
            _ => (callee, &[]),
        };
        let ExprKind::Path(path) = &target.kind else {
            return None;
        };
        // A path that fails to resolve is reported where it is lowered as a value.
        let found = self.names().path_item(path).ok()??;
        if !found.rest.is_empty() {
            return None;
        }
        let resolver: &'a Resolver = self.elaborator.resolver;
        let key = resolver.key(&found.key)?;
        if !self.elaborator.items.contains_key(key) {
            return None;
        }
        Some(Callee {
            name: found.name,
            key,
            arguments,
            span: callee.span,
        })
    }

    /// Whether `expr` names an instance. On an instance, `.next` is the
    /// output `next`, not a register's next value.
    pub(super) fn is_instance(&self, expr: &ast::Expr) -> bool {
        let ExprKind::Path(path) = &expr.kind else {
            return false;
        };
        path.as_single().is_some_and(|name| {
            matches!(
                self.binding(&name.value),
                Some(Binding::Instance(_) | Binding::Deferred(_))
            )
        })
    }

    /// The explicit generic arguments of `callee`'s module, or `InvalidTest`
    /// if it is a test module.
    pub(super) fn explicit_arguments(&self, callee: Callee<'_>) -> ElabResult<Partial<'a>> {
        if self.elaborator.tests.contains(callee.key) {
            let problem = TestProblem::Instantiated(callee.name.value.clone());
            return Err(error(ElabErrorKind::InvalidTest(problem), callee.span));
        }
        let item = self.elaborator.items[callee.key];
        let module = &callee.name.value;
        Partial::explicit(
            module,
            callee.key,
            &item.signature.generics,
            callee.arguments,
            self.names(),
        )
    }

    /// Whether an instance of `callee` with `partial` has arguments to infer from its inputs.
    pub(super) fn infers_from_inputs(&self, callee: Callee<'_>, partial: &Partial) -> bool {
        let item = self.elaborator.items[callee.key];
        let external = self.elaborator.externs.contains_key(callee.key);
        partial.is_open()
            && item_inputs(item, external).iter().any(|port| {
                !is_inout(port)
                    && partial.binds(&port.ty, self.elaborator.resolver, &self.elaborator.types)
            })
    }

    /// Creates an instance of `callee` connected to `arguments`, whose
    /// single output, if it is read as a value, is `expected`.
    pub(super) fn create_instance(
        &mut self,
        callee: Callee<'_>,
        name: Option<&ast::Ident>,
        span: Span,
        arguments: &[ast::Argument],
        expected: Option<Ty>,
    ) -> ElabResult<usize> {
        let partial = self.explicit_arguments(callee)?;
        self.create_with(callee, partial, name, span, arguments, expected)
    }

    /// Creates an instance of `callee` with the explicit arguments of
    /// `partial`. Each parameter they leave open is inferred from the
    /// inputs in `arguments`, then from `expected`, then from its default.
    /// Inputs lowered for it stay in `inferred` for `connect_instance`,
    /// which the caller runs within `with_inferred`. Each input gets a placeholder
    /// wire for `connect_instance` to drive, each output a node that reads
    /// it. An instance with domain parameters to infer stays pending until
    /// `elaborate_pending`.
    pub(super) fn create_with(
        &mut self,
        callee: Callee<'_>,
        mut partial: Partial<'a>,
        name: Option<&ast::Ident>,
        span: Span,
        arguments: &[ast::Argument],
        expected: Option<Ty>,
    ) -> ElabResult<usize> {
        let item = self.elaborator.items[callee.key];
        let module = &callee.name.value;
        let external = self.elaborator.externs.contains_key(callee.key);

        if partial.is_open() {
            let parts = input_parts(item, external, arguments);
            let outputs = item_outputs(item);
            let resolver = self.elaborator.resolver;
            self.infer_parts(&mut partial, &parts, true, |partial| {
                match (expected, &outputs[..]) {
                    (Some(expected), [output]) if !external || clock_type(&output.ty).is_none() => {
                        partial.infer(&output.ty, expected, span, resolver)
                    }
                    _ => Ok(()),
                }
            })?;
        }

        // The instance's budget covers its generic defaults, its ports and its body.
        let budget = Budget::default();
        let mut params = {
            let base = self
                .elaborator
                .signature_names(callee.key, &NO_PARAMS, &budget, module);
            partial.finish(Some(callee.span), Unbound::Call, true, base, &|failure| {
                signature_label(failure, module, callee.span)
            })?
        };
        if item.signature.domain.is_none() {
            params.infer_default();
        }
        let index = self.instances.len();

        let mut variables: Vec<(Open, Var)> = Vec::new();
        for open in params.inferred() {
            variables.push((open.clone(), Var(self.variables.len() as u32)));
            self.variables.push(Variable {
                open,
                module: callee.name.value.clone(),
                site: callee.span,
            });
        }

        let (module, module_name, signature) = if variables.is_empty() {
            let id = self.elaborator.elaborate_instance(
                callee.key.clone(),
                item,
                params,
                budget,
                Some(callee.span),
            )?;
            let module_name = self.elaborator.written[id.0 as usize].clone();
            let signature = self.elaborator.signatures[id.0 as usize].clone();
            (Some(id), module_name, signature)
        } else {
            let module_name = params.written(&callee.name.value, &self.elaborator.domains);

            // Errors in the callee's signature are reported with the call site.
            let constants = ModuleNames::new(item);
            let names = Names {
                module: Some(&constants),
                ..self
                    .elaborator
                    .signature_names(callee.key, &params, &budget, &module_name)
            };
            // Elaborating the instance computes its ports again, so these
            // steps are given back.
            let steps = budget.steps();
            let pipeline = self.elaborator.pipelines.get(callee.key).copied();
            let mut errors = Vec::new();
            let signature = module_ports(item, names, &variables, pipeline, external, &mut errors);
            let label = format!("in `{module_name}`, instantiated here");
            for failure in errors {
                self.record(failure.with_label(callee.span, label.clone()));
            }
            let signature =
                signature.map_err(|failure| failure.with_label(callee.span, label.clone()))?;
            budget.restore(steps);

            self.pending.push(PendingInstance {
                index,
                key: callee.key.clone(),
                item,
                params,
                variables,
                site: callee.span,
                budget,
            });
            (None, module_name, signature)
        };

        let inputs: Vec<NodeId> = signature
            .inputs
            .iter()
            .map(|port| self.push_placeholder_wire(port.ty, span).node)
            .collect();

        let outputs: Vec<NodeId> = signature
            .outputs
            .iter()
            .enumerate()
            .map(|(port, output)| {
                let kind = NodeKind::InstanceOutput {
                    instance: InstanceId(index as u32),
                    port,
                };
                self.push_value(kind, output.ty, span).node
            })
            .collect();

        // Interface fields that are inputs of the instance are driven from
        // this module, each as a signal of its own.
        let instance_name = match name {
            Some(name) => name.value.clone(),
            None => module_name.clone(),
        };
        let let_slots = &mut self.let_slots;
        let interfaces = signature
            .ports
            .iter()
            .map(|port| match &port.shape {
                Shape::Leaf { .. } | Shape::Clock { .. } | Shape::Inout { .. } => None,
                shape => Some(Lowerer::interface_value(
                    shape,
                    &format!("{instance_name}.{}", port.name),
                    true,
                    &mut |input, index| {
                        (!input).then(|| Value {
                            node: outputs[index],
                            ty: signature.outputs[index].ty,
                        })
                    },
                    &mut |_, index, written| {
                        let wire = Value {
                            node: inputs[index],
                            ty: signature.inputs[index].ty,
                        };
                        let_slots.push(Signal {
                            name: Symbol::from(written),
                            wire,
                            drivers: Drivers::default(),
                            span,
                        });
                        Target::Let(let_slots.len() - 1)
                    },
                )),
            })
            .collect();

        let inouts = vec![None; signature.inouts.len()];
        let pinned = name.and_then(|name| self.take_pin(&name.value, Some(index)));
        let attributes = name.map_or_else(Vec::new, |name| self.take_attributes(&name.value));
        self.instances.push(InstanceSlot {
            module,
            module_name,
            signature,
            inputs,
            outputs,
            inouts,
            interfaces,
            name: name.map(|name| name.value.clone()),
            pinned,
            attributes,
            span,
            iteration: self.iteration(),
        });
        Ok(index)
    }

    /// Probes each pending instance that leaves only its default domain to
    /// inference, in this module's default domain. This module has an
    /// error or is itself probed, so its domains are not inferred, and the
    /// instances' errors that depend on no domain are still reported.
    pub(super) fn elaborate_unplaced(&mut self) {
        for pending in std::mem::take(&mut self.pending) {
            let [(Open::Default, _)] = pending.variables[..] else {
                continue;
            };
            let mut params = pending.params;
            params.infer(&Open::Default, self.domain);
            let probed = self.elaborator.probe_instance(
                pending.key,
                pending.item,
                params,
                pending.budget,
                pending.site,
            );
            match probed {
                Ok(id) => self.instances[pending.index].module = id,
                Err(failure) => self.record(failure),
            }
        }
    }

    /// Elaborates each pending instance with the domains `inferred` for
    /// its variables. `defaulted` is whether nothing but this module's
    /// default domain determined each variable. This module takes its
    /// default domain where it determined the default domain of an
    /// instance that takes its own.
    pub(super) fn elaborate_pending(
        &mut self,
        inferred: &[DomainId],
        defaulted: &[bool],
    ) -> ElabResult<()> {
        // An instance with an error does not stop the others.
        let mut failed = None;
        for pending in std::mem::take(&mut self.pending) {
            let mut params = pending.params;
            let mut follows = false;
            for (open, var) in &pending.variables {
                params.infer(open, inferred[var.0 as usize]);
                follows |= *open == Open::Default && defaulted[var.0 as usize];
            }

            let elaborated = self.elaborator.elaborate_instance(
                pending.key,
                pending.item,
                params,
                pending.budget,
                Some(pending.site),
            );
            let id = match elaborated {
                Ok(id) => id,
                Err(failure) => {
                    self.record(failure);
                    failed.get_or_insert(pending.site);
                    continue;
                }
            };
            if follows && self.elaborator.takes_default[id.0 as usize] {
                self.takes_default.set(true);
            }
            let slot = &mut self.instances[pending.index];
            debug_assert_eq!(
                self.elaborator.signatures[id.0 as usize],
                slot.signature.resolved(inferred),
                "the body doesn't change the ports"
            );
            slot.module = Some(id);
        }
        failed.map_or(Ok(()), |site| Err(reported(site)))
    }

    /// Drives an instance's inputs from call arguments: positional ones in
    /// port order, named ones by name, every input exactly once. An
    /// interface input is connected to its argument with `<>`, and an
    /// `inout` port to an `inout` port of this module. An extern module's
    /// `clock` and `reset` inputs take no argument.
    pub(super) fn connect_instance(
        &mut self,
        index: usize,
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<()> {
        let signature = &self.instances[index].signature;
        let ports: Vec<(usize, DeclaredPort)> = signature
            .ports
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, port)| port.input && !matches!(port.shape, Shape::Clock { .. }))
            .collect();
        let clocks: Vec<(Symbol, Span, ClockSignal)> = signature
            .clocks
            .iter()
            .filter(|clock| !clock.output)
            .map(|clock| (clock.name.clone(), clock.span, clock.signal))
            .collect();
        let module_name = self.instances[index].module_name.clone();

        if let Some(first) = arguments.first()
            && let Some(mixed) = arguments
                .iter()
                .find(|argument| argument.name.is_some() != first.name.is_some())
        {
            return Err(error(ElabErrorKind::MixedArguments, mixed.span));
        }

        let mut driven: Vec<Option<Span>> = vec![None; ports.len()];
        for (position, argument) in arguments.iter().enumerate() {
            let port = match &argument.name {
                Some(name) => ports
                    .iter()
                    .position(|(_, port)| port.name == name.value)
                    .ok_or_else(|| {
                        let unknown = error(
                            ElabErrorKind::UnknownInput {
                                module: module_name.clone(),
                                port: name.value.clone(),
                            },
                            name.span,
                        );
                        match clocks.iter().find(|(clock, ..)| *clock == name.value) {
                            Some(&(_, declared, signal)) => unknown.with_label(
                                declared,
                                format!(
                                    "`{}` is connected to its domain's {} and takes no argument",
                                    name.value,
                                    signal_name(signal)
                                ),
                            ),
                            None => unknown,
                        }
                    })?,
                None if position < ports.len() => position,
                None => {
                    return Err(error(
                        ElabErrorKind::ArgumentCount {
                            callee: module_name,
                            expected: ports.len(),
                            found: arguments.len(),
                        },
                        argument.span,
                    ));
                }
            };

            let (declared, port_shape) = &ports[port];
            if let Some(first) = driven[port].replace(argument.span) {
                let signal = self.input_name(index, &port_shape.name);
                return Err(error(ElabErrorKind::MultipleDrivers(signal), argument.span)
                    .with_label(first, "first connected here"));
            }

            let leaf = match port_shape.shape {
                Shape::Leaf { index: leaf, .. } => leaf,
                Shape::Interface { ty, .. } => {
                    let value = self.interface_operand(&argument.value)?;
                    if value.ty != ty && !(value.bundle && value.ty == ty.flip()) {
                        return Err(error(
                            ElabErrorKind::TypeMismatch {
                                expected: ty,
                                actual: value.ty,
                            },
                            argument.value.span,
                        ));
                    }
                    let port_value = self.instances[index].interfaces[*declared]
                        .clone()
                        .expect("an interface port has a value");
                    self.connect_interfaces(&port_value, &value, argument.span)?;
                    continue;
                }
                Shape::Inout { index: inout } => {
                    let written = self.input_name(index, &port_shape.name);
                    self.connect_inout(index, inout, written, argument)?;
                    continue;
                }
                Shape::Clock { .. } => unreachable!("clock inputs take no argument"),
            };

            let ty = self.instances[index].signature.inputs[leaf].ty;
            let value = self.lower_expr(&argument.value, Some(ty))?;
            self.expect_type(value, ty, argument.value.span)?;

            let wire = self.instances[index].inputs[leaf];
            self.nodes[wire.0 as usize].span = argument.span;
            self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver: value.node };
        }

        let Some(port) = driven.iter().position(Option::is_none) else {
            return Ok(());
        };
        let inout = matches!(ports[port].1.shape, Shape::Inout { .. });
        let port = ports[port].1.name.clone();
        let missing = error(
            ElabErrorKind::MissingArgument {
                instance: self.instance_name(index),
                port: port.clone(),
                inout,
            },
            span,
        );
        let assigned = self.instances[index]
            .name
            .as_ref()
            .and_then(|instance| first_assignment(self.module.body, span, instance, &port));
        Err(match assigned {
            Some(at) => missing.with_label(
                at,
                "an instance's inputs are connected in its call, not assigned",
            ),
            None => missing,
        })
    }

    /// Connects `inout` port `inout` of instance `index`, `written` in
    /// messages, to the `inout` port of this module `argument` names.
    fn connect_inout(
        &mut self,
        index: usize,
        inout: usize,
        written: Symbol,
        argument: &ast::Argument,
    ) -> ElabResult<()> {
        let invalid = || {
            let problem = DirectionProblem::Argument(written.clone());
            error(
                ElabErrorKind::InvalidDirection(problem),
                argument.value.span,
            )
        };
        let ExprKind::Path(path) = &argument.value.kind else {
            return Err(invalid());
        };
        let Some(name) = path.as_single() else {
            return Err(invalid());
        };
        let Some(Binding::Inout(port)) = self.binding(&name.value) else {
            return Err(invalid());
        };
        let expected = self.instances[index].signature.inouts[inout].ty;
        let actual = self.inouts[port].0;
        if actual != expected {
            return Err(error(
                ElabErrorKind::TypeMismatch { expected, actual },
                argument.value.span,
            ));
        }
        if let Some(first) = self.inouts[port].1.replace(argument.span) {
            return Err(error(
                ElabErrorKind::MultipleDrivers(name.value.clone()),
                argument.span,
            )
            .with_label(first, "first connected here"));
        }
        self.instances[index].inouts[inout] = Some(port);
        Ok(())
    }

    /// `ctr.en` for a named instance, `Counter.en` for an unnamed one.
    fn input_name(&self, index: usize, port: &Symbol) -> Symbol {
        Symbol::from(format!("{}.{port}", self.instance_name(index)).as_str())
    }

    /// `ctr` for a named instance, `Counter` or `Delay::<8>` for an unnamed one.
    pub(super) fn instance_name(&self, index: usize) -> Symbol {
        let instance = &self.instances[index];
        match &instance.name {
            Some(name) => name.clone(),
            None => instance.module_name.clone(),
        }
    }

    /// Creates and connects an unnamed instance for `Module(...)`, whose
    /// single output, if it is read as a value, is `expected`.
    pub(super) fn instantiate_call(
        &mut self,
        callee: Callee<'_>,
        arguments: &[ast::Argument],
        span: Span,
        expected: Option<Ty>,
    ) -> ElabResult<usize> {
        self.with_inferred(|lowerer| {
            let index = lowerer.create_instance(callee, None, span, arguments, expected)?;
            lowerer.connect_instance(index, arguments, span)?;
            Ok(index)
        })
    }

    /// `Module(...)` used as a value of type `expected`.
    pub(super) fn lower_inline_instance(
        &mut self,
        callee: Callee<'_>,
        arguments: &[ast::Argument],
        span: Span,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        let index = self.instantiate_call(callee, arguments, span, expected)?;
        self.instance_value(index, callee.name.span)
    }

    /// The instance a module-level name is bound to, created now if it was deferred.
    pub(super) fn instance_binding(
        &mut self,
        binding: Option<Binding>,
    ) -> ElabResult<Option<usize>> {
        match binding {
            Some(Binding::Instance(index)) => Ok(Some(index)),
            Some(Binding::Deferred(index)) => self.force_deferred(index).map(Some),
            _ => Ok(None),
        }
    }

    /// Creates and connects deferred instance `index` in its scope, unless it already is.
    pub(super) fn force_deferred(&mut self, index: usize) -> ElabResult<usize> {
        let entry = &mut self.deferred[index];
        let partial = match &mut entry.state {
            DeferredState::Done(instance) => return Ok(*instance),
            DeferredState::InProgress => {
                return Err(uninferred(&entry.open, entry.callee.span));
            }
            DeferredState::Failed => return Err(reported(entry.callee.span)),
            DeferredState::Pending(_) => {
                let DeferredState::Pending(partial) =
                    std::mem::replace(&mut entry.state, DeferredState::InProgress)
                else {
                    unreachable!("the state is pending");
                };
                partial
            }
        };
        let (callee, name, arguments, span, annotation) = (
            entry.callee,
            entry.name,
            entry.arguments,
            entry.span,
            entry.annotation,
        );
        let outer = std::mem::replace(&mut self.current, entry.scope);

        // Module-level names don't see the locals around the read.
        let comb = self.comb.take();
        let locals = std::mem::take(&mut self.locals);
        let connected = self.with_inferred(|lowerer| {
            let expected = annotation.map(|(ty, _)| ty);
            let instance =
                lowerer.create_with(callee, partial, Some(name), span, arguments, expected)?;
            lowerer.deferred[index].state = DeferredState::Done(instance);
            if let Some(annotation) = annotation {
                lowerer.check_annotation(instance, annotation, name, span)?;
            }
            lowerer.connect_instance(instance, arguments, span)?;
            Ok(instance)
        });
        self.comb = comb;
        self.locals = locals;
        self.current = outer;
        if connected.is_err() && matches!(self.deferred[index].state, DeferredState::InProgress) {
            self.deferred[index].state = DeferredState::Failed;
        }
        connected
    }

    /// The value of declared output `port` of an instance, which isn't an
    /// interface, a clock or a reset.
    fn instance_output(&self, index: usize, port: &DeclaredPort, span: Span) -> ElabResult<Value> {
        let instance = &self.instances[index];
        match port.shape {
            Shape::Leaf { index: leaf, .. } if instance.signature.outputs[leaf].reset => {
                let name = format!("{}.{}", self.instance_name(index), port.name);
                Err(error(
                    ElabErrorKind::NotAValue {
                        name: Symbol::from(name.as_str()),
                        what: Valueless::Clocking("reset"),
                    },
                    span,
                ))
            }
            Shape::Leaf { index: leaf, .. } => Ok(Value {
                node: instance.outputs[leaf],
                ty: instance.signature.outputs[leaf].ty,
            }),
            Shape::Interface { ty, .. } => Err(not_a_value(ty.flip(), span)),
            Shape::Clock { index: clock } => {
                let signal = match instance.signature.clocks[clock].signal {
                    ClockSignal::Clock => "clock",
                    ClockSignal::Reset => "reset",
                };
                let name = format!("{}.{}", self.instance_name(index), port.name);
                Err(error(
                    ElabErrorKind::NotAValue {
                        name: Symbol::from(name.as_str()),
                        what: Valueless::Clocking(signal),
                    },
                    span,
                ))
            }
            Shape::Inout { .. } => {
                let name = format!("{}.{}", self.instance_name(index), port.name);
                Err(error(
                    ElabErrorKind::NotAValue {
                        name: Symbol::from(name.as_str()),
                        what: Valueless::Inout,
                    },
                    span,
                ))
            }
        }
    }

    /// Checks the single output of `instance`, which `let name: T = ...;`
    /// binds at `span`, against the annotation `T` and its domain.
    pub(super) fn check_annotation(
        &mut self,
        instance: usize,
        (ty, domain): (Ty, Option<DomainId>),
        name: &ast::Ident,
        span: Span,
    ) -> ElabResult<()> {
        let output = self.instance_value(instance, span)?;
        self.expect_type(output, ty, span)?;
        if let Some(domain) = domain {
            self.pinned_wire(output, domain, name, span);
        }
        Ok(())
    }

    /// An instance read as a value at `span`: its output, if it has exactly one.
    pub(super) fn instance_value(&self, index: usize, span: Span) -> ElabResult<Value> {
        let outputs: Vec<&DeclaredPort> =
            self.instances[index].signature.declared_outputs().collect();
        match outputs.as_slice() {
            [output] => self.instance_output(index, output, span),
            outputs => Err(error(
                ElabErrorKind::NotAValue {
                    name: self.instance_name(index),
                    what: Valueless::Instance {
                        outputs: outputs.len(),
                    },
                },
                span,
            )),
        }
    }

    /// The interface output `port` of an instance, or `None` if it has no such interface output.
    pub(super) fn instance_interface(&self, index: usize, port: &Symbol) -> Option<InterfaceValue> {
        let instance = &self.instances[index];
        let declared = instance
            .signature
            .ports
            .iter()
            .position(|declared| !declared.input && declared.name == *port)?;
        instance.interfaces[declared].clone()
    }

    /// The single output of an instance, if it has exactly one and it is an interface.
    pub(super) fn single_interface_output(&self, index: usize) -> Option<InterfaceValue> {
        let instance = &self.instances[index];
        let mut outputs = (0..instance.signature.ports.len())
            .filter(|&declared| !instance.signature.ports[declared].input);
        match (outputs.next(), outputs.next()) {
            (Some(declared), None) => instance.interfaces[declared].clone(),
            _ => None,
        }
    }

    /// Field `name` of the single interface output of instance `index`,
    /// with its name as written: `s.valid`. `None` if the instance has an
    /// output of that name, which comes first, or no such field.
    pub(super) fn instance_member(&self, index: usize, name: &Symbol) -> Option<(Member, Symbol)> {
        let instance = &self.instances[index];
        let inout = |declared: &DeclaredPort| matches!(declared.shape, Shape::Inout { .. });
        let port = |declared: &&DeclaredPort| !declared.input || inout(declared);
        if instance
            .signature
            .ports
            .iter()
            .filter(port)
            .any(|declared| declared.name == *name)
        {
            return None;
        }
        let output = self.single_interface_output(index)?;
        let (_, member) = output.fields.iter().find(|(field, _)| field == name)?;
        let written = format!("{}.{name}", self.instance_name(index));
        Some((member.clone(), Symbol::from(written.as_str())))
    }

    /// `ctr.count`, or `Counter(...).count`.
    pub(super) fn lower_instance_field(
        &mut self,
        base: &ast::Expr,
        field: &Spanned<ast::FieldName>,
        span: Span,
    ) -> ElabResult<Value> {
        let not_instance = "the caller checks for an instance or a module call";
        let index = match &base.kind {
            ExprKind::Path(path) => {
                let binding = self.binding(&single_name(path)?.value);
                self.instance_binding(binding)?.expect(not_instance)
            }
            ExprKind::Call { arguments, .. } => {
                let callee = self.module_callee(base).expect(not_instance);
                self.instantiate_call(callee, arguments, base.span, None)?
            }
            _ => unreachable!("{not_instance}"),
        };

        let instance = &self.instances[index];
        let port = match &field.value {
            ast::FieldName::Named(port) => port.clone(),
            ast::FieldName::Index(index) => {
                return Err(error(
                    ElabErrorKind::UnknownOutput {
                        module: instance.module_name.clone(),
                        port: Symbol::from(index.to_string().as_str()),
                    },
                    field.span,
                ));
            }
        };
        let port = &port;
        let inout = |declared: &&DeclaredPort| matches!(declared.shape, Shape::Inout { .. });
        match instance
            .signature
            .ports
            .iter()
            .filter(|declared| !declared.input || inout(declared))
            .find(|output| output.name == *port)
        {
            Some(output) => self.instance_output(index, output, span),
            None => match self.instance_member(index, port) {
                Some((Member::Interface(value), _)) => Err(not_a_value(value.ty, span)),
                Some((member, written)) => self.read_member(member, written, span),
                None => Err(error(
                    ElabErrorKind::UnknownOutput {
                        module: self.instances[index].module_name.clone(),
                        port: port.clone(),
                    },
                    field.span,
                )),
            },
        }
    }

    /// `NotAssignable` for assigning to a field of an instance, or to a
    /// field other than a register's `next` in a `comb` block.
    pub(super) fn field_assignment_error(&self, target: &ast::Expr) -> ElabError {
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
        if let Some(name) = path.as_single()
            && !matches!(
                self.binding(&name.value),
                Some(Binding::Instance(_) | Binding::Deferred(_))
            )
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

/// `failure`, an error in the signature of `module`, labelled with the instantiation `site`.
fn signature_label(failure: ElabError, module: &Symbol, site: Span) -> ElabError {
    failure.with_label(site, format!("in `{module}`, instantiated here"))
}

/// Whether `port` is declared `inout`.
fn is_inout(port: &ast::Port) -> bool {
    port.direction
        .as_ref()
        .is_some_and(|direction| direction.value == ast::Direction::Inout)
}

/// The inputs `arguments` connect, each with the type its port is declared
/// with. Arguments that name no input, or repeat one, are left to
/// `connect_instance` to report, and `inout` ports bind no generic arguments.
fn input_parts<'a, 'e>(
    item: &'a ast::ModuleItem,
    external: bool,
    arguments: &'e [ast::Argument],
) -> Vec<(&'a ast::Type, &'e ast::Expr)> {
    let ports = item_inputs(item, external);
    let mut seen = vec![false; ports.len()];
    let mut parts = Vec::new();
    for (position, argument) in arguments.iter().enumerate() {
        let port = match &argument.name {
            Some(name) => ports.iter().position(|port| port.name.value == name.value),
            None => (position < ports.len()).then_some(position),
        };
        if let Some(port) = port
            && !std::mem::replace(&mut seen[port], true)
            && !is_inout(ports[port])
        {
            parts.push((&ports[port].ty, &argument.value));
        }
    }
    parts
}

/// A named instance whose arguments are inferred from its inputs, created
/// at its first use or when the connect pass starts.
pub(super) struct DeferredInstance<'a> {
    pub(super) callee: Callee<'a>,
    pub(super) name: &'a ast::Ident,
    pub(super) arguments: &'a [ast::Argument],
    pub(super) span: Span,
    pub(super) scope: ScopeId,
    /// The first parameter to infer, which a dependency on its own outputs leaves undetermined.
    pub(super) open: Symbol,
    /// The type, and the domain, that the `let` gives its single output.
    pub(super) annotation: Option<(Ty, Option<DomainId>)>,
    pub(super) state: DeferredState<'a>,
}

pub(super) enum DeferredState<'a> {
    /// Not created yet, with its explicit arguments.
    Pending(Partial<'a>),
    InProgress,
    Done(usize),
    /// Creating it has an error.
    Failed,
}

/// The target of the first assignment to input `port` of instance
/// `instance`, or to a part of it, in the block of `body` whose `let`
/// creates the instance at `call` and the blocks inside it.
fn first_assignment(
    body: &ast::Block,
    call: Span,
    instance: &Symbol,
    port: &Symbol,
) -> Option<Span> {
    let mut declaring = None;
    blocks(body, &mut |block| {
        let declares = block
            .statements
            .iter()
            .any(|statement| match &statement.kind {
                ast::StmtKind::Let {
                    value: Some(value), ..
                } => value.span.start <= call.start && call.end <= value.span.end,
                _ => false,
            });
        if declares && declaring.is_none() {
            declaring = Some(block);
        }
    });

    let mut first: Option<Span> = None;
    blocks(declaring?, &mut |block| {
        for statement in &block.statements {
            if let ast::StmtKind::Assign { target, .. } = &statement.kind
                && assigns_input(target, instance, port)
                && first.is_none_or(|first| target.span.start < first.start)
            {
                first = Some(target.span);
            }
        }
    });
    first
}

/// Calls `visit` on `block` and on every block of statements inside it.
fn blocks<'b>(block: &'b ast::Block, visit: &mut impl FnMut(&'b ast::Block)) {
    visit(block);
    for statement in &block.statements {
        match &statement.kind {
            ast::StmtKind::For { body, .. } => blocks(body, visit),
            ast::StmtKind::Expr(expr) => expr_blocks(expr, visit),
            _ => {}
        }
    }
    if let Some(tail) = &block.tail {
        expr_blocks(tail, visit);
    }
}

/// `blocks` for the blocks of a block-like expression.
fn expr_blocks<'b>(expr: &'b ast::Expr, visit: &mut impl FnMut(&'b ast::Block)) {
    match &expr.kind {
        ast::ExprKind::Block(block) | ast::ExprKind::Comb(block) => blocks(block, visit),
        ast::ExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            blocks(then_branch, visit);
            if let Some(branch) = else_branch {
                expr_blocks(branch, visit);
            }
        }
        ast::ExprKind::Match { arms, .. } => {
            for arm in arms {
                expr_blocks(&arm.body, visit);
            }
        }
        _ => {}
    }
}

/// Whether `target` is `instance.port`, or a field, element or slice of it.
fn assigns_input(target: &ast::Expr, instance: &Symbol, port: &Symbol) -> bool {
    match &target.kind {
        ast::ExprKind::Field { value, field } => match (&value.kind, &field.value) {
            (ast::ExprKind::Path(path), ast::FieldName::Named(name)) => {
                name == port && path.as_single().is_some_and(|base| base.value == *instance)
            }
            _ => assigns_input(value, instance, port),
        },
        ast::ExprKind::Index { value, .. } | ast::ExprKind::Slice { value, .. } => {
            assigns_input(value, instance, port)
        }
        _ => false,
    }
}
