use crate::bits::Bits;
use crate::ir::{
    BinaryOp, Design, Domain, DomainId, Module, NodeId, NodeKind, Reset, ResetKind, ResetPolarity,
    ShiftKind,
};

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
}

pub struct Simulator {
    module: Module,
    domains: Vec<Domain>,
    inputs: Vec<Bits>,
    /// Whether each domain's reset is asserted, by id.
    resets: Vec<bool>,
    values: Vec<Bits>,
    /// Whether `values` hold the combinational values of the current inputs
    /// and state.
    settled: bool,
    /// Picoseconds.
    time: u64,
    /// The time of the next active edge of each domain in use.
    next_edges: Vec<(DomainId, u64)>,
}

impl Simulator {
    /// A simulator at time 0 in the power-on state, with every input 0.
    pub fn new(design: &Design) -> Self {
        let module = design.flatten();

        let values = module
            .nodes
            .iter()
            .map(|node| Bits::zero(node.width))
            .collect();

        let inputs = module
            .inputs
            .iter()
            .map(|port| Bits::zero(port.width))
            .collect();

        let next_edges = module.domains.iter().map(|&id| (id, 0)).collect();

        let mut simulator = Self {
            module,
            domains: design.domains.clone(),
            inputs,
            resets: vec![false; design.domains.len()],
            values,
            settled: false,
            time: 0,
            next_edges,
        };

        simulator.power_on();
        simulator
    }

