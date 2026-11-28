use std::collections::HashMap;

use crate::ast::{self, DomainFieldKind, ExprKind};
use crate::elab::generics::Params;
use crate::ir::{
    Domain, DomainId, Edge, NodeId, NodeKind, Output, Port, Reset, ResetKind, ResetPolarity,
};
use crate::lexer::{IntLiteral, Symbol};
use crate::source::{Span, Spanned};

use super::Lowerer;
use super::error::{DomainClash, ElabError, ElabErrorKind, ElabResult, error, unsupported};
use super::types::{Ty, lower_type};

/// The default domain `Sys`, built in until `std::Sys` exists. It is always
/// the first domain.
pub(super) const SYS: DomainId = DomainId(0);

/// The clock period of a domain that doesn't set `period_ps`.
const DEFAULT_PERIOD_PS: u64 = 10_000;

fn literal_u64(literal: &IntLiteral) -> Option<u64> {
    match literal.value.to_u64_digits().as_slice() {
        [] => Some(0),
        [value] => Some(*value),
        _ => None,
    }
}

/// The file's domains, `Sys` first.
pub(super) struct Domains {
    pub(super) list: Vec<Domain>,
    ids: HashMap<Symbol, DomainId>,
    /// Where each domain is defined, or `None` for the built-in `Sys`.
    spans: Vec<Option<Span>>,
}

impl Domains {
    /// Only `Sys`: clock `clk`, reset `rst sync high`, rising edge, a period
    /// of 10 ns.
    pub(super) fn new() -> Self {
        let sys = Domain {
            name: Symbol::from("Sys"),
            clock: Symbol::from("clk"),
            reset: Some(Reset {
                name: Symbol::from("rst"),
                kind: ResetKind::Sync,
                polarity: ResetPolarity::High,
            }),
            edge: Edge::Rising,
            period_ps: DEFAULT_PERIOD_PS,
        };

        Self {
            ids: HashMap::from([(sys.name.clone(), SYS)]),
            list: vec![sys],
            spans: vec![None],
        }
    }

    pub(super) fn get(&self, id: DomainId) -> &Domain {
        &self.list[id.0 as usize]
    }

    pub(super) fn find(&self, name: &Symbol) -> Option<DomainId> {
        self.ids.get(name).copied()
    }

    /// Where domain `id` is defined, or `None` for `Sys`.
    pub(super) fn span(&self, id: DomainId) -> Option<Span> {
        self.spans[id.0 as usize]
    }

    /// The domain `name` refers to.
    pub(super) fn lookup(&self, name: &ast::Ident) -> ElabResult<DomainId> {
        self.ids
            .get(&name.value)
            .copied()
            .ok_or_else(|| error(ElabErrorKind::UnknownName(name.value.clone()), name.span))
    }

    /// The domain `name` refers to: a domain parameter, else a domain item.
    pub(super) fn resolve(&self, name: &ast::Ident, params: &Params) -> ElabResult<DomainId> {
        match params.domain(&name.value) {
            Some(id) => Ok(id),
            None => self.lookup(name),
        }
    }

    pub(super) fn declare(&mut self, item: &ast::DomainItem) -> ElabResult<()> {
        let name = &item.name;

        if let Some(&id) = self.ids.get(&name.value) {
            let duplicate = error(ElabErrorKind::DuplicateName(name.value.clone()), name.span);
            return Err(match self.spans[id.0 as usize] {
                Some(first) => duplicate.with_label(first, "first defined here"),
                None => duplicate,
            });
        }

        let id = DomainId(self.list.len() as u32);

        self.list.push(lower_domain(item)?);
        self.ids.insert(name.value.clone(), id);
        self.spans.push(Some(name.span));
        Ok(())
    }
}

