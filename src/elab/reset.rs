//! Resets that the design makes: registers' own resets, `reset` outputs,
//! and the rule that keeps an async reset free of glitches.

use std::collections::{HashMap, HashSet};

use num_bigint::BigInt;

use crate::ast;
use crate::ir::{
    Clocking, Domain, DomainId, Instance, InstanceId, Module, ModuleId, Node, NodeId, NodeKind,
    Output, ResetKind, Signal,
};
use crate::schedule;
use crate::source::Span;

use super::domain::Domains;
use super::error::{ElabError, ElabErrorKind, ElabResult, error, unsupported};
use super::extern_module::{self, find};
use super::naming::clocking_name;
use super::types::Ty;
use super::{Binding, Elaborator, Lowerer, attribute_argument};

/// The modules and domains a loop's labels are read from.
pub(super) struct Wired<'a> {
    pub(super) nodes: &'a [Node],
    pub(super) instances: &'a [Instance],
    /// The resets the instances drive, each with the node that holds it.
    pub(super) driven: &'a [(DomainId, NodeId)],
    pub(super) modules: &'a [Module],
    pub(super) domains: &'a [Domain],
}

/// Labels for the loop `cycle`, in data-flow order, where it closes
/// through a reset that an instance drives: the `reset` output that
/// drives it, and the first register it resets asynchronously inside an
/// instance that reads it.
pub(super) fn loop_labels(cycle: &[NodeId], wired: &Wired) -> Vec<(Span, String)> {
    let module = |instance: crate::ir::InstanceId| {
        &wired.modules[wired.instances[instance.0 as usize].module.0 as usize]
    };
    let mut labels = Vec::new();
    for (index, &read) in cycle.iter().enumerate() {
        let reader = cycle[(index + 1) % cycle.len()];
        let Some(&(domain, _)) = wired.driven.iter().find(|(_, node)| *node == read) else {
            continue;
        };
        let Some(reset) = &wired.domains[domain.0 as usize].reset else {
            continue;
        };
        let name = &reset.name;

        let registers = match wired.nodes.get(reader.0 as usize).map(|node| node.kind) {
            Some(NodeKind::InstanceOutput { instance, port }) => {
                let submodule = module(instance);
                if !submodule.reset_summary[port].contains(&domain) {
                    continue;
                }
                reset_registers(submodule, port, domain, wired.modules)
            }
            Some(NodeKind::Reg { reset: None, .. } | NodeKind::Reset(_)) => Vec::new(),
            _ => continue,
        };
        if let Some(&first) = registers.first() {
            let text = match registers.len() - 1 {
                0 => format!("`{name}` resets this register asynchronously"),
                more => format!("`{name}` resets this register and {more} more asynchronously"),
            };
            labels.push((first, text));
        }

        if let NodeKind::InstanceOutput { instance, port } = wired.nodes[read.0 as usize].kind
            && let submodule = module(instance)
            && let Some(driver) = submodule.outputs[port].driver
        {
            let declared = submodule.nodes[driver.0 as usize].span;
            labels.push((declared, format!("this output drives `{name}`")));
        }
    }
    labels
}

/// The registers of `module` that `domain`'s reset resets asynchronously
/// and that output `port` reads combinationally, in node order. Those
/// inside its instances are not among them.
fn reset_registers(
    module: &Module,
    port: usize,
    domain: DomainId,
    modules: &[Module],
) -> Vec<Span> {
    let mut seen = vec![false; module.nodes.len()];
    let mut stack = vec![module.outputs[port].node()];
    let mut found = Vec::new();
    while let Some(id) = stack.pop() {
        let index = id.0 as usize;
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        let node = &module.nodes[index];
        match node.kind {
            NodeKind::Reg {
                domain: own,
                init: Some(_),
                reset: None,
                ..
            } if own == domain => found.push((index, node.span)),
            NodeKind::InstanceOutput { instance, port } => {
                let instance = &module.instances[instance.0 as usize];
                let summary = &modules[instance.module.0 as usize].summary[port];
                stack.extend(summary.iter().map(|&input| instance.inputs[input]));
            }
            kind => stack.extend(kind.operands()),
        }
    }
    found.sort_unstable_by_key(|&(index, _)| index);
    found.into_iter().map(|(_, span)| span).collect()
}

