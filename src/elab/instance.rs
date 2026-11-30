//! Module instances: creating them, connecting their inputs, and
//! reading their outputs.

use crate::ast::{self, ExprKind};
use crate::ir::{DomainId, InstanceId, NodeKind};
use crate::lexer::Symbol;
use crate::source::{Span, Spanned};

use super::comptime::{Budget, ModuleNames, Names, ScopeId};
use super::domain::{Var, Variable};
use super::error::{
    ElabError, ElabErrorKind, ElabResult, TestProblem, Valueless, error, unsupported,
};
use super::generics::{NO_PARAMS, Partial, Unbound, uninferred};
use super::types::Ty;
use super::{Binding, InstanceSlot, Lowerer, PendingInstance, Value, module_ports, single_name};

/// A call's module and its generic arguments.
#[derive(Debug, Clone, Copy)]
pub(super) struct Callee<'e> {
    pub(super) name: &'e ast::Ident,
    pub(super) arguments: &'e [ast::GenericArg],
    /// The whole callee expression: `Delay::<8>`.
    pub(super) span: Span,
}

impl<'a> Lowerer<'a, '_> {
    /// The module a call instantiates, if its callee names one.
    pub(super) fn module_callee<'e>(&self, expr: &'e ast::Expr) -> Option<Callee<'e>> {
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
        let name = path.as_single()?;
        self.elaborator
            .items
            .contains_key(&name.value)
            .then_some(Callee {
                name,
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
        if self.elaborator.tests.contains(&callee.name.value) {
            let problem = TestProblem::Instantiated(callee.name.value.clone());
            return Err(error(ElabErrorKind::InvalidTest(problem), callee.span));
        }
        let item = self.elaborator.items[&callee.name.value];
        let module = &callee.name.value;
        Partial::explicit(
            module,
            &item.signature.generics,
            callee.arguments,
            self.names(),
        )
    }

    /// Whether an instance of `callee` with `partial` has arguments to infer from its inputs.
    pub(super) fn infers_from_inputs(&self, callee: Callee<'_>, partial: &Partial) -> bool {
        let item = self.elaborator.items[&callee.name.value];
        partial.is_open()
            && item
                .signature
                .inputs
                .iter()
                .any(|port| partial.binds(&port.ty))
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
        let item = self.elaborator.items[&callee.name.value];
        let module = &callee.name.value;

        if partial.is_open() {
            let parts = input_parts(item, arguments);
            let outputs = item.signature.outputs.as_slice();
            self.infer_parts(&mut partial, &parts, |partial| match (expected, outputs) {
                (Some(expected), [output]) => partial.infer(&output.ty, expected, span),
                _ => Ok(()),
            })?;
        }

        // The instance's budget covers its generic defaults, its ports and its body.
        let budget = Budget::default();
        let params = {
            let base = self.elaborator.signature_names(&NO_PARAMS, &budget, module);
            partial.finish(Some(callee.span), Unbound::Call, true, base, &|failure| {
                signature_label(failure, module, callee.span)
            })?
        };
        let index = self.instances.len();

        let mut variables: Vec<(Symbol, Var)> = Vec::new();
        for param in params.inferred() {
            variables.push((param.clone(), Var(self.variables.len() as u32)));
            self.variables.push(Variable {
                param: param.clone(),
                module: callee.name.value.clone(),
                site: callee.span,
            });
        }

        let (module, module_name, signature) = if variables.is_empty() {
            let id = self
                .elaborator
                .elaborate_instance(item, params, budget, Some(callee.span))?;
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
                    .signature_names(&params, &budget, &module_name)
            };
            // Elaborating the instance computes its ports again, so these
            // steps are given back.
            let steps = budget.steps();
            let signature = module_ports(item, names, &variables).map_err(|failure| {
                failure.with_label(
                    callee.span,
                    format!("in `{module_name}`, instantiated here"),
                )
            })?;
            budget.restore(steps);

            self.pending.push(PendingInstance {
                index,
                item,
                params,
                variables,
                site: callee.span,
                budget,
            });
            (None, module_name, signature)
        };

        let inputs = signature
            .inputs
            .iter()
            .map(|port| self.push_placeholder_wire(port.ty, span).node)
            .collect();

        let outputs = signature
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

        self.instances.push(InstanceSlot {
            module,
            module_name,
            signature,
            inputs,
            outputs,
            name: name.map(|name| name.value.clone()),
            span,
            iteration: self.module.iteration(self.current),
        });
        Ok(index)
    }

    /// Elaborates each pending instance with the domains `inferred` for
    /// its variables.
    pub(super) fn elaborate_pending(&mut self, inferred: &[DomainId]) -> ElabResult<()> {
        for pending in std::mem::take(&mut self.pending) {
            let mut params = pending.params;
            for (param, var) in &pending.variables {
                params.infer(param, inferred[var.0 as usize]);
            }

            let id = self.elaborator.elaborate_instance(
                pending.item,
                params,
                pending.budget,
                Some(pending.site),
            )?;
            let slot = &mut self.instances[pending.index];
            debug_assert_eq!(
                self.elaborator.signatures[id.0 as usize],
                slot.signature.resolved(inferred),
                "the body doesn't change the ports"
            );
            slot.module = Some(id);
        }
        Ok(())
    }

    /// Drives an instance's inputs from call arguments: positional ones in
    /// port order, named ones by name, every input exactly once.
    pub(super) fn connect_instance(
        &mut self,
        index: usize,
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<()> {
        let ports = self.instances[index].signature.inputs.clone();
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
                    .position(|port| port.name == name.value)
                    .ok_or_else(|| {
                        error(
                            ElabErrorKind::UnknownInput {
                                module: module_name.clone(),
                                port: name.value.clone(),
                            },
                            name.span,
                        )
                    })?,
                None if position < ports.len() => position,
                None => {
                    return Err(error(
                        ElabErrorKind::TooManyArguments {
                            module: module_name,
                            inputs: ports.len(),
                        },
                        argument.span,
                    ));
                }
            };

            if let Some(first) = driven[port].replace(argument.span) {
                let signal = self.input_name(index, &ports[port].name);
                return Err(error(ElabErrorKind::MultipleDrivers(signal), argument.span)
                    .with_label(first, "first connected here"));
            }

            let ty = ports[port].ty;
            let value = self.lower_expr(&argument.value, Some(ty))?;
            self.expect_type(value, ty, argument.value.span)?;

            let wire = self.instances[index].inputs[port];
            self.nodes[wire.0 as usize].span = argument.span;
            self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver: value.node };
        }

        match driven.iter().position(Option::is_none) {
            Some(port) => Err(error(
                ElabErrorKind::UndrivenSignal(self.input_name(index, &ports[port].name)),
                span,
            )),
            None => Ok(()),
        }
    }

    /// `ctr.en` for a named instance, `Counter.en` for an unnamed one.
    fn input_name(&self, index: usize, port: &Symbol) -> Symbol {
        Symbol::from(format!("{}.{port}", self.instance_name(index)).as_str())
    }

    /// `ctr` for a named instance, `Counter` or `Delay::<8>` for an unnamed one.
    fn instance_name(&self, index: usize) -> Symbol {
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
            DeferredState::Pending(_) => {
                let DeferredState::Pending(partial) =
                    std::mem::replace(&mut entry.state, DeferredState::InProgress)
                else {
                    unreachable!("the state is pending");
                };
                partial
            }
        };
        let (callee, name, arguments, span) =
            (entry.callee, entry.name, entry.arguments, entry.span);
        let outer = std::mem::replace(&mut self.current, entry.scope);

        // Module-level names don't see the locals around the read.
        let comb = self.comb.take();
        let locals = std::mem::take(&mut self.locals);
        let connected = self.with_inferred(|lowerer| {
            let instance =
                lowerer.create_with(callee, partial, Some(name), span, arguments, None)?;
            lowerer.deferred[index].state = DeferredState::Done(instance);
            lowerer.connect_instance(instance, arguments, span)?;
            Ok(instance)
        });
        self.comb = comb;
        self.locals = locals;
        self.current = outer;
        connected
    }

    /// The value of output `port` of an instance.
    fn instance_output(&self, index: usize, port: usize) -> Value {
        let instance = &self.instances[index];
        Value {
            node: instance.outputs[port],
            ty: instance.signature.outputs[port].ty,
        }
    }

    /// An instance read as a value at `span`: its output, if it has exactly one.
    pub(super) fn instance_value(&self, index: usize, span: Span) -> ElabResult<Value> {
        match self.instances[index].outputs.as_slice() {
            [_] => Ok(self.instance_output(index, 0)),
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

    /// `ctr.count`, or `Counter(...).count`.
    pub(super) fn lower_instance_field(
        &mut self,
        base: &ast::Expr,
        field: &Spanned<ast::FieldName>,
        span: Span,
    ) -> ElabResult<Value> {
        let index = match &base.kind {
            ExprKind::Path(path) => {
                let binding = self.binding(&single_name(path)?.value);
                match self.instance_binding(binding)? {
                    Some(index) => index,
                    None => return Err(unsupported("fields of this value", span)),
                }
            }
            ExprKind::Call { arguments, .. } => match self.module_callee(base) {
                Some(callee) => self.instantiate_call(callee, arguments, base.span, None)?,
                None => return Err(unsupported("fields of this value", span)),
            },
            _ => return Err(unsupported("fields of this value", span)),
        };

        let ast::FieldName::Named(port) = &field.value else {
            return Err(unsupported("tuple fields", field.span));
        };
        let instance = &self.instances[index];
        match instance
            .signature
            .outputs
            .iter()
            .position(|output| output.name == *port)
        {
            Some(position) => Ok(self.instance_output(index, position)),
            None => Err(error(
                ElabErrorKind::UnknownOutput {
                    module: instance.module_name.clone(),
                    port: port.clone(),
                },
                field.span,
            )),
        }
    }

    /// The error for assigning to a field other than a register's `next`.
    /// Instance outputs can't be assigned, and other fields aren't supported yet.
    pub(super) fn field_assignment_error(&self, target: &ast::Expr) -> ElabError {
        if let ExprKind::Field { value, field } = &target.kind
            && let ExprKind::Path(path) = &value.kind
            && let Some(name) = path.as_single()
            && let Some(Binding::Instance(_) | Binding::Deferred(_)) = self.binding(&name.value)
            && let ast::FieldName::Named(port) = &field.value
        {
            let signal = Symbol::from(format!("{}.{port}", name.value).as_str());
            return error(ElabErrorKind::NotAssignable(signal), target.span);
        }
        unsupported("assigning to fields", target.span)
    }
}

/// `failure`, an error in the signature of `module`, labelled with the instantiation `site`.
fn signature_label(failure: ElabError, module: &Symbol, site: Span) -> ElabError {
    failure.with_label(site, format!("in `{module}`, instantiated here"))
}

/// The inputs `arguments` connect, each with the type its port is declared
/// with. Arguments that name no input, or repeat one, are left to
/// `connect_instance` to report.
fn input_parts<'a, 'e>(
    item: &'a ast::ModuleItem,
    arguments: &'e [ast::Argument],
) -> Vec<(&'a ast::Type, &'e ast::Expr)> {
    let ports = &item.signature.inputs;
    let mut seen = vec![false; ports.len()];
    let mut parts = Vec::new();
    for (position, argument) in arguments.iter().enumerate() {
        let port = match &argument.name {
            Some(name) => ports.iter().position(|port| port.name.value == name.value),
            None => (position < ports.len()).then_some(position),
        };
        if let Some(port) = port
            && !std::mem::replace(&mut seen[port], true)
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
    pub(super) state: DeferredState<'a>,
}

pub(super) enum DeferredState<'a> {
    /// Not created yet, with its explicit arguments.
    Pending(Partial<'a>),
    InProgress,
    Done(usize),
}
