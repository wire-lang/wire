mod engine;
mod limbs;
pub(crate) mod vcd;

use std::io;
use std::path::Path;

use crate::bits::Bits;
use crate::ir::{
    Assertion, AssertionKind, Design, Domain, DomainId, Module, NodeId, Placement, ResetKind,
    ResetPolarity,
};
use crate::lexer::Symbol;
use crate::source::Span;
use engine::Engine;
use vcd::{Probe, Tracer};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SimError {
    #[error("the top module has no input or reset port `{0}`")]
    UnknownInput(String),
    #[error("the top module has no output `{0}`")]
    UnknownOutput(String),
    #[error("`{0}` is a clock; it is driven by `step` and `run_for`")]
    Clock(String),
    #[error("`{port}` is {width} bits wide, not {actual}")]
    WidthMismatch {
        port: String,
        width: u32,
        actual: u32,
    },
    #[error("{value} is not a value of the type of `{port}`")]
    OutOfRange { port: String, value: String },
    #[error("{what} is poison at {time} ps, in cycle {cycle} of `{domain}`")]
    PoisonObserved {
        what: Observation,
        span: Span,
        time: u64,
        domain: String,
        cycle: u64,
    },
    #[error("{}", failed(*.kind, message.as_deref(), instances, &format!("at {time} ps, in cycle {cycle} of `{domain}`")))]
    AssertionFailed {
        /// `Assert` or `Assume`.
        kind: AssertionKind,
        message: Option<Box<str>>,
        /// The condition.
        span: Span,
        /// The instances from the top module down to the assertion's module, with their sites.
        instances: Vec<(Option<Symbol>, Span)>,
        time: u64,
        domain: String,
        cycle: u64,
    },
    /// Poison that decides whether an `assert` or `assume` fails.
    #[error("{}", poisoned(*.kind, *.poison, message.as_deref(), instances, &format!("at {time} ps, in cycle {cycle} of `{domain}`")))]
    PoisonedAssertion {
        /// `Assert` or `Assume`.
        kind: AssertionKind,
        poison: AssertionPoison,
        message: Option<Box<str>>,
        /// The condition.
        span: Span,
        /// The instances from the top module down to the assertion's module, with their sites.
        instances: Vec<(Option<Symbol>, Span)>,
        time: u64,
        domain: String,
        cycle: u64,
    },
}

/// Where the poison that decides whether an assertion fails is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssertionPoison {
    /// In its condition, where it runs.
    Condition,
    /// In a condition, test or guard that encloses it, where its condition
    /// is not a defined true.
    Enclosing,
}

/// What an assertion that poison decides says: `` the condition of this
/// `assert` is poison at 20 ps, in cycle 2 of `Sys`, in `dut`: message ``.
pub fn poisoned(
    kind: AssertionKind,
    poison: AssertionPoison,
    message: Option<&str>,
    instances: &[(Option<Symbol>, Span)],
    when: &str,
) -> String {
    let keyword = kind.keyword();
    let text = match poison {
        AssertionPoison::Condition => format!("the condition of this `{keyword}` is poison"),
        AssertionPoison::Enclosing => format!("whether this `{keyword}` runs is poison"),
    };
    placed(text, message, instances, when)
}

/// What a failed assertion says: `` `assert` failed at 20 ps, in cycle 2 of `Sys`, in `dut`: message ``.
/// `when` says when it failed, and may be empty.
pub fn failed(
    kind: AssertionKind,
    message: Option<&str>,
    instances: &[(Option<Symbol>, Span)],
    when: &str,
) -> String {
    let verb = match kind {
        AssertionKind::Cover => "was never hit",
        AssertionKind::Assert | AssertionKind::Assume => "failed",
    };
    reported(kind, verb, message, instances, when)
}

/// What an assertion did, in the words of `failed`: `` `cover` hit at 20 ps,
/// in cycle 2 of `Sys`, in `dut`: message `` for the verb `hit`.
pub fn reported(
    kind: AssertionKind,
    verb: &str,
    message: Option<&str>,
    instances: &[(Option<Symbol>, Span)],
    when: &str,
) -> String {
    let text = format!("`{}` {verb}", kind.keyword());
    placed(text, message, instances, when)
}

/// `text`, then when it happened, the instances it happened in and the
/// assertion's message, each if there is one.
fn placed(
    mut text: String,
    message: Option<&str>,
    instances: &[(Option<Symbol>, Span)],
    when: &str,
) -> String {
    if !when.is_empty() {
        text = format!("{text} {when}");
    }
    if !instances.is_empty() {
        let names: Vec<&str> = instances
            .iter()
            .map(|(name, _)| name.as_ref().map_or("_", Symbol::as_str))
            .collect();
        text = format!("{text}, in `{}`", names.join("."));
    }
    match message {
        Some(message) => format!("{text}: {message}"),
        None => text,
    }
}

/// What held poison where the simulator observes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    WriteEnable,
    WriteAddress,
}