/// What `#[reset]` takes.
const RESET_ARGUMENTS: &str = "one `bool`, the register's own reset";

/// What a bit that asserts an async reset must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Need {
    /// An `||` or `|` of terms, or a term.
    Or,
    /// A bit of a register, a top-level input, an extern module output or
    /// a constant, a domain's async reset, or `!` of a term.
    Term,
}

/// An input bit of a module that asserts an async reset inside it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Obligation {
    input: usize,
    bit: u32,
    need: Need,
    /// The register or output whose reset it asserts.
    user: User,
}

/// The register or output whose async reset a value asserts.
#[derive(Debug, Clone, Copy)]
struct User {
    span: Span,
    output: bool,
}

/// The input bits a module's output bit reaches, each with what it must
/// be, or the value that breaks the rule.
type Traced = Result<Vec<(usize, u32, Need)>, Span>;

/// The input bits of each module that assert async resets inside it, and
/// the output bits already traced.
#[derive(Default)]
pub(super) struct Glitches {
    obligations: Vec<Vec<Obligation>>,
    traced: HashMap<(ModuleId, usize, u32, Need), Traced>,
}

/// `InvalidDomainSetting` for a `reset @D` port at `span` where `D` has no reset.
pub(super) fn missing_reset(domains: &Domains, domain: DomainId, span: Span) -> ElabError {
    let kind = ElabErrorKind::InvalidDomainSetting {
        setting: crate::lexer::Symbol::from("reset"),
        expected: "set for a `reset` port",
    };
    let name = &domains.get(domain).name;
    error(kind, span).with_label(
        domains.span(domain),
        format!("domain `{name}` has no reset"),
    )
}

impl<'a> Lowerer<'a, '_> {
    /// Takes each reset in `inherited` that a `reset` output drives inside
    /// its instance out of the instance through an output that passes it
    /// up, which then drives it here. Returns the clocks and resets left,
    /// which extern modules source, ascending.
    pub(super) fn pass_resets(
        &mut self,
        instances: &mut [Instance],
        inherited: Vec<(Clocking, InstanceId)>,
    ) -> ElabResult<Vec<Clocking>> {
        let mut left = Vec::new();
        for (clocking, id) in inherited {
            let instance = &mut instances[id.0 as usize];
            let (module, span) = (instance.module, instance.span);
            self.elaborator.check_carried(module, clocking, span)?;
            if clocking.signal == Signal::Reset {
                let passed = self.elaborator.pass_reset(module, clocking.domain, span)?;
                if let Some(port) = passed {
                    let kind = NodeKind::InstanceOutput { instance: id, port };
                    let node = self.push(kind, 1, span);
                    let pushed = &mut self.nodes[node.0 as usize];
                    pushed.domain = Some(clocking.domain);
                    pushed.iteration = instance.iteration.clone();
                    instance.outputs.push(node);
                    continue;
                }
            }
            left.push(clocking);
        }
        left.sort_unstable();
        Ok(left)
    }

    /// The resets the `reset` outputs of `instances` drive, each with its
    /// `InstanceOutput` node.
    pub(super) fn reset_drivers(&self, instances: &[Instance]) -> Vec<(DomainId, NodeId)> {
        let modules = &self.elaborator.modules;
        instances
            .iter()
            .flat_map(|instance| {
                let module = &modules[instance.module.0 as usize];
                let ports = module.outputs.iter().zip(&instance.outputs);
                ports
                    .filter(|(output, _)| output.reset)
                    .map(|(output, &node)| (output.domain, node))
            })
            .collect()
    }

    /// Gives the register `name` declares its own reset, if `#[reset(x)]`
    /// on its statement gives one: `x` lowered as a `bool`.
    pub(super) fn connect_reset(
        &mut self,
        attributes: &[ast::Attribute],
        name: &ast::Ident,
    ) -> ElabResult<()> {
        let Some(attribute) = find(attributes, "reset") else {
            return Ok(());
        };
        let expr = attribute_argument(attribute, RESET_ARGUMENTS)?;
        let Some(Binding::Value(register)) = self.binding(&name.value) else {
            unreachable!("a register is bound to its node");
        };
        let value = self.lower_expr(expr, Some(Ty::Bool))?;
        self.expect_type(value, Ty::Bool, expr.span)?;
        let NodeKind::Reg { reset, .. } = &mut self.nodes[register.node.0 as usize].kind else {
            unreachable!("a register's node");
        };
        *reset = Some(value.node);
        self.reset_arguments.insert(register.node, expr.span);
        Ok(())
    }
}