/// A `domain` item, with every setting checked.
fn lower_domain(item: &ast::DomainItem) -> ElabResult<Domain> {
    let mut seen: HashMap<&str, Span> = HashMap::new();
    let mut clock: Option<&ast::Ident> = None;
    let mut reset: Option<(Reset, Span)> = None;
    let mut edge = Edge::Rising;
    let mut period_ps = DEFAULT_PERIOD_PS;

    for field in &item.fields {
        let setting = match &field.kind {
            DomainFieldKind::Clock { .. } => "clock",
            DomainFieldKind::Reset { .. } => "reset",
            DomainFieldKind::Property { name, .. } => match name.value.as_str() {
                setting @ ("edge" | "init" | "period_ps") => setting,
                _ => {
                    return Err(error(
                        ElabErrorKind::UnknownName(name.value.clone()),
                        name.span,
                    ));
                }
            },
        };

        if let Some(first) = seen.insert(setting, field.span) {
            return Err(error(
                ElabErrorKind::DuplicateName(Symbol::from(setting)),
                field.span,
            )
            .with_label(first, "first set here"));
        }

        match &field.kind {
            DomainFieldKind::Clock { signal } => clock = Some(signal),
            DomainFieldKind::Reset {
                signal,
                kind,
                polarity,
            } => {
                reset =
                    lower_reset(field, signal, kind, polarity)?.map(|reset| (reset, signal.span));
            }
            DomainFieldKind::Property { name, value } => match name.value.as_str() {
                "edge" => {
                    edge = match setting_value(value) {
                        Some("rising") => Edge::Rising,
                        Some("falling") => Edge::Falling,
                        _ => return Err(invalid(name, "`rising` or `falling`", value.span)),
                    };
                }
                "init" => match setting_value(value) {
                    Some("defined") => {}
                    Some("unknown") => return Err(unsupported("`init: unknown`", value.span)),
                    _ => return Err(invalid(name, "`defined` or `unknown`", value.span)),
                },
                "period_ps" => {
                    let ExprKind::Int(literal) = &value.kind else {
                        return Err(unsupported(
                            "periods other than integer literals",
                            value.span,
                        ));
                    };
                    period_ps = match literal_u64(literal) {
                        Some(0) => return Err(invalid(name, "greater than 0", value.span)),
                        Some(period) => period,
                        None => return Err(unsupported("periods of 2^64 ps or more", value.span)),
                    };
                }
                _ => unreachable!("unknown settings are rejected above"),
            },
        }
    }

    let Some(clock) = clock else {
        return Err(error(
            ElabErrorKind::InvalidDomainSetting {
                setting: Symbol::from("clock"),
                expected: "set",
            },
            item.name.span,
        ));
    };
    if let Some((reset, span)) = &reset
        && reset.name == clock.value
    {
        return Err(
            error(ElabErrorKind::DuplicateName(reset.name.clone()), *span)
                .with_label(clock.span, "the clock port"),
        );
    }

    Ok(Domain {
        name: item.name.value.clone(),
        clock: clock.value.clone(),
        reset: reset.map(|(reset, _)| reset),
        edge,
        period_ps,
    })
}

/// `reset: none`, or `reset: port` with both a kind and a polarity.
fn lower_reset(
    field: &ast::DomainField,
    signal: &ast::Ident,
    kind: &Option<Spanned<ast::ResetKind>>,
    polarity: &Option<Spanned<ast::ResetPolarity>>,
) -> ElabResult<Option<Reset>> {
    let kind = kind.as_ref().map(|kind| kind.value);
    let polarity = polarity.as_ref().map(|polarity| polarity.value);

    match (signal.value.as_str(), kind, polarity) {
        ("none", None, None) => Ok(None),
        (name, Some(kind), Some(polarity)) if name != "none" => Ok(Some(Reset {
            name: signal.value.clone(),
            kind: match kind {
                ast::ResetKind::Sync => ResetKind::Sync,
                ast::ResetKind::Async => ResetKind::Async,
            },
            polarity: match polarity {
                ast::ResetPolarity::High => ResetPolarity::High,
                ast::ResetPolarity::Low => ResetPolarity::Low,
            },
        })),
        _ => Err(error(
            ElabErrorKind::InvalidDomainSetting {
                setting: Symbol::from("reset"),
                expected: "`none`, or a port name with `sync` or `async` and `high` or `low`",
            },
            field.span,
        )),
    }
}

