//! Module instances: creating them, connecting their inputs, and
//! reading their outputs.

use crate::ast::{self, ExprKind};
use crate::ir::{Instance, InstanceId, NodeKind};
use crate::lexer::Symbol;
use crate::source::{Span, Spanned};

use super::error::{ElabError, ElabErrorKind, ElabResult, error, unsupported};
use super::{Binding, Lowerer, Value, single_name};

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
        path.as_single()
            .is_some_and(|name| matches!(self.scope.get(&name.value), Some(Binding::Instance(_))))
    }

    /// Creates an instance of `module`. Each input gets a placeholder wire
    /// for `connect_instance` to drive, each output a node that reads it.
    pub(super) fn create_instance(
        &mut self,
        callee: Callee<'_>,
        name: Option<&ast::Ident>,
        span: Span,
    ) -> ElabResult<usize> {
        let item = self.elaborator.items[&callee.name.value];
        let params =
            self.elaborator
                .bind(item, callee.arguments, self.names(), Some(callee.span))?;
        let id = self
            .elaborator
            .elaborate_instance(item, params, Some(callee.span))?;
        let ports = self.elaborator.signatures[id.0 as usize].clone();
        let index = self.instances.len();

        let inputs = ports
            .inputs
            .iter()
            .map(|(_, ty)| self.push_placeholder_wire(*ty, span).node)
            .collect();

        let outputs = (0..ports.outputs.len())
            .map(|port| {
                let kind = NodeKind::InstanceOutput {
                    instance: InstanceId(index as u32),
                    port,
                };
                self.push_value(kind, ports.outputs[port].1, span).node
            })
            .collect();

        self.instances.push(Instance {
            module: id,
            inputs,
            outputs,
            name: name.map(|name| name.value.clone()),
            span,
        });
        Ok(index)
    }

    /// Drives an instance's inputs from call arguments: positional ones in
    /// port order, named ones by name, every input exactly once.
    pub(super) fn connect_instance(
        &mut self,
        index: usize,
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<()> {
        let module = self.instances[index].module;
        let ports = self.elaborator.signatures[module.0 as usize].inputs.clone();
        let module_name = self.elaborator.modules[module.0 as usize].name.clone();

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
                    .position(|(port, _)| *port == name.value)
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
                let signal = self.input_name(index, &ports[port].0);
                return Err(error(ElabErrorKind::MultipleDrivers(signal), argument.span)
                    .with_label(first, "first connected here"));
            }

            let ty = ports[port].1;
            let value = self.lower_expr(&argument.value, Some(ty))?;
            self.expect_type(value, ty, argument.value.span)?;

            let wire = self.instances[index].inputs[port];
            self.nodes[wire.0 as usize].span = argument.span;
            self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver: value.node };
        }

        match driven.iter().position(Option::is_none) {
            Some(port) => Err(error(
                ElabErrorKind::UndrivenSignal(self.input_name(index, &ports[port].0)),
                span,
            )),
            None => Ok(()),
        }
    }

    /// `ctr.en` for a named instance, `Counter.en` for an unnamed one.
    fn input_name(&self, index: usize, port: &Symbol) -> Symbol {
        let instance = &self.instances[index];
        let owner = match &instance.name {
            Some(name) => name.clone(),
            None => self.elaborator.modules[instance.module.0 as usize]
                .name
                .clone(),
        };
        Symbol::from(format!("{owner}.{port}").as_str())
    }

    /// Creates and connects an unnamed instance for `Module(...)`.
    pub(super) fn instantiate_call(
        &mut self,
        callee: Callee<'_>,
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<usize> {
        let index = self.create_instance(callee, None, span)?;
        self.connect_instance(index, arguments, span)?;
        Ok(index)
    }

    /// `Module(...)` used as a value.
    pub(super) fn lower_inline_instance(
        &mut self,
        callee: Callee<'_>,
        arguments: &[ast::Argument],
        span: Span,
    ) -> ElabResult<Value> {
        let index = self.instantiate_call(callee, arguments, span)?;
        self.instance_value(index, callee.name)
    }

    /// The value of output `port` of an instance.
    fn instance_output(&self, index: usize, port: usize) -> Value {
        let instance = &self.instances[index];
        Value {
            node: instance.outputs[port],
            ty: self.elaborator.signatures[instance.module.0 as usize].outputs[port].1,
        }
    }

    /// An instance read as a value: its output, if it has exactly one.
    pub(super) fn instance_value(&self, index: usize, name: &ast::Ident) -> ElabResult<Value> {
        match self.instances[index].outputs.as_slice() {
            [_] => Ok(self.instance_output(index, 0)),
            outputs => Err(error(
                ElabErrorKind::NotAValue {
                    name: name.value.clone(),
                    outputs: outputs.len(),
                },
                name.span,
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
            ExprKind::Path(path) => match self.scope.get(&single_name(path)?.value) {
                Some(&Binding::Instance(index)) => index,
                _ => return Err(unsupported("fields of this value", span)),
            },
            ExprKind::Call { arguments, .. } => match self.module_callee(base) {
                Some(callee) => self.instantiate_call(callee, arguments, base.span)?,
                None => return Err(unsupported("fields of this value", span)),
            },
            _ => return Err(unsupported("fields of this value", span)),
        };

        let ast::FieldName::Named(port) = &field.value else {
            return Err(unsupported("tuple fields", field.span));
        };
        let module = self.instances[index].module;
        let outputs = &self.elaborator.signatures[module.0 as usize].outputs;
        match outputs.iter().position(|(name, _)| name == port) {
            Some(position) => Ok(self.instance_output(index, position)),
            None => Err(error(
                ElabErrorKind::UnknownOutput {
                    module: self.elaborator.modules[module.0 as usize].name.clone(),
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
            && let Some(Binding::Instance(_)) = self.scope.get(&name.value)
            && let ast::FieldName::Named(port) = &field.value
        {
            let signal = Symbol::from(format!("{}.{port}", name.value).as_str());
            return error(ElabErrorKind::NotAssignable(signal), target.span);
        }
        unsupported("assigning to fields", target.span)
    }
}