impl Elaborator<'_> {
    /// Checks that each async reset `module` asserts is an `||` of terms
    /// (`Need`), where it can tell, and records what its inputs must be
    /// where it can't. `outputs` are the values that assert the async
    /// resets its `reset` outputs drive, each with the output. `module` is
    /// the next module to be added.
    pub(super) fn check_reset_values(
        &mut self,
        module: &Module,
        outputs: &[(NodeId, Span)],
    ) -> ElabResult<()> {
        let mut roots: Vec<(NodeId, u32, Need, User)> = Vec::new();
        for node in &module.nodes {
            if let NodeKind::Reg {
                reset: Some(reset), ..
            } = node.kind
            {
                let user = User {
                    span: node.span,
                    output: false,
                };
                roots.push((reset, 0, Need::Or, user));
            }
        }
        for &(node, span) in outputs {
            let user = User { span, output: true };
            roots.push((node, 0, Need::Or, user));
        }
        for instance in &module.instances {
            let obligations = self
                .glitches
                .obligations
                .get(instance.module.0 as usize)
                .map_or(&[][..], Vec::as_slice);
            for obligation in obligations {
                let node = instance.inputs[obligation.input];
                roots.push((node, obligation.bit, obligation.need, obligation.user));
            }
        }

        let mut obligations = Vec::new();
        for (node, bit, need, user) in roots {
            let reached = trace(
                &self.domains,
                &self.modules,
                &mut self.glitches.traced,
                module,
                node,
                bit,
                need,
            );
            match reached {
                Ok(inputs) => {
                    obligations.extend(inputs.into_iter().map(|(input, bit, need)| Obligation {
                        input,
                        bit,
                        need,
                        user,
                    }))
                }
                Err(span) => {
                    let label = match user.output {
                        true => "the async reset this output drives",
                        false => "the own reset of this register",
                    };
                    return Err(
                        error(ElabErrorKind::ResetGlitch, span).with_label(user.span, label)
                    );
                }
            }
        }

        let id = self.modules.len();
        if self.glitches.obligations.len() <= id {
            self.glitches.obligations.resize(id + 1, Vec::new());
        }
        self.glitches.obligations[id] = obligations;
        Ok(())
    }
}

/// The input bits of `module` that bit `bit` of `node` reaches through
/// values that pass bits on unchanged, each with what it must be, if the
/// bit is what `need` says, else the value that breaks the rule. A bit of
/// an instance output is traced into the instance's module.
fn trace(
    domains: &Domains,
    modules: &[Module],
    traced: &mut HashMap<(ModuleId, usize, u32, Need), Traced>,
    module: &Module,
    node: NodeId,
    bit: u32,
    need: Need,
) -> Traced {
    let is_async = |domain: DomainId| {
        let reset = domains.get(domain).reset.as_ref();
        reset.is_some_and(|reset| reset.kind == ResetKind::Async)
    };
    let mut reached = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![(node, bit, need)];
    while let Some((id, bit, need)) = stack.pop() {
        if !seen.insert((id, bit, need)) {
            continue;
        }
        let node = module.node(id);
        let width = |id: NodeId| module.node(id).width;
        match node.kind {
            NodeKind::Reg { .. } | NodeKind::Const(_) => {}
            // Any logic may drive a sync reset.
            NodeKind::Reset(domain) if is_async(domain) => {}
            NodeKind::Input(port) => reached.push((port, bit, need)),
            NodeKind::Wire { driver } => stack.push((driver, bit, need)),
            NodeKind::Slice { value, lo } => stack.push((value, lo + bit, need)),
            NodeKind::Repeat(value) => stack.push((value, bit % width(value), need)),
            NodeKind::Reverse(value) => stack.push((value, node.width - 1 - bit, need)),
            NodeKind::Concat { high, low } => match bit < width(low) {
                true => stack.push((low, bit, need)),
                false => stack.push((high, bit - width(low), need)),
            },
            NodeKind::Extend { value, signed } => match (bit < width(value), signed) {
                (true, _) => stack.push((value, bit, need)),
                (false, true) => stack.push((value, width(value) - 1, need)),
                (false, false) => {}
            },
            NodeKind::Not(value) => stack.push((value, bit, Need::Term)),
            NodeKind::Binary(crate::ir::BinaryOp::Or, left, right) if need == Need::Or => {
                stack.push((left, bit, Need::Or));
                stack.push((right, bit, Need::Or));
            }
            NodeKind::InstanceOutput { instance, port } => {
                let instance = &module.instances[instance.0 as usize];
                let submodule = &modules[instance.module.0 as usize];
                if submodule.as_extern().is_some() {
                    continue;
                }
                let key = (instance.module, port, bit, need);
                let inner = match traced.get(&key) {
                    Some(inner) => inner.clone(),
                    None => {
                        let driver = submodule.outputs[port].node();
                        let inner = trace(domains, modules, traced, submodule, driver, bit, need);
                        traced.insert(key, inner.clone());
                        inner
                    }
                };
                for (input, bit, need) in inner? {
                    stack.push((instance.inputs[input], bit, need));
                }
            }
            _ => return Err(node.span),
        }
    }
    reached.sort_unstable_by_key(|&(input, bit, need)| (input, bit, need == Need::Term));
    reached.dedup();
    Ok(reached)
}