/// The name a setting is set to, such as `rising` in `edge: rising`.
fn setting_value(value: &ast::Expr) -> Option<&str> {
    match &value.kind {
        ExprKind::Path(path) => path.as_single().map(|name| name.value.as_str()),
        _ => None,
    }
}

fn invalid(setting: &ast::Ident, expected: &'static str, span: Span) -> ElabError {
    error(
        ElabErrorKind::InvalidDomainSetting {
            setting: setting.value.clone(),
            expected,
        },
        span,
    )
}

impl Lowerer<'_, '_> {
    /// `T @ D` as `T` and `D`, with the module's default domain if there is no `@`.
    pub(super) fn domain_type(&self, ty: &ast::Type) -> ElabResult<(Ty, DomainId)> {
        match &ty.kind {
            ast::TypeKind::Domain { ty, domain } => Ok((
                lower_type(ty, self.names())?,
                self.elaborator.domains.resolve(domain, &self.params)?,
            )),
            _ => Ok((lower_type(ty, self.names())?, self.domain)),
        }
    }

    /// The domains of this module's registers and of its instances'
    /// modules, ascending.
    pub(super) fn domains_in_use(&self) -> Vec<DomainId> {
        let registers = self.nodes.iter().filter_map(|node| match node.kind {
            NodeKind::Reg { domain, .. } => Some(domain),
            _ => None,
        });

        let instances = self.instances.iter().flat_map(|instance| {
            self.elaborator.modules[instance.module.0 as usize]
                .domains
                .iter()
                .copied()
        });

        let mut domains: Vec<DomainId> = registers.chain(instances).collect();

        domains.sort_unstable();
        domains.dedup();
        domains
    }

    /// What puts `domain` in use: its first register, else the first
    /// instance that uses it.
    fn domain_use(&self, domain: DomainId) -> Span {
        let register = self.nodes.iter().find(
            |node| matches!(node.kind, NodeKind::Reg { domain: other, .. } if other == domain),
        );

        match register {
            Some(register) => register.span,
            None => {
                self.instances
                    .iter()
                    .find(|instance| {
                        self.elaborator.modules[instance.module.0 as usize]
                            .domains
                            .contains(&domain)
                    })
                    .expect("a domain in use has a register or an instance")
                    .span
            }
        }
    }