    /// With `init: defined`, every register starts at its reset value.
    fn power_on(&mut self) {
        for (index, node) in self.module.nodes.iter().enumerate() {
            if let NodeKind::Reg { init, .. } = node.kind {
                self.values[index] = self.module.constant(init).clone();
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
            expect_width(port, self.module.inputs[index].width, &value)?;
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

    /// An output's value, computed from the current inputs and state.
    pub fn peek(&mut self, port: &str) -> Result<Bits, SimError> {
        let output = self
            .module
            .outputs
            .iter()
            .position(|output| output.name.as_str() == port)
            .ok_or_else(|| SimError::UnknownOutput(port.to_string()))?;

        self.settle();

        Ok(self.get(self.module.outputs[output].driver).clone())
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
    /// edges up to and including that time.
    /// Panics if `domain` is not in use.
    pub fn step(&mut self, domain: DomainId) {
        assert!(
            self.module.domains.contains(&domain),
            "domain `{}` is not in use",
            self.domains[domain.0 as usize].name
        );

        while !self.advance().contains(&domain) {}
    }

    /// Advances time by `ps`, committing every edge before the new time.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn run_for(&mut self, ps: u64) {
        let end = self.time + ps;

        while self.next_edge().is_some_and(|(time, _)| time < end) {
            self.advance();
        }

        self.time = end;
    }

    /// Asserts `domain`'s reset, steps `domain` `cycles` times, then
    /// releases it.
    /// Panics if `domain` has no reset.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset(&mut self, domain: DomainId, cycles: u64) {
        assert!(
            self.domains[domain.0 as usize].reset.is_some(),
            "domain `{}` has no reset",
            self.domains[domain.0 as usize].name
        );

        self.resets[domain.0 as usize] = true;
        self.settled = false;

        for _ in 0..cycles {
            self.step(domain);
        }

        self.resets[domain.0 as usize] = false;
        self.settled = false;
    }

    /// Moves to the next active edge and commits every domain with an edge
    /// then. Returns those domains.
    fn advance(&mut self) -> Vec<DomainId> {
        let (time, edges) = self.next_edge().expect("the top uses a domain");

        self.time = time;
        self.commit(&edges);

        for (domain, next) in &mut self.next_edges {
            if *next == time {
                *next += self.domains[domain.0 as usize].period_ps;
            }
        }
        edges
    }

    /// Loads every register of `edges` with its next value, or its reset
    /// value while its domain's reset is asserted. All next values are
    /// computed before any register changes.
    fn commit(&mut self, edges: &[DomainId]) {
        self.settle();

        let next: Vec<(usize, Bits)> = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node.kind {
                NodeKind::Reg { domain, init, next } if edges.contains(&domain) => {
                    let value = match self.asserted_reset(domain) {
                        Some(_) => self.module.constant(init),
                        None => self.get(next),
                    };
                    Some((index, value.clone()))
                }
                _ => None,
            })
            .collect();

        for (index, value) in next {
            self.values[index] = value;
        }
        self.settled = false;
    }

    /// Computes every combinational node. Registers whose async reset is
    /// asserted are held at their reset value first.
    fn settle(&mut self) {
        if self.settled {
            return;
        }

        for index in 0..self.values.len() {
            if let NodeKind::Reg { domain, init, .. } = self.module.nodes[index].kind
                && self
                    .asserted_reset(domain)
                    .is_some_and(|reset| reset.kind == ResetKind::Async)
            {
                self.values[index] = self.module.constant(init).clone();
            }
        }

        for &id in &self.module.order {
            let node = self.module.node(id);
            let value = match node.kind {
                NodeKind::Input(port) => self.inputs[port].clone(),
                NodeKind::Const(constant) => self.module.constant(constant).clone(),
                NodeKind::Not(operand) => self.get(operand).not(),
                NodeKind::Extend { value, signed } => self.get(value).extend(node.width, signed),
                NodeKind::Slice { value, lo } => self.get(value).slice(lo, node.width),
                NodeKind::Shift {
                    kind,
                    value,
                    amount,
                } => shift(kind, self.get(value), self.get(amount)),
                NodeKind::Concat { high, low } => Bits::concat(self.get(high), self.get(low)),
                NodeKind::Wire { driver } => self.get(driver).clone(),
                NodeKind::Binary(op, left, right) => eval(op, self.get(left), self.get(right)),
                NodeKind::Mux {
                    select,
                    then,
                    otherwise,
                } => {
                    let chosen = if self.get(select).bit(0) {
                        then
                    } else {
                        otherwise
                    };
                    self.get(chosen).clone()
                }
                NodeKind::Reg { .. } => continue,
                NodeKind::InstanceOutput { .. } => {
                    unreachable!("a flattened design has no instances")
                }
            };
            debug_assert_eq!(value.width(), node.width, "node {id:?}");
            self.values[id.0 as usize] = value;
        }
        self.settled = true;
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

    /// The domain in use whose reset port is `port`, and its polarity.
    fn reset_port(&self, port: &str) -> Option<(DomainId, ResetPolarity)> {
        self.module.domains.iter().find_map(|&id| {
            let reset = self.domains[id.0 as usize].reset.as_ref()?;
            (reset.name.as_str() == port).then_some((id, reset.polarity))
        })
    }

    fn is_clock(&self, port: &str) -> bool {
        self.module
            .domains
            .iter()
            .any(|&id| self.domains[id.0 as usize].clock.as_str() == port)
    }

    fn get(&self, id: NodeId) -> &Bits {
        &self.values[id.0 as usize]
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

fn eval(op: BinaryOp, left: &Bits, right: &Bits) -> Bits {
    match op {
        BinaryOp::And => left.and(right),
        BinaryOp::Or => left.or(right),
        BinaryOp::Xor => left.xor(right),
        BinaryOp::Add => left.add(right),
        BinaryOp::Sub => left.sub(right),
        BinaryOp::Mul => left.mul(right),
        BinaryOp::Eq => Bits::from_bool(left == right),
        BinaryOp::Ne => Bits::from_bool(left != right),
        BinaryOp::LtU => Bits::from_bool(left.lt_unsigned(right)),
        BinaryOp::LeU => Bits::from_bool(!right.lt_unsigned(left)),
        BinaryOp::LtS => Bits::from_bool(left.lt_signed(right)),
        BinaryOp::LeS => Bits::from_bool(!right.lt_signed(left)),
    }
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

        if let Some(&domain) = simulator.module.domains.first() {
            simulator.step(domain);
        }
        outputs
    }

    pub(crate) fn peek_u64(simulator: &mut Simulator, port: &str) -> u64 {
        u64::try_from(simulator.peek(port).unwrap().to_biguint()).expect("output fits in a u64")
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
        let domain = design.top().domains[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain);
        simulator.step(domain);
        assert_eq!(peek_u64(&mut simulator, "count"), 7);

        simulator.set("rst", Bits::from_bool(true)).unwrap();
        assert_eq!(
            peek_u64(&mut simulator, "count"),
            7,
            "a sync reset waits for the edge"
        );
        simulator.step(domain);
        assert_eq!(peek_u64(&mut simulator, "count"), 5);

        simulator.set("rst", Bits::from_bool(false)).unwrap();
        simulator.step(domain);
        assert_eq!(peek_u64(&mut simulator, "count"), 6);
    }

    #[test]
    fn async_reset_acts_when_asserted() {
        let design = counter("rst_n async low");
        let domain = design.top().domains[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain);
        assert_eq!(peek_u64(&mut simulator, "count"), 6);

        simulator.set("rst_n", Bits::from_bool(false)).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);
        simulator.step(domain);
        assert_eq!(peek_u64(&mut simulator, "count"), 5);

        simulator.set("rst_n", Bits::from_bool(true)).unwrap();
        assert_eq!(peek_u64(&mut simulator, "count"), 5);
        simulator.step(domain);
        assert_eq!(peek_u64(&mut simulator, "count"), 6);
    }

    #[test]
    fn reset_holds_for_whole_cycles() {
        let design = counter("rst sync high");
        let domain = design.top().domains[0];
        let mut simulator = Simulator::new(&design);
        simulator.step(domain);
        simulator.step(domain);
        simulator.reset(domain, 2);
        assert_eq!(peek_u64(&mut simulator, "count"), 5);
        simulator.step(domain);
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
        let [sys, fast] = design.top().domains[..] else {
            panic!("two domains in use");
        };
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.next_edge(), Some((0, vec![sys, fast])));

        // Sys edges at 0 and 10 000. Fast at 0, 4 000, ..., 16 000.
        simulator.run_for(20_000);
        assert_eq!(peek_u64(&mut simulator, "slow"), 2);
        assert_eq!(peek_u64(&mut simulator, "fast"), 5);
        assert_eq!(simulator.next_edge(), Some((20_000, vec![sys, fast])));

        simulator.step(sys);
        assert_eq!(peek_u64(&mut simulator, "slow"), 3);
        assert_eq!(peek_u64(&mut simulator, "fast"), 6);

        simulator.step(fast);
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
}