impl Elaborator<'_> {
    /// Gives module `id` an output that passes `domain`'s reset, which an
    /// instance inside it drives, up to the test whose instance at `at`
    /// reads it, and gives the modules on the way to that instance one
    /// too. Returns the output, or `None` if an extern module sources the
    /// reset, which simulation then drives as a top-level one.
    pub(super) fn pass_reset(
        &mut self,
        id: ModuleId,
        domain: DomainId,
        at: Span,
    ) -> ElabResult<Option<usize>> {
        let reset = Clocking::new(domain, Signal::Reset);
        let name = clocking_name(&self.domains, reset).clone();
        let module = &self.modules[id.0 as usize];
        debug_assert!(
            !module
                .outputs
                .iter()
                .any(|output| output.passed && output.domain == domain),
            "a module that sources a reset has one instance, which passes it once"
        );
        let driver = match module.driver(domain) {
            Some(driver) => driver,
            None => {
                if let Some(source) = module
                    .sources
                    .iter()
                    .find(|source| source.clocking == reset)
                {
                    let instance = &module.instances[source.instance.0 as usize];
                    let definition = self.modules[instance.module.0 as usize].as_extern();
                    let model = definition.and_then(|definition| definition.model.as_ref());
                    let modeled = model.is_some_and(|model| {
                        let outputs = &self.modules[model.module.0 as usize].outputs;
                        outputs
                            .iter()
                            .any(|output| output.reset && output.domain == domain)
                    });
                    return match modeled {
                        true => Err(unsupported(
                            "a reset that a simulation model drives inside an instance of a test",
                            at,
                        )),
                        false => Ok(None),
                    };
                }
                let (index, instance) = (module.instances.iter().enumerate())
                    .find(|(_, instance)| self.sourced[instance.module.0 as usize].contains(&reset))
                    .expect("an instance sources the reset");
                let (inner, span) = (instance.module, instance.span);
                let iteration = instance.iteration.clone();
                let Some(port) = self.pass_reset(inner, domain, at)? else {
                    return Ok(None);
                };
                let module = &mut self.modules[id.0 as usize];
                let node = NodeId(module.nodes.len() as u32);
                module.nodes.push(passed_node(
                    NodeKind::InstanceOutput {
                        instance: InstanceId(index as u32),
                        port,
                    },
                    domain,
                    span,
                    iteration,
                ));
                module.instances[index].outputs.push(node);
                module.order.push(node);
                module.driven.push((domain, node));
                node
            }
        };

        let module = &mut self.modules[id.0 as usize];
        let span = module.node(driver).span;
        let node = NodeId(module.nodes.len() as u32);
        module.nodes.push(passed_node(
            NodeKind::Reset(domain),
            domain,
            span,
            Vec::new(),
        ));
        module.order.push(node);
        if let Err(place) = module.needs.binary_search(&reset) {
            module.needs.insert(place, reset);
        }
        let output = Output {
            name,
            width: 1,
            signed: false,
            domain,
            driver: Some(node),
            reset: true,
            passed: true,
            layout: None,
            attributes: Vec::new(),
        };

        let module = &self.modules[id.0 as usize];
        let wiring = schedule::Wiring {
            instances: &module.instances,
            sources: &module.sources,
            driven: &module.driven,
        };
        let graph =
            schedule::dependencies(&module.nodes, &wiring, &self.modules, &self.domains.list);
        let (summary, resets) =
            schedule::summarize(&module.nodes, &graph, std::slice::from_ref(&output));

        let module = &mut self.modules[id.0 as usize];
        module.summary.extend(summary);
        module.reset_summary.extend(resets);
        module.outputs.push(output);
        Ok(Some(module.outputs.len() - 1))
    }

    /// Checks that each module from module `id` down to the source of
    /// `clocking`, which the test whose instance at `at` inherits, can carry
    /// it under its name: that no data port or pinned name of the module has
    /// that name, and no clock or reset of another domain.
    pub(super) fn check_carried(
        &self,
        id: ModuleId,
        clocking: Clocking,
        at: Span,
    ) -> ElabResult<()> {
        let name = clocking_name(&self.domains, clocking);
        let what = extern_module::clocking_name(&self.domains, clocking);
        let mut id = id;
        loop {
            let module = &self.modules[id.0 as usize];
            let carried = || {
                format!(
                    "the test uses {what} from inside this instance, which reaches it through `{}` as `{name}`",
                    module.written
                )
            };
            let ports = self.port_names[id.0 as usize].iter();
            let nodes = (module.nodes.iter())
                .filter(|node| node.pinned)
                .filter_map(|node| Some((node.name.as_ref()?, node.span)));
            let memories = (module.memories.iter())
                .filter(|memory| memory.pinned)
                .map(|memory| (&memory.name, memory.span));
            let instances = (module.instances.iter())
                .filter(|instance| instance.pinned)
                .filter_map(|instance| Some((instance.name.as_ref()?, instance.span)));
            let mut declared = ports
                .map(|(port, span)| (port, *span))
                .chain(nodes)
                .chain(memories)
                .chain(instances);
            if let Some((_, span)) = declared.find(|(declared, _)| *declared == name) {
                return Err(error(ElabErrorKind::DuplicateName(name.clone()), span)
                    .with_label(at, carried()));
            }

            let sourced = module.sources.iter().map(|source| source.clocking);
            let driven =
                (module.driven.iter()).map(|&(domain, _)| Clocking::new(domain, Signal::Reset));
            let mut others = module.needs.iter().copied().chain(sourced).chain(driven);
            if let Some(other) = others.find(|&other| {
                other.domain != clocking.domain && clocking_name(&self.domains, other) == name
            }) {
                let other = extern_module::clocking_name(&self.domains, other);
                return Err(error(ElabErrorKind::DuplicateName(name.clone()), at).with_label(
                    self.spans[id.0 as usize],
                    format!(
                        "`{}` also uses {other}, which is named `{name}`, and carries {what} to the test",
                        module.written
                    ),
                ));
            }

            // The module that has the source ends the way down.
            let here = module
                .sources
                .iter()
                .any(|source| source.clocking == clocking)
                || (clocking.signal == Signal::Reset && module.driver(clocking.domain).is_some());
            if here {
                return Ok(());
            }
            let inner = module
                .instances
                .iter()
                .find(|instance| self.sourced[instance.module.0 as usize].contains(&clocking))
                .expect("an instance sources it");
            id = inner.module;
        }
    }
}

/// A node that passes a reset up to a test: one bit in `domain`.
fn passed_node(kind: NodeKind, domain: DomainId, span: Span, iteration: Vec<BigInt>) -> Node {
    Node {
        kind,
        width: 1,
        span,
        name: None,
        generated: true,
        pinned: false,
        domain: Some(domain),
        iteration,
        label: None,
        attributes: Vec::new(),
    }
}