impl std::fmt::Display for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::WriteEnable => "the write enable",
            Self::WriteAddress => "the write address",
        })
    }
}

/// A simulated value and its poison mask. Poisoned bits are 0 in `bits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub bits: Bits,
    pub poison: Bits,
}

impl Value {
    pub fn defined(bits: Bits) -> Self {
        let poison = Bits::zero(bits.width());
        Self { bits, poison }
    }

    pub fn poison(width: u32) -> Self {
        Self {
            bits: Bits::zero(width),
            poison: Bits::zero(width).not(),
        }
    }

    pub fn width(&self) -> u32 {
        self.bits.width()
    }

    /// Whether no bit is poison.
    pub fn is_defined(&self) -> bool {
        self.poison.is_zero()
    }

    /// Whether every bit is poison.
    pub fn is_poison(&self) -> bool {
        self.poison.not().is_zero()
    }
}

/// `value` in decimal if it is defined, else `x` if it is all poison, else binary with an `x` per poisoned bit.
pub fn shown(value: &Value, signed: bool) -> String {
    if value.is_defined() {
        return value.bits.to_bigint(signed).to_string();
    }
    if value.is_poison() {
        return "x".to_string();
    }
    let digits: String = (0..value.width())
        .rev()
        .map(
            |index| match (value.poison.bit(index), value.bits.bit(index)) {
                (true, _) => 'x',
                (false, true) => '1',
                (false, false) => '0',
            },
        )
        .collect();
    format!("0b{digits}")
}

pub struct Simulator {
    module: Module,
    domains: Vec<Domain>,
    engine: Engine,
    /// Whether each of the design's resets is asserted, by domain id.
    resets: Vec<bool>,
    /// Whether the engine holds the combinational values of the current
    /// inputs and state.
    settled: bool,
    /// Picoseconds.
    time: u64,
    /// The time of the next active edge of each domain in use.
    next_edges: Vec<(DomainId, u64)>,
    /// The edges committed in each domain, by id.
    cycles: Vec<u64>,
    /// The edges at which each domain was checked, by id.
    checked: Vec<u64>,
    /// The edges at which each cover held and each `assert` and `assume`
    /// was checked, by index.
    hits: Vec<u64>,
    /// Whether each assertion held at an edge where poison decided if it
    /// runs, by index.
    skipped: Vec<bool>,
    /// Where each module instance's nodes are in `module`.
    placements: Vec<Placement>,
    trace: Option<Tracer>,
    /// Whether an input or reset changed since the trace's last sample.
    retrace: bool,
}

impl Drop for Simulator {
    /// Ends the trace, if one is written. Errors writing it are lost: use
    /// `close_vcd` to see them.
    fn drop(&mut self) {
        let _ = self.close_vcd();
    }
}

impl Simulator {
    /// A simulator at time 0 in the power-on state, with every input 0.
    /// `design` has no extern instances: see `Design::simulation`.
    pub fn new(design: &Design) -> Self {
        let (module, placements) = design.flatten();
        let engine = Engine::new(&module, &design.domains);

        let next_edges = module
            .clocked_domains()
            .into_iter()
            .map(|id| (id, 0))
            .collect();

        Self {
            hits: vec![0; module.assertions.len()],
            skipped: vec![false; module.assertions.len()],
            module,
            domains: design.domains.clone(),
            engine,
            resets: vec![false; design.domains.len()],
            settled: false,
            time: 0,
            next_edges,
            cycles: vec![0; design.domains.len()],
            checked: vec![0; design.domains.len()],
            placements,
            trace: None,
            retrace: false,
        }
    }

    /// Writes a VCD trace to `path` from now on, until the simulator is
    /// dropped or `close_vcd` ends it. Ends any trace already written.
    /// `design` is the design the simulator was created from, which names
    /// the trace's scopes and signals.
    pub fn vcd(&mut self, design: &Design, path: &Path) -> io::Result<()> {
        assert!(
            self.placements[0].module == design.top && design.top().name == self.module.name,
            "the design the simulator was created from"
        );
        self.close_vcd()?;
        self.trace = Some(Tracer::create(path, design, &self.placements)?);
        self.sample();
        Ok(())
    }

    /// Ends the trace at the current time, if one is written, and returns
    /// the first error writing it.
    pub fn close_vcd(&mut self) -> io::Result<()> {
        if self.retrace {
            self.sample();
        }
        match self.trace.take() {
            Some(trace) => trace.finish(self.time),
            None => Ok(()),
        }
    }

    /// Writes the values that changed to the trace, if one is written.
    fn sample(&mut self) {
        self.retrace = false;
        if self.trace.is_none() {
            return;
        }
        self.settle();
        let levels: Vec<Option<bool>> = (0..self.domains.len())
            .map(|domain| self.reset_level(DomainId(domain as u32)))
            .collect();
        let engine = &self.engine;
        if let Some(trace) = &mut self.trace {
            trace.sample(
                self.time,
                |probe| match probe {
                    Probe::Node(node) => engine.value(node),
                    Probe::Word(memory, index) => engine.word(memory, index),
                },
                |domain| levels[domain.0 as usize],
            );
        }
    }

