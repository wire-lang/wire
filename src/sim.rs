use crate::bits::Bits;
use std::collections::HashMap;

use crate::ir::{
    Assertion, AssertionKind, BinaryOp, Design, Domain, DomainId, Init, Memory, Module, NodeId,
    NodeKind, ObservedKind, ReadDuringWrite, ReadKind, ReduceOp, Reset, ResetKind, ResetPolarity,
    ShiftKind,
};
use crate::lexer::Symbol;
use crate::source::Span;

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
    let mut text = format!("`{}` {verb}", kind.keyword());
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
    Condition,
    Test,
    Guard,
    ReadAddress,
    WriteEnable,
    WriteAddress,
}

impl std::fmt::Display for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Condition => "the condition",
            Self::Test => "the test of this `match` arm",
            Self::Guard => "the guard",
            Self::ReadAddress => "the read address",
            Self::WriteEnable => "the write enable",
            Self::WriteAddress => "the write address",
        })
    }
}

impl From<ObservedKind> for Observation {
    fn from(kind: ObservedKind) -> Self {
        match kind {
            ObservedKind::Condition => Self::Condition,
            ObservedKind::Test => Self::Test,
            ObservedKind::Guard => Self::Guard,
            ObservedKind::ReadAddress => Self::ReadAddress,
        }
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

    /// `bits` with the bits under `poison` poisoned, and stored as 0.
    fn masked(bits: Bits, poison: Bits) -> Self {
        Self {
            bits: bits.and(&poison.not()),
            poison,
        }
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

    fn extend(&self, width: u32, signed: bool) -> Self {
        Self {
            bits: self.bits.extend(width, signed),
            poison: self.poison.extend(width, signed),
        }
    }

    fn slice(&self, lo: u32, width: u32) -> Self {
        Self {
            bits: self.bits.slice(lo, width),
            poison: self.poison.slice(lo, width),
        }
    }

    fn concat(high: &Self, low: &Self) -> Self {
        Self {
            bits: Bits::concat(&high.bits, &low.bits),
            poison: Bits::concat(&high.poison, &low.poison),
        }
    }

    fn reverse(&self) -> Self {
        Self {
            bits: self.bits.reverse(),
            poison: self.poison.reverse(),
        }
    }
}

pub struct Simulator {
    module: Module,
    domains: Vec<Domain>,
    inputs: Vec<Bits>,
    /// Whether each domain's reset is asserted, by id.
    resets: Vec<bool>,
    values: Vec<Value>,
    /// The words of each memory, by id.
    memories: Vec<Vec<Value>>,
    /// Whether `values` hold the combinational values of the current inputs
    /// and state.
    settled: bool,
    /// Picoseconds.
    time: u64,
    /// The time of the next active edge of each domain in use.
    next_edges: Vec<(DomainId, u64)>,
    /// The edges committed in each domain, by id.
    cycles: Vec<u64>,
    /// How often each assertion was a hit, by index: only covers count.
    hits: Vec<u64>,
}

impl Simulator {
    /// A simulator at time 0 in the power-on state, with every input 0.
    /// `design` has no extern instances: see `Design::simulation`.
    pub fn new(design: &Design) -> Self {
        let module = design.flatten();

        let values = module
            .nodes
            .iter()
            .map(|node| Value::defined(Bits::zero(node.width)))
            .collect();

        let inputs = module
            .inputs
            .iter()
            .map(|port| Bits::zero(port.width))
            .collect();

        let next_edges = module
            .clocked_domains()
            .into_iter()
            .map(|id| (id, 0))
            .collect();

        // Contents apply in every domain. Words without contents start as poison.
        let memories = module
            .memories
            .iter()
            .map(|memory| {
                (0..memory.depth as usize)
                    .map(|word| match memory.init.get(word) {
                        Some(bits) => Value::defined(bits.clone()),
                        None => Value::poison(memory.width),
                    })
                    .collect()
            })
            .collect();

        let mut simulator = Self {
            module,
            domains: design.domains.clone(),
            inputs,
            resets: vec![false; design.domains.len()],
            values,
            memories,
            settled: false,
            time: 0,
            next_edges,
            cycles: vec![0; design.domains.len()],
            hits: Vec::new(),
        };
        simulator.hits = vec![0; simulator.module.assertions.len()];

        simulator.power_on();
        simulator
    }

    /// Registers with a reset value start at it in an `init: defined`
    /// domain. Every other register, and every sync read, starts as poison.
    fn power_on(&mut self) {
        for (index, node) in self.module.nodes.iter().enumerate() {
            match node.kind {
                NodeKind::Reg { domain, init, .. } => {
                    self.values[index] = match init {
                        Some(init) if self.domains[domain.0 as usize].init == Init::Defined => {
                            Value::defined(self.module.constant(init).clone())
                        }
                        _ => Value::poison(node.width),
                    };
                }
                NodeKind::MemRead {
                    kind: ReadKind::Sync(_),
                    ..
                } => self.values[index] = Value::poison(node.width),
                _ => {}
            }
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
            self.inputs[index] = value;
        } else if let Some((domain, polarity)) = self.reset_port(port) {
            expect_width(port, 1, &value)?;
            self.resets[domain.0 as usize] = value.bit(0) == (polarity == ResetPolarity::High);
        } else if self.is_clock(port) {
            return Err(SimError::Clock(port.to_string()));
        } else {
            return Err(SimError::UnknownInput(port.to_string()));
        }
        self.settled = false;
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

        Ok(self.get(self.module.outputs[output].node()).clone())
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

    /// Advances time by `ps`, committing every edge before the new time.
    /// Stops at the first poison observed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn run_for(&mut self, ps: u64) -> Result<(), SimError> {
        let end = self.time + ps;

        while self.next_edge().is_some_and(|(time, _)| time < end) {
            self.advance()?;
        }

        self.time = end;
        Ok(())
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

    /// Asserts `domain`'s reset, steps `domain` `cycles` times, then
    /// releases it. Stops at the first poison observed.
    /// Panics if `domain` has no reset.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset(&mut self, domain: DomainId, cycles: u64) -> Result<(), SimError> {
        assert!(
            self.domains[domain.0 as usize].reset.is_some(),
            "domain `{}` has no reset",
            self.domains[domain.0 as usize].name
        );

        self.resets[domain.0 as usize] = true;
        self.settled = false;

        for _ in 0..cycles {
            self.step(domain)?;
        }

        self.resets[domain.0 as usize] = false;
        self.settled = false;
        Ok(())
    }

    /// Moves to the next active edge, checks the observed values and commits
    /// every domain with an edge then. Returns those domains.
    fn advance(&mut self) -> Result<Vec<DomainId>, SimError> {
        let (time, edges) = self.next_edge().expect("the top uses a domain");

        self.time = time;
        self.settle();
        self.observe(&edges)?;
        self.commit(&edges);

        for (domain, next) in &mut self.next_edges {
            if *next == time {
                *next += self.domains[domain.0 as usize].period_ps;
                self.cycles[domain.0 as usize] += 1;
            }
        }
        Ok(edges)
    }

    /// Checks the observed values, write ports and assertions of the domains
    /// in `edges` whose reset is released, and counts their covers' hits. A
    /// value without a domain is checked if any of them is, and counts as in the first.
    fn observe(&mut self, edges: &[DomainId]) -> Result<(), SimError> {
        let checked: Vec<DomainId> = edges
            .iter()
            .copied()
            .filter(|&domain| self.asserted_reset(domain).is_none())
            .collect();
        let Some(&first) = checked.first() else {
            return Ok(());
        };

        for observed in &self.module.observed {
            let domain = self.module.node(observed.node).domain.unwrap_or(first);
            if !checked.contains(&domain) || !self.runs(&observed.path) {
                continue;
            }
            if !self.get(observed.node).is_defined() {
                return Err(self.observed(observed.kind.into(), observed.span, domain));
            }
        }

        for memory in &self.module.memories {
            if !checked.contains(&memory.domain) {
                continue;
            }
            for port in &memory.writes {
                let enable = self.get(port.enable);
                let what = if !enable.is_defined() {
                    Observation::WriteEnable
                } else if enable.bits.bit(0) && !self.get(port.address).is_defined() {
                    Observation::WriteAddress
                } else {
                    continue;
                };
                return Err(self.observed(what, port.span, memory.domain));
            }
        }

        // A poisoned condition is skipped.
        for (index, assertion) in self.module.assertions.iter().enumerate() {
            if !checked.contains(&assertion.domain) || !self.runs(&assertion.path) {
                continue;
            }
            let condition = self.get(assertion.condition);
            if !condition.is_defined() {
                continue;
            }
            let holds = condition.bits.bit(0);
            match assertion.kind {
                AssertionKind::Cover => self.hits[index] += u64::from(holds),
                kind if !holds => {
                    let domain = assertion.domain.0 as usize;
                    return Err(SimError::AssertionFailed {
                        kind,
                        message: assertion.message.clone(),
                        span: assertion.span,
                        instances: assertion.instances.clone(),
                        time: self.time,
                        domain: self.domains[domain].name.to_string(),
                        cycle: self.cycles[domain],
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether every node of `path` holds its value.
    fn runs(&self, path: &[(NodeId, bool)]) -> bool {
        path.iter().all(|&(node, value)| {
            let held = self.get(node);
            held.is_defined() && held.bits.bit(0) == value
        })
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
    /// value, if it has one, while its domain's reset is asserted. Samples the
    /// sync reads and performs the writes of the memories of `edges`. All new
    /// values are computed before any register or memory changes.
    fn commit(&mut self, edges: &[DomainId]) {
        self.settle();

        let written: Vec<Option<Written>> = self
            .module
            .memories
            .iter()
            .map(|memory| edges.contains(&memory.domain).then(|| self.written(memory)))
            .collect();

        let next: Vec<(usize, Value)> = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node.kind {
                NodeKind::Reg { domain, init, next } if edges.contains(&domain) => {
                    // A register without a reset value ignores reset.
                    let value = match (init, self.asserted_reset(domain)) {
                        (Some(init), Some(_)) => Value::defined(self.module.constant(init).clone()),
                        _ => self.get(next).clone(),
                    };
                    Some((index, value))
                }
                NodeKind::MemRead {
                    memory,
                    address,
                    kind: ReadKind::Sync(policy),
                } => {
                    let written = written[memory.0 as usize].as_ref()?;
                    let contents = &self.memories[memory.0 as usize];
                    let depth = contents.len();
                    let value = match (word(self.get(address), depth), policy) {
                        (None, _) => Value::poison(node.width),
                        (Some(word), ReadDuringWrite::New) => written.word(contents, word),
                        (Some(word), ReadDuringWrite::Old) => contents[word].clone(),
                    };
                    Some((index, value))
                }
                _ => None,
            })
            .collect();

        for (index, value) in next {
            self.values[index] = value;
        }
        for (memory, written) in written.into_iter().enumerate() {
            let Some(written) = written else {
                continue;
            };
            let contents = &mut self.memories[memory];
            if written.everything {
                contents.fill(Value::poison(self.module.memories[memory].width));
                continue;
            }
            for (word, value) in written.words {
                contents[word] = value;
            }
        }
        self.settled = false;
    }

    /// What `memory`'s write ports write at this edge. A word written by two
    /// ports, or by one whose enable is poison, becomes poison. A poisoned
    /// address with an enable that is not a defined 0 poisons every word.
    fn written(&self, memory: &Memory) -> Written {
        let mut written = Written {
            everything: false,
            words: HashMap::new(),
        };
        for port in &memory.writes {
            let enable = self.get(port.enable);
            if enable.is_defined() && !enable.bits.bit(0) {
                continue;
            }
            let Some(address) = word(self.get(port.address), memory.depth as usize) else {
                written.everything = true;
                continue;
            };
            let data = if enable.is_defined() && !written.words.contains_key(&address) {
                self.get(port.data).clone()
            } else {
                Value::poison(memory.width)
            };
            written.words.insert(address, data);
        }
        written
    }

    /// Computes every combinational node. Registers whose async reset is
    /// asserted are held at their reset value first.
    fn settle(&mut self) {
        if self.settled {
            return;
        }

        for index in 0..self.values.len() {
            if let NodeKind::Reg {
                domain,
                init: Some(init),
                ..
            } = self.module.nodes[index].kind
                && self
                    .asserted_reset(domain)
                    .is_some_and(|reset| reset.kind == ResetKind::Async)
            {
                self.values[index] = Value::defined(self.module.constant(init).clone());
            }
        }

        for &id in &self.module.order {
            let node = self.module.node(id);
            let value = match node.kind {
                NodeKind::Input(port) => Value::defined(self.inputs[port].clone()),
                NodeKind::Const(constant) => Value::defined(self.module.constant(constant).clone()),
                NodeKind::Poison => Value::poison(node.width),
                NodeKind::Not(operand) => {
                    let operand = self.get(operand);
                    Value::masked(operand.bits.not(), operand.poison.clone())
                }
                NodeKind::Reduce(op, value) => self.strict(&[value], 1, || {
                    let bits = &self.get(value).bits;
                    Bits::from_bool(match op {
                        ReduceOp::And => bits.not().is_zero(),
                        ReduceOp::Or => !bits.is_zero(),
                        ReduceOp::Xor => bits.count_ones() % 2 == 1,
                    })
                }),
                NodeKind::Extend { value, signed } => self.get(value).extend(node.width, signed),
                NodeKind::Slice { value, lo } => self.get(value).slice(lo, node.width),
                NodeKind::Shift {
                    kind,
                    value,
                    amount,
                } => {
                    let (value, amount) = (self.get(value), self.get(amount));
                    match amount.is_defined() {
                        true => Value::masked(
                            shift(kind, &value.bits, &amount.bits),
                            shift(kind, &value.poison, &amount.bits),
                        ),
                        false => Value::poison(node.width),
                    }
                }
                NodeKind::Concat { high, low } => Value::concat(self.get(high), self.get(low)),
                NodeKind::Reverse(value) => self.get(value).reverse(),
                NodeKind::Wire { driver } => self.get(driver).clone(),
                NodeKind::Binary(
                    BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS,
                    _,
                    right,
                ) if self.get(right).is_defined() && self.get(right).bits.is_zero() => {
                    Value::poison(node.width)
                }
                NodeKind::Binary(
                    op @ (BinaryOp::And | BinaryOp::Or | BinaryOp::Xor),
                    left,
                    right,
                ) => bitwise(op, self.get(left), self.get(right)),
                NodeKind::Binary(op, left, right) => {
                    self.strict(&[left, right], node.width, || {
                        eval(op, &self.get(left).bits, &self.get(right).bits)
                    })
                }
                NodeKind::Mux {
                    select,
                    then,
                    otherwise,
                } => {
                    let select = self.get(select);
                    if !select.is_defined() {
                        Value::poison(node.width)
                    } else if select.bits.bit(0) {
                        self.get(then).clone()
                    } else {
                        self.get(otherwise).clone()
                    }
                }
                NodeKind::Reg { .. }
                | NodeKind::MemRead {
                    kind: ReadKind::Sync(_),
                    ..
                } => continue,
                NodeKind::MemRead {
                    memory, address, ..
                } => match word(self.get(address), self.memories[memory.0 as usize].len()) {
                    Some(word) => self.memories[memory.0 as usize][word].clone(),
                    None => Value::poison(node.width),
                },
                NodeKind::InstanceOutput { .. } => {
                    unreachable!("a flattened design has no instances")
                }
            };
            debug_assert_eq!(value.width(), node.width, "node {id:?}");
            self.values[id.0 as usize] = value;
        }
        self.settled = true;
    }

    /// `compute()`, or all poison if any bit of `operands` is poison.
    fn strict(&self, operands: &[NodeId], width: u32, compute: impl FnOnce() -> Bits) -> Value {
        if operands
            .iter()
            .all(|&operand| self.get(operand).is_defined())
        {
            Value::defined(compute())
        } else {
            Value::poison(width)
        }
    }

    /// `domain`'s reset, if it has one and it is asserted.
    fn asserted_reset(&self, domain: DomainId) -> Option<&Reset> {
        let reset = self.domains[domain.0 as usize].reset.as_ref()?;
        self.resets[domain.0 as usize].then_some(reset)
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

    fn get(&self, id: NodeId) -> &Value {
        &self.values[id.0 as usize]
    }
}

/// The writes of one memory at one edge.
struct Written {
    /// Whether every word becomes poison.
    everything: bool,
    /// The new value of each word written.
    words: HashMap<usize, Value>,
}

impl Written {
    /// Word `word` of `contents` after these writes.
    fn word(&self, contents: &[Value], word: usize) -> Value {
        match self.words.get(&word) {
            _ if self.everything => Value::poison(contents[word].width()),
            Some(value) => value.clone(),
            None => contents[word].clone(),
        }
    }
}

/// The word an address selects in a memory `depth` words deep, or `None`
/// if any of its bits is poison. An address of type `Index<N>` set from
/// outside may be `depth` or more, and is poison too.
fn word(address: &Value, depth: usize) -> Option<usize> {
    if !address.is_defined() {
        return None;
    }
    let word = address.bits.to_u32()? as usize;
    (word < depth).then_some(word)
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

fn eval(op: BinaryOp, left: &Bits, right: &Bits) -> Bits {
    match op {
        BinaryOp::And => left.and(right),
        BinaryOp::Or => left.or(right),
        BinaryOp::Xor => left.xor(right),
        BinaryOp::Add => left.add(right),
        BinaryOp::Sub => left.sub(right),
        BinaryOp::Mul => left.mul(right),
        BinaryOp::DivU => left.div(right, false),
        BinaryOp::DivS => left.div(right, true),
        BinaryOp::RemU => left.rem(right, false),
        BinaryOp::RemS => left.rem(right, true),
        BinaryOp::Eq => Bits::from_bool(left == right),
        BinaryOp::Ne => Bits::from_bool(left != right),
        BinaryOp::LtU => Bits::from_bool(left.lt_unsigned(right)),
        BinaryOp::LeU => Bits::from_bool(!right.lt_unsigned(left)),
        BinaryOp::LtS => Bits::from_bool(left.lt_signed(right)),
        BinaryOp::LeS => Bits::from_bool(!right.lt_signed(left)),
    }
}

/// `left op right` for a bitwise `op`, bit by bit. A result bit is poison
/// if an operand bit is, unless the other operand's bit decides it: a
/// defined 0 for `And`, a defined 1 for `Or`.
fn bitwise(op: BinaryOp, left: &Value, right: &Value) -> Value {
    // Poisoned bits are stored as 0, so `bits` holds only defined ones.
    let poison = match op {
        BinaryOp::And => {
            let left_open = left.bits.or(&left.poison);
            let right_open = right.bits.or(&right.poison);
            left.poison
                .and(&right_open)
                .or(&right.poison.and(&left_open))
        }
        BinaryOp::Or => left
            .poison
            .and(&right.bits.not())
            .or(&right.poison.and(&left.bits.not())),
        _ => left.poison.or(&right.poison),
    };
    Value::masked(eval(op, &left.bits, &right.bits), poison)
}

/// Amounts of at least the width shift every bit out.
fn shift(kind: ShiftKind, value: &Bits, amount: &Bits) -> Bits {
    let width = value.width();
    let amount = amount.to_u32().filter(|&amount| amount < width);
    match (kind, amount) {
        (ShiftKind::Left, Some(amount)) => value.shl(amount),
        (ShiftKind::RightLogical, Some(amount)) => value.lshr(amount),
        (ShiftKind::RightArithmetic, Some(amount)) => value.ashr(amount),
        (ShiftKind::RightArithmetic, None) => value.ashr(width - 1),
        (_, None) => Bits::zero(width),
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
            "module Free() -> (count: out u<8>) { reg c: u<8> = 0; c.next = c +% 1; count = c; }",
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
            "module M(a: in s<4>, b: in s<4>) -> (
                sum: out s<5>,
                difference: out s<5>,
                product: out s<8>,
                negated: out s<5>,
                less: out bool,
                less_equal: out bool,
                greater: out bool,
                greater_equal: out bool,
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
                module C() -> (count: out u<4>) @D {{ reg c: u<4> = 5; c.next = c +% 1; count = c; }}"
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
            module M() -> (slow: out u<8>, fast: out u<8> @Fast) {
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
    fn value(bits: u64, poison: u64, width: u32) -> Value {
        Value {
            bits: Bits::from_u64(bits, width),
            poison: Bits::from_u64(poison, width),
        }
    }

    #[test]
    fn sign_extension_copies_the_sign_bits_poison() {
        assert_eq!(
            value(0b1000, 0b0001, 4).extend(8, true),
            value(0b1111_1000, 0b0000_0001, 8)
        );
        assert_eq!(
            value(0b0001, 0b1000, 4).extend(8, true),
            value(0b0000_0001, 0b1111_1000, 8)
        );
        assert_eq!(
            value(0b0001, 0b1000, 4).extend(8, false),
            value(0b0000_0001, 0b0000_1000, 8)
        );
    }

    #[test]
    fn a_register_without_a_reset_value_is_poison_until_written() {
        let design = compile(
            SourceId::new(0),
            "module M(d: in u<8>) -> (q: out u<8>) { reg r: u<8>; r.next = d; q = r; }",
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
            module M() -> (q: out u<4>) @Cold { reg c: u<4> = 5; c.next = c +% 1; q = c; }",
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
            module M(d: in u<4>) -> (kept: out u<4>, loose: out u<4>) @Hot {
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
            "module M(d: in u<4>, s: in bool) -> (
                joined: out u<8>,
                low: out u<4>,
                inverted: out u<4>,
                sum: out u<5>,
                chosen: out u<4>,
                blind: out u<4>,
                masked: out u<4>,
                filled: out u<4>,
                flipped: out u<4>,
                moved: out u<4>,
                spread: out s<4>,
                lost: out u<4>,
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
                blind = if r[0] { d } else { d };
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
            "a poisoned select poisons everything, even when both arms agree"
        );

        simulator.set("s", Bits::from_bool(false)).unwrap();
        assert_eq!(simulator.peek("chosen").unwrap(), Value::poison(4));
    }
}