    /// Each domain in use adds a clock port, and a reset port if it has a
    /// reset, named by the domain. Those names must not clash with a
    /// data port or with another domain's ports.
    pub(super) fn check_clock_ports(
        &self,
        domains: &[DomainId],
        signature: &ast::ModuleSignature,
    ) -> ElabResult<()> {
        let mut claimed: HashMap<&Symbol, DomainId> = HashMap::new();
        for &id in domains {
            let domain = self.elaborator.domains.get(id);
            let reset = domain.reset.iter().map(|reset| (&reset.name, "reset"));

            for (name, role) in std::iter::once((&domain.clock, "clock")).chain(reset) {
                let mut ports = signature.inputs.iter().chain(&signature.outputs);

                if let Some(port) = ports.find(|port| port.name.value == *name) {
                    return Err(
                        error(ElabErrorKind::DuplicateName(name.clone()), port.name.span)
                            .with_label(
                                self.domain_use(id),
                                format!(
                                    "this uses domain `{}`, whose {role} port is `{name}`",
                                    domain.name
                                ),
                            ),
                    );
                }

                if let Some(other) = claimed.insert(name, id) {
                    return Err(error(
                        ElabErrorKind::DuplicateName(name.clone()),
                        self.domain_use(id),
                    )
                    .with_label(
                        self.domain_use(other),
                        format!(
                            "domain `{}` also has a port `{name}`",
                            self.elaborator.domains.get(other).name
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Checks that values of different domains never meet. Ports, registers
    /// and instance outputs are in their declared domain, constants in none,
    /// and every other node in the domain its operands share. A register's
    /// `.next`, an output and an instance input must be in the domain they
    /// are declared in, except that in a `#[crossing]` module a register's
    /// `.next` may come from any domain. `assignments[i]` is where output
    /// `i` is assigned.
    pub(super) fn check_domains(
        &self,
        order: &[NodeId],
        inputs: &[Port],
        outputs: &[Output],
        assignments: &[Span],
    ) -> ElabResult<()> {
        let mut domains: Vec<Option<DomainId>> = vec![None; self.nodes.len()];
        for &id in order {
            let node = &self.nodes[id.0 as usize];

            domains[id.0 as usize] = match node.kind {
                NodeKind::Input(port) => Some(inputs[port].domain),
                NodeKind::Reg { domain, .. } => Some(domain),
                NodeKind::InstanceOutput { instance, port } => {
                    let module = self.instances[instance.0 as usize].module;
                    Some(self.elaborator.modules[module.0 as usize].outputs[port].domain)
                }
                kind => {
                    let mut first: Option<(NodeId, DomainId)> = None;

                    for operand in kind.operands() {
                        let Some(domain) = domains[operand.0 as usize] else {
                            continue;
                        };

                        match first {
                            None => first = Some((operand, domain)),
                            Some((_, shared)) if shared == domain => {}
                            Some((other, shared)) => {
                                let clash = DomainClash::Operands(
                                    self.domain_name(shared),
                                    self.domain_name(domain),
                                );

                                return Err(error(ElabErrorKind::DomainMismatch(clash), node.span)
                                    .with_label(
                                        self.nodes[other.0 as usize].span,
                                        format!("in domain `{}`", self.domain_name(shared)),
                                    )
                                    .with_label(
                                        self.nodes[operand.0 as usize].span,
                                        format!("in domain `{}`", self.domain_name(domain)),
                                    ));
                            }
                        }
                    }
                    first.map(|(_, domain)| domain)
                }
            };
        }

        let check =
            |value: NodeId, expected: DomainId, at: Span, label: (Span, String)| match domains
                [value.0 as usize]
            {
                Some(actual) if actual != expected => Err(self
                    .domain_mismatch(expected, actual, at)
                    .with_label(label.0, label.1)),
                _ => Ok(()),
            };

        for (index, node) in self.nodes.iter().enumerate() {
            if let NodeKind::Reg { domain, next, .. } = node.kind
                && !self.crossing
                && let Some(&at) = self.assigned_next.get(&NodeId(index as u32))
            {
                let name = node.name.as_ref().expect("registers are named");
                let label = format!("`{name}` is in domain `{}`", self.domain_name(domain));
                check(next, domain, at, (node.span, label))?;
            }
        }

        for (output, &at) in outputs.iter().zip(assignments) {
            let label = format!(
                "`{}` is in domain `{}`",
                output.name,
                self.domain_name(output.domain)
            );

            let port = self.nodes[output.driver.0 as usize].span;
            check(output.driver, output.domain, at, (port, label))?;
        }

        for instance in &self.instances {
            let module = &self.elaborator.modules[instance.module.0 as usize];
            for (port, &wire) in module.inputs.iter().zip(&instance.inputs) {
                let label = format!(
                    "`{}.{}` is in domain `{}`",
                    module.name,
                    port.name,
                    self.domain_name(port.domain)
                );
                let at = self.nodes[wire.0 as usize].span;
                check(wire, port.domain, at, (instance.span, label))?;
            }
        }
        Ok(())
    }

    /// A value in `actual` drives something declared in `expected`.
    fn domain_mismatch(&self, expected: DomainId, actual: DomainId, span: Span) -> ElabError {
        let clash = DomainClash::Driver {
            expected: self.domain_name(expected),
            actual: self.domain_name(actual),
        };

        error(ElabErrorKind::DomainMismatch(clash), span)
    }

    fn domain_name(&self, id: DomainId) -> Symbol {
        self.elaborator.domains.get(id).name.clone()
    }
}