    /// Drives a top-level input or reset port until it is set again.
    pub fn set(&mut self, port: &str, value: Bits) -> Result<(), SimError> {
        if let Some(index) = self
            .module
            .inputs
            .iter()
            .position(|input| input.name.as_str() == port)
        {
            let input = &self.module.inputs[index];
            expect_width(port, input.width, &value)?;
            if !input.limits.iter().all(|limit| limit.holds(&value)) {
                return Err(SimError::OutOfRange {
                    port: port.to_string(),
                    value: value.to_biguint().to_string(),
                });
            }
            self.engine.set_input(index, &value);
        } else if let Some((domain, polarity)) = self.reset_port(port) {
            expect_width(port, 1, &value)?;
            let asserted = value.bit(0) == (polarity == ResetPolarity::High);
            self.drive_reset(domain, asserted);
            // An async reset acts at once, so a pulse between edges is not lost.
            let reset = self.domains[domain.0 as usize].reset.as_ref();
            if asserted && reset.is_some_and(|reset| reset.kind == ResetKind::Async) {
                self.settled = false;
                self.settle();
            }
        } else if self.is_clock(port) {
            return Err(SimError::Clock(port.to_string()));
        } else {
            return Err(SimError::UnknownInput(port.to_string()));
        }
        self.settled = false;
        self.retrace = true;
        Ok(())
    }

    /// An output's value and poison, computed from the current inputs and state.
    pub fn peek(&mut self, port: &str) -> Result<Value, SimError> {
        let output = self
            .module
            .outputs
            .iter()
            .position(|output| output.name.as_str() == port)
            .ok_or_else(|| SimError::UnknownOutput(port.to_string()))?;

        self.settle();

        Ok(self.engine.value(self.module.outputs[output].node()))
    }

    /// The value of `node`, a node of the flattened design, computed from
    /// the current inputs and state.
    #[cfg(test)]
    pub fn node(&mut self, node: NodeId) -> Value {
        self.settle();
        self.engine.value(node)
    }

    /// The time of the next active edge and the domains with an edge then,
    /// ascending, or `None` if the top uses no domain.
    pub fn next_edge(&self) -> Option<(u64, Vec<DomainId>)> {
        let time = self.next_edges.iter().map(|&(_, time)| time).min()?;

        let domains = self
            .next_edges
            .iter()
            .filter(|&&(_, at)| at == time)
            .map(|&(domain, _)| domain)
            .collect();

        Some((time, domains))
    }

    /// Advances to `domain`'s next active edge, committing every domain's
    /// edges up to and including that time. Stops at the first poison observed.
    /// Panics if `domain` is not in use.
    pub fn step(&mut self, domain: DomainId) -> Result<(), SimError> {
        assert!(
            self.next_edges
                .iter()
                .any(|&(clocked, _)| clocked == domain),
            "domain `{}` is not in use",
            self.domains[domain.0 as usize].name
        );

        while !self.advance()?.contains(&domain) {}
        Ok(())
    }

    /// The current time in picoseconds.
    pub fn time(&self) -> u64 {
        self.time
    }

    /// Advances time by `ps`, committing every edge before the new time.
    /// Stops at the first poison observed.
    pub fn run_for(&mut self, ps: u64) -> Result<(), SimError> {
        let end = self.time + ps;
        if self.retrace {
            self.sample();
        }

        while self.next_edge().is_some_and(|(time, _)| time < end) {
            self.advance()?;
        }

        self.time = end;
        Ok(())
    }

    /// Each `assert` and `assume` of the flattened design that poison kept
    /// from being checked at an edge, and that no edge checked so far.
    pub fn unchecked(&self) -> Vec<&Assertion> {
        let assertions = self.module.assertions.iter().enumerate();
        assertions
            .filter(|(_, assertion)| assertion.kind != AssertionKind::Cover)
            .filter(|&(index, _)| self.skipped[index] && self.hits[index] == 0)
            .map(|(_, assertion)| assertion)
            .collect()
    }

    /// Each cover of the flattened design, with the edges at which it held so far.
    pub fn covers(&self) -> Vec<(&Assertion, u64)> {
        self.module
            .assertions
            .iter()
            .zip(&self.hits)
            .filter(|(assertion, _)| assertion.kind == AssertionKind::Cover)
            .map(|(assertion, &hits)| (assertion, hits))
            .collect()
    }

    /// Each reset the design drives whose domain had edges so far but was
    /// checked at none of them, with the span of the node that drives it.
    pub fn unreleased(&self) -> Vec<(DomainId, Span)> {
        self.module
            .driven
            .iter()
            .filter(|&&(domain, _)| {
                self.cycles[domain.0 as usize] > 0 && self.checked[domain.0 as usize] == 0
            })
            .map(|&(domain, node)| (domain, self.module.node(node).span))
            .collect()
    }

    /// Asserts `domain`'s reset, steps `domain` `cycles` times, then
    /// releases it. Stops at the first poison observed.
    /// Panics if `domain`'s reset is not one of the design's resets.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset(&mut self, domain: DomainId, cycles: u64) -> Result<(), SimError> {
        assert!(
            self.domains[domain.0 as usize].reset.is_some() && self.module.driver(domain).is_none(),
            "domain `{}` has no reset the simulator drives",
            self.domains[domain.0 as usize].name
        );

        self.drive_reset(domain, true);
        self.retrace = true;

        for _ in 0..cycles {
            self.step(domain)?;
        }

        self.drive_reset(domain, false);
        self.retrace = true;
        Ok(())
    }

    /// Moves to the next active edge, checks its write ports and assertions and commits
    /// every domain with an edge then. Returns those domains.
    fn advance(&mut self) -> Result<Vec<DomainId>, SimError> {
        let (time, edges) = self.next_edge().expect("the top uses a domain");

        // Inputs set since the last edge changed values before this one.
        if self.retrace {
            self.sample();
        }

        self.time = time;
        self.settle();
        // An async read in another domain reads the bits written now as poison.
        if self.engine.race(&edges) {
            self.engine.run();
        }
        self.observe(&edges)?;
        self.commit(&edges);

        for (domain, next) in &mut self.next_edges {
            if *next == time {
                *next += self.domains[domain.0 as usize].period_ps;
                self.cycles[domain.0 as usize] += 1;
            }
        }

        if let Some(trace) = &mut self.trace {
            trace.edges(time, &edges);
            self.sample();
        }
        Ok(edges)
    }

    /// Checks the write ports and assertions of the domains in `edges`
    /// whose reset is deasserted, and counts their covers' hits.
    fn observe(&mut self, edges: &[DomainId]) -> Result<(), SimError> {
        let checked: Vec<DomainId> = edges
            .iter()
            .copied()
            .filter(|&domain| self.in_reset(domain) == Some(false))
            .collect();
        for domain in &checked {
            self.checked[domain.0 as usize] += 1;
        }
        if checked.is_empty() {
            return Ok(());
        }

        for memory in &self.module.memories {
            if !checked.contains(&memory.domain) {
                continue;
            }
            for port in &memory.writes {
                let what = match self.engine.flag(port.enable) {
                    None => Observation::WriteEnable,
                    Some(true) if !self.engine.is_defined(port.address) => {
                        Observation::WriteAddress
                    }
                    Some(_) => continue,
                };
                return Err(self.observed(what, port.span, memory.domain));
            }
        }

        for (index, assertion) in self.module.assertions.iter().enumerate() {
            if !checked.contains(&assertion.domain) {
                continue;
            }
            let Some(runs) = self.runs(&assertion.path) else {
                continue;
            };
            let holds = self.engine.flag(assertion.condition);
            let kind = assertion.kind;
            if kind == AssertionKind::Cover {
                self.hits[index] += u64::from(runs && holds == Some(true));
                continue;
            }
            let poison = match (runs, holds) {
                (true, Some(true)) => {
                    self.hits[index] += 1;
                    continue;
                }
                // It holds whether it runs or not, which is no check of it.
                (false, Some(true)) => {
                    self.skipped[index] = true;
                    continue;
                }
                (true, Some(false)) => None,
                (true, None) => Some(AssertionPoison::Condition),
                (false, _) => Some(AssertionPoison::Enclosing),
            };

            let domain = assertion.domain.0 as usize;
            let (time, cycle) = (self.time, self.cycles[domain]);
            let domain = self.domains[domain].name.to_string();
            let (message, span) = (assertion.message.clone(), assertion.span);
            let instances = assertion.instances.clone();
            return Err(match poison {
                Some(poison) => SimError::PoisonedAssertion {
                    kind,
                    poison,
                    message,
                    span,
                    instances,
                    time,
                    domain,
                    cycle,
                },
                None => SimError::AssertionFailed {
                    kind,
                    message,
                    span,
                    instances,
                    time,
                    domain,
                    cycle,
                },
            });
        }
        Ok(())
    }

    /// Whether every node of `path` holds its value, or `false` if poison
    /// in one of them decides that. `None` if a defined one doesn't.
    fn runs(&self, path: &[(NodeId, bool)]) -> Option<bool> {
        let mut defined = true;
        for &(node, value) in path {
            match self.engine.flag(node) {
                Some(flag) if flag != value => return None,
                Some(_) => {}
                None => defined = false,
            }
        }
        Some(defined)
    }

    fn observed(&self, what: Observation, span: Span, domain: DomainId) -> SimError {
        SimError::PoisonObserved {
            what,
            span,
            time: self.time,
            domain: self.domains[domain.0 as usize].name.to_string(),
            cycle: self.cycles[domain.0 as usize],
        }
    }

    /// Loads every register of `edges` with its next value, or with its reset
    /// value, if it has one, while its domain's reset is asserted, and with
    /// poison while that reset is poison. Samples the sync reads and
    /// performs the writes of the memories of `edges`. All new values are
    /// computed before any register or memory changes.
    fn commit(&mut self, edges: &[DomainId]) {
        self.settle();
        let states: Vec<Option<bool>> = (0..self.domains.len())
            .map(|domain| self.in_reset(DomainId(domain as u32)))
            .collect();
        self.engine
            .commit(edges, |domain| states[domain.0 as usize]);
        self.settled = false;
    }

    /// Computes every combinational node. Registers that an asserted async
    /// reset of the design loads are held at their reset value first. Those
    /// whose async reset a node drives are loaded after that node.
    fn settle(&mut self) {
        if self.settled {
            return;
        }
        for index in 0..self.domains.len() {
            let domain = DomainId(index as u32);
            let reset = self.domains[index].reset.as_ref();
            if reset.is_some_and(|reset| reset.kind == ResetKind::Async)
                && self.module.driver(domain).is_none()
                && self.resets[index]
            {
                self.engine.hold(domain);
            }
        }
        self.engine.run();
        self.settled = true;
    }

    /// Asserts or releases `domain`'s reset, one of the design's resets.
    /// The values that read its level follow at once.
    fn drive_reset(&mut self, domain: DomainId, asserted: bool) {
        self.resets[domain.0 as usize] = asserted;
        let reset = self.domains[domain.0 as usize].reset.as_ref();
        let high = reset.is_some_and(|reset| reset.polarity == ResetPolarity::High);
        self.engine.set_reset(domain, asserted == high);
        self.settled = false;
    }

    /// Whether `domain`'s reset is asserted, or `None` where it is poison.
    /// A domain without a reset is never in reset. Reads the engine as it
    /// was last settled.
    fn in_reset(&self, domain: DomainId) -> Option<bool> {
        let Some(reset) = &self.domains[domain.0 as usize].reset else {
            return Some(false);
        };
        let level = self.reset_level(domain)?;
        Some(level == (reset.polarity == ResetPolarity::High))
    }

    /// The level of `domain`'s reset signal, or `None` where it is poison or
    /// the domain has no reset. Reads the engine as it was last settled.
    fn reset_level(&self, domain: DomainId) -> Option<bool> {
        let reset = self.domains[domain.0 as usize].reset.as_ref()?;
        match self.module.driver(domain) {
            Some(node) => self.engine.flag(node),
            None => Some(self.resets[domain.0 as usize] == (reset.polarity == ResetPolarity::High)),
        }
    }

    /// Whether `port` is the reset port of a domain in use.
    pub fn is_reset_port(&self, port: &str) -> bool {
        self.reset_port(port).is_some()
    }

    /// The domain whose reset the design has and names `port`, and its polarity.
    fn reset_port(&self, port: &str) -> Option<(DomainId, ResetPolarity)> {
        self.module.reset_domains().into_iter().find_map(|id| {
            let reset = self.domains[id.0 as usize].reset.as_ref()?;
            (reset.name.as_str() == port).then_some((id, reset.polarity))
        })
    }

    fn is_clock(&self, port: &str) -> bool {
        self.next_edges
            .iter()
            .any(|&(id, _)| self.domains[id.0 as usize].clock.as_str() == port)
    }
}

fn expect_width(port: &str, width: u32, value: &Bits) -> Result<(), SimError> {
    if value.width() == width {
        Ok(())
    } else {
        Err(SimError::WidthMismatch {
            port: port.to_string(),
            width,
            actual: value.width(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use num_bigint::BigInt;

    use super::*;
    use crate::compile::compile;
    use crate::source::SourceId;

    /// Sets every input, reads every output, then steps the top's first
    /// domain, if it uses one. Values are bits in a `u64`.
    pub(crate) fn step_u64(simulator: &mut Simulator, inputs: &[u64]) -> Vec<u64> {
        let ports: Vec<(String, u32)> = simulator
            .module
            .inputs
            .iter()
            .map(|port| (port.name.to_string(), port.width))
            .collect();
        for ((name, width), &value) in ports.iter().zip(inputs) {
            simulator.set(name, Bits::from_u64(value, *width)).unwrap();
        }

        let names: Vec<String> = simulator
            .module
            .outputs
            .iter()
            .map(|output| output.name.to_string())
            .collect();
        let outputs = names.iter().map(|name| peek_u64(simulator, name)).collect();

        if let Some(&domain) = simulator.module.clocked_domains().first() {
            simulator.step(domain).unwrap();
        }
        outputs
    }

    pub(crate) fn peek_u64(simulator: &mut Simulator, port: &str) -> u64 {
        let value = simulator.peek(port).unwrap();
        assert!(value.is_defined(), "`{port}` holds poison");
        u64::try_from(value.bits.to_biguint()).expect("output fits in a u64")
    }

    pub(crate) fn mask(width: u32) -> u64 {
        u64::MAX >> (64 - width)
    }

    /// The low `width` bits of `value` as two's complement.
    pub(crate) fn to_signed(value: u64, width: u32) -> i64 {
        let shift = 64 - width;
        ((value << shift) as i64) >> shift
    }

    #[test]
    fn free_running_counter_wraps() {
        let module = compile(
            SourceId::new(0),
            "module Free() -> (count: u<8>) { reg c: u<8> = 0; c.next = c +% 1; count = c; }",
        )
        .unwrap();
        let mut simulator = Simulator::new(&module);

        let counts: Vec<u64> = (0..257).map(|_| step_u64(&mut simulator, &[])[0]).collect();
        assert_eq!(&counts[..3], &[0, 1, 2]);
        assert_eq!(counts[255], 255);
        assert_eq!(counts[256], 0);
    }

    #[test]
    fn signed_operations_match_integer_arithmetic() {
        let module = compile(
            SourceId::new(0),
            "module M(a: s<4>, b: s<4>) -> (
                sum: s<5>,
                difference: s<5>,
                product: s<8>,
                negated: s<5>,
                less: bool,
                less_equal: bool,
                greater: bool,
                greater_equal: bool,
            ) {
                sum = a + b;
                difference = a - b;
                product = a * b;
                negated = -a;
                less = a < b;
                less_equal = a <= b;
                greater = a > b;
                greater_equal = a >= b;
            }",
        )
        .unwrap();
        let mut simulator = Simulator::new(&module);

        for a in -8_i64..8 {
            for b in -8_i64..8 {
                let outputs = step_u64(&mut simulator, &[a as u64 & mask(4), b as u64 & mask(4)]);
                let signed: Vec<i64> = outputs
                    .iter()
                    .zip(&module.top().outputs)
                    .map(|(&value, output)| {
                        if output.signed {
                            to_signed(value, output.width)
                        } else {
                            value as i64
                        }
                    })
                    .collect();
                let expected = [
                    a + b,
                    a - b,
                    a * b,
                    -a,
                    i64::from(a < b),
                    i64::from(a <= b),
                    i64::from(a > b),
                    i64::from(a >= b),
                ];
                assert_eq!(signed, expected, "a = {a}, b = {b}");
            }
        }
    }

    /// A counter from 5 in a domain `D` with `reset`.
    fn counter(reset: &str) -> Design {
        compile(
            SourceId::new(0),
            &format!(
                "domain D {{ clock: clk, reset: {reset} }}
                module C() -> (count: u<4>) @D {{ reg c: u<4> = 5; c.next = c +% 1; count = c; }}"
            ),
        )
        .unwrap()
    }

    #[test]
    fn sync_reset_loads_at_the_edge() {
        let design = counter("rst sync high");
        let domain = design.top().clocked_domains()[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain).unwrap();
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 7);

        simulator.set("rst", Bits::from_bool(true)).unwrap();
        assert_eq!(
            peek_u64(&mut simulator, "count"),
            7,
            "a sync reset waits for the edge"
        );
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);

        simulator.set("rst", Bits::from_bool(false)).unwrap();
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 6);
    }

    #[test]
    fn async_reset_acts_when_asserted() {
        let design = counter("rst_n async low");
        let domain = design.top().clocked_domains()[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 6);

        simulator.set("rst_n", Bits::from_bool(false)).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);

        simulator.set("rst_n", Bits::from_bool(true)).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 6);
    }

    #[test]
    fn an_async_reset_pulse_between_edges_resets() {
        let design = counter("rst_n async low");
        let domain = design.top().clocked_domains()[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain).unwrap();
        simulator.step(domain).unwrap();

        // Nothing reads an output while the reset is asserted.
        simulator.run_for(2_000).unwrap();
        simulator.set("rst_n", Bits::from_bool(false)).unwrap();
        simulator.run_for(2_000).unwrap();
        simulator.set("rst_n", Bits::from_bool(true)).unwrap();
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 6);
    }

    #[test]
    fn reset_holds_for_whole_cycles() {
        let design = counter("rst sync high");
        let domain = design.top().clocked_domains()[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain).unwrap();
        simulator.step(domain).unwrap();
        simulator.reset(domain, 2).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);
        simulator.step(domain).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 6);
    }

    #[test]
    fn domains_tick_at_their_own_periods() {
        let design = compile(
            SourceId::new(0),
            "domain Fast { clock: fclk, reset: none, period_ps: 4_000 }
            module M() -> (slow: u<8>, fast: u<8> @Fast) {
                reg s: u<8> = 0;
                reg f: u<8> @Fast = 0;
                s.next = s +% 1;
                f.next = f +% 1;
                slow = s;
                fast = f;
            }",
        )
        .unwrap();
        let [sys, fast] = design.top().clocked_domains()[..] else {
            panic!("two domains in use");
        };
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.next_edge(), Some((0, vec![sys, fast])));

        // Sys edges at 0 and 10 000. Fast at 0, 4 000, ..., 16 000.
        simulator.run_for(20_000).unwrap();
        assert_eq!(peek_u64(&mut simulator, "slow"), 2);
        assert_eq!(peek_u64(&mut simulator, "fast"), 5);
        assert_eq!(simulator.next_edge(), Some((20_000, vec![sys, fast])));

        simulator.step(sys).unwrap();
        assert_eq!(peek_u64(&mut simulator, "slow"), 3);
        assert_eq!(peek_u64(&mut simulator, "fast"), 6);

        simulator.step(fast).unwrap();
        assert_eq!(peek_u64(&mut simulator, "slow"), 3);
        assert_eq!(peek_u64(&mut simulator, "fast"), 7);
        assert_eq!(simulator.next_edge(), Some((28_000, vec![fast])));
    }

    #[test]
    fn set_checks_ports() {
        let design = counter("rst sync high");
        let mut simulator = Simulator::new(&design);
        assert_eq!(
            simulator.set("nope", Bits::from_bool(true)),
            Err(SimError::UnknownInput("nope".to_string()))
        );
        assert_eq!(
            simulator.set("clk", Bits::from_bool(true)),
            Err(SimError::Clock("clk".to_string()))
        );
        assert_eq!(
            simulator.set("rst", Bits::from_u64(1, 2)),
            Err(SimError::WidthMismatch {
                port: "rst".to_string(),
                width: 1,
                actual: 2
            })
        );
    }

    /// A `width`-bit value with the given bits and poison mask.
    pub(crate) fn value(bits: u64, poison: u64, width: u32) -> Value {
        Value {
            bits: Bits::from_u64(bits, width),
            poison: Bits::from_u64(poison, width),
        }
    }

    #[test]
    fn a_register_without_a_reset_value_is_poison_until_written() {
        let design = compile(
            SourceId::new(0),
            "module M(d: u<8>) -> (q: u<8>, k: bool) {
                reg r: u<8>;
                r.next = d;
                q = r;
                reg kept: bool = false;
                kept.next = !kept;
                k = kept;
            }",
        )
        .unwrap();
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.peek("q").unwrap(), Value::poison(8));

        simulator.set("rst", Bits::from_bool(true)).unwrap();
        simulator.set("d", Bits::from_u64(7, 8)).unwrap();
        simulator.step(DomainId(0)).unwrap();
        assert_eq!(peek_u64(&mut simulator, "q"), 7, "it ignores reset");
    }

    #[test]
    fn init_unknown_starts_every_register_as_poison() {
        let design = compile(
            SourceId::new(0),
            "domain Cold { clock: clk, reset: rst sync high, init: unknown }
            module M() -> (q: u<4>) @Cold { reg c: u<4> = 5; c.next = c +% 1; q = c; }",
        )
        .unwrap();
        let cold = DomainId(1);
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.peek("q").unwrap(), Value::poison(4));

        simulator.step(cold).unwrap();
        assert_eq!(simulator.peek("q").unwrap(), Value::poison(4));

        simulator.reset(cold, 1).unwrap();
        assert_eq!(peek_u64(&mut simulator, "q"), 5);
    }

    #[test]
    fn an_async_reset_defines_registers_at_once() {
        let design = compile(
            SourceId::new(0),
            "domain Hot { clock: clk, reset: rst async high, init: unknown }
            module M(d: u<4>) -> (kept: u<4>, loose: u<4>) @Hot {
                reg k: u<4> = 5;
                k.next = d;
                reg l: u<4>;
                l.next = d;
                kept = k;
                loose = l;
            }",
        )
        .unwrap();
        let hot = DomainId(1);
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.peek("kept").unwrap(), Value::poison(4));
        assert_eq!(simulator.peek("loose").unwrap(), Value::poison(4));

        simulator.set("rst", Bits::from_bool(true)).unwrap();
        assert_eq!(peek_u64(&mut simulator, "kept"), 5);
        assert_eq!(simulator.peek("loose").unwrap(), Value::poison(4));

        simulator.set("d", Bits::from_u64(3, 4)).unwrap();
        simulator.step(hot).unwrap();
        assert_eq!(peek_u64(&mut simulator, "kept"), 5);
        assert_eq!(peek_u64(&mut simulator, "loose"), 3);
    }

    #[test]
    fn poison_propagates_by_node_kind() {
        let design = compile(
            SourceId::new(0),
            "module M(d: u<4>, s: bool) -> (
                joined: u<8>,
                low: u<4>,
                inverted: u<4>,
                sum: u<5>,
                chosen: u<4>,
                blind: u<4>,
                agreed: u<4>,
                masked: u<4>,
                filled: u<4>,
                flipped: u<4>,
                moved: u<4>,
                spread: s<4>,
                lost: u<4>,
            ) {
                reg r: u<4>;
                r.next = d;
                let partial = d & 0b1100 | r & 0b0011;
                masked = partial & 0b1100;
                filled = partial | 0b0011;
                flipped = partial ^ d;
                moved = partial >> 2;
                spread = (partial as s<5>).trunc::<4>() >> 1;
                lost = d >> r[1:0];
                joined = r ++ d;
                low = joined[3:0];
                inverted = !r;
                sum = r + d;
                chosen = if s { d } else { r };
                blind = if r[0] { d } else { !d };
                agreed = if r[0] { partial } else { 0b1100 };
            }",
        )
        .unwrap();
        let mut simulator = Simulator::new(&design);
        simulator.set("d", Bits::from_u64(0b1010, 4)).unwrap();
        simulator.set("s", Bits::from_bool(true)).unwrap();

        let mut peek = |port: &str| simulator.peek(port).unwrap();
        assert_eq!(peek("joined"), value(0b0000_1010, 0b1111_0000, 8));
        assert_eq!(peek("low"), value(0b1010, 0, 4));
        assert_eq!(peek("inverted"), Value::poison(4));
        // `partial` is poison in its low two bits, and 0b10 in its high two.
        assert_eq!(
            peek("masked"),
            value(0b1000, 0, 4),
            "a defined 0 decides an `&`"
        );
        assert_eq!(
            peek("filled"),
            value(0b1011, 0, 4),
            "a defined 1 decides an `|`"
        );
        assert_eq!(peek("flipped"), value(0b0000, 0b0011, 4));
        assert_eq!(
            peek("moved"),
            value(0b0010, 0, 4),
            "poison moves with its bits"
        );
        assert_eq!(peek("spread"), value(0b1100, 0b0001, 4));
        assert_eq!(
            peek("lost"),
            Value::poison(4),
            "a poisoned amount poisons everything"
        );
        assert_eq!(peek("sum"), Value::poison(5));
        assert_eq!(peek("chosen"), value(0b1010, 0, 4));
        assert_eq!(
            peek("blind"),
            Value::poison(4),
            "a poisoned select poisons every bit in which the arms differ"
        );
        assert_eq!(
            peek("agreed"),
            value(0b1000, 0b0111, 4),
            "a poisoned select keeps the defined bits on which both arms agree"
        );

        simulator.set("s", Bits::from_bool(false)).unwrap();
        assert_eq!(simulator.peek("chosen").unwrap(), Value::poison(4));
    }

    #[test]
    fn wide_registers_and_memory_words_commit_whole() {
        let design = compile(
            SourceId::new(0),
            "module W(a: u<130>, b: u<130>, wa: u<2>, wb: u<2>, ra: u<2>) -> (
                first: u<100>, second: u<100>, older: u<130>, newer: u<130>
            ) {
                reg p: u<100> = 1 << 70;
                reg q: u<100> = 3;
                p.next = q;
                q.next = p;
                first = p;
                second = q;

                #[read(sync), read_during_write(old)]
                mem m: [u<130>; 4] = [1, 1 << 129, 3, 4];
                m.write(wa, a);
                m.write(wb, b);
                older = m.read(ra);

                #[read(sync), read_during_write(new)]
                mem n: [u<130>; 4] = [1, 1 << 129, 3, 4];
                n.write(wa, a);
                newer = n.read(ra);
            }",
        )
        .unwrap();
        let domain = design.top().clocked_domains()[0];
        let mut simulator = Simulator::new(&design);

        let power = |exponent: u32| BigInt::from(1) << exponent;
        let (a, b) = (power(128) + 5, power(100) + 7);
        let wide = |value: &BigInt, width| Value::defined(Bits::from_bigint(value, width));
        let outputs = |simulator: &mut Simulator| -> Vec<Value> {
            ["first", "second", "older", "newer"]
                .iter()
                .map(|port| simulator.peek(port).unwrap())
                .collect()
        };
        let step = |simulator: &mut Simulator, wa, wb, ra| {
            for (port, value) in [("wa", wa), ("wb", wb), ("ra", ra)] {
                simulator.set(port, Bits::from_u64(value, 2)).unwrap();
            }
            simulator.step(domain).unwrap();
            outputs(simulator)
        };

        simulator.set("a", Bits::from_bigint(&a, 130)).unwrap();
        simulator.set("b", Bits::from_bigint(&b, 130)).unwrap();
        let (high, three) = (power(70), BigInt::from(3));
        assert_eq!(
            outputs(&mut simulator),
            [
                wide(&high, 100),
                wide(&three, 100),
                Value::poison(130),
                Value::poison(130)
            ]
        );

        assert_eq!(
            step(&mut simulator, 1, 2, 1),
            [
                wide(&three, 100),
                wide(&high, 100),
                wide(&power(129), 130),
                wide(&a, 130)
            ],
            "the registers swap, `old` reads the word before the write and `new` the word written"
        );

        assert_eq!(
            step(&mut simulator, 3, 3, 2),
            [
                wide(&high, 100),
                wide(&three, 100),
                wide(&b, 130),
                wide(&three, 130)
            ]
        );

        assert_eq!(
            step(&mut simulator, 0, 1, 3),
            [
                wide(&three, 100),
                wide(&high, 100),
                Value::poison(130),
                wide(&a, 130)
            ],
            "two ports writing one word poison it"
        );
    }
}
