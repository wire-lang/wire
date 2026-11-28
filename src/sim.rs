use crate::bits::Bits;
use crate::ir::{
    BinaryOp, Design, Domain, DomainId, Module, NodeId, NodeKind, Reset, ResetKind, ShiftKind,
};

pub struct Simulator {
    module: Module,
    domains: Vec<Domain>,
    /// Whether each domain's reset is asserted, by id.
    resets: Vec<bool>,
    values: Vec<Bits>,
}

impl Simulator {
    /// A simulator in the power-on state. `step` is one active edge of the
    /// top's domain, so the top may use at most one.
    pub fn new(design: &Design) -> Result<Self, &'static str> {
        let module = design.flatten();
        if module.domains.len() > 1 {
            return Err("simulating more than one domain is not supported yet");
        }

        let values = module
            .nodes
            .iter()
            .map(|node| Bits::zero(node.width))
            .collect();
        let mut simulator = Self {
            module,
            domains: design.domains.clone(),
            resets: vec![false; design.domains.len()],
            values,
        };
        simulator.power_on();
        Ok(simulator)
    }

    /// With `init: defined`, every register starts at its reset value.
    fn power_on(&mut self) {
        for (index, node) in self.module.nodes.iter().enumerate() {
            if let NodeKind::Reg { init, .. } = node.kind {
                self.values[index] = self.module.constant(init).clone();
            }
        }
    }

    /// Asserts or releases `domain`'s reset for the following steps. A
    /// domain without a reset ignores it.
    pub fn set_reset(&mut self, domain: DomainId, asserted: bool) {
        self.resets[domain.0 as usize] = asserted;
    }

    /// One active edge. Returns the outputs as seen before the edge.
    pub fn step(&mut self, inputs: &[Bits]) -> Vec<Bits> {
        // An asserted async reset acts at once, so this step's outputs
        // already see the reset values.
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
                NodeKind::Input(port) => inputs[port].clone(),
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

        let outputs = self
            .module
            .outputs
            .iter()
            .map(|output| self.get(output.driver).clone())
            .collect();

        // At the edge, every asserted reset acts, sync or async.
        let next: Vec<(usize, Bits)> = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node.kind {
                NodeKind::Reg { domain, init, next } => {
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

        outputs
    }

    /// `domain`'s reset, if it has one and it is asserted.
    fn asserted_reset(&self, domain: DomainId) -> Option<&Reset> {
        let reset = self.domains[domain.0 as usize].reset.as_ref()?;
        self.resets[domain.0 as usize].then_some(reset)
    }

    fn get(&self, id: NodeId) -> &Bits {
        &self.values[id.0 as usize]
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

    /// `Simulator::step` with every port's bits in a `u64`.
    pub(crate) fn step_u64(simulator: &mut Simulator, inputs: &[u64]) -> Vec<u64> {
        let inputs: Vec<Bits> = simulator
            .module
            .inputs
            .iter()
            .zip(inputs)
            .map(|(port, &value)| Bits::from_u64(value, port.width))
            .collect();
        simulator
            .step(&inputs)
            .iter()
            .map(|value| u64::try_from(value.to_biguint()).expect("output fits in a u64"))
            .collect()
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
        let mut simulator = Simulator::new(&module).unwrap();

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
        let mut simulator = Simulator::new(&module).unwrap();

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
        let mut simulator = Simulator::new(&design).unwrap();
        assert_eq!(step_u64(&mut simulator, &[]), [5]);
        assert_eq!(step_u64(&mut simulator, &[]), [6]);
        simulator.set_reset(domain, true);
        assert_eq!(
            step_u64(&mut simulator, &[]),
            [7],
            "a sync reset waits for the edge"
        );
        assert_eq!(step_u64(&mut simulator, &[]), [5]);
        simulator.set_reset(domain, false);
        assert_eq!(step_u64(&mut simulator, &[]), [5]);
        assert_eq!(step_u64(&mut simulator, &[]), [6]);
    }

    #[test]
    fn async_reset_acts_before_the_outputs() {
        let design = counter("rst_n async low");
        let domain = design.top().domains[0];
        let mut simulator = Simulator::new(&design).unwrap();
        assert_eq!(step_u64(&mut simulator, &[]), [5]);
        assert_eq!(step_u64(&mut simulator, &[]), [6]);
        simulator.set_reset(domain, true);
        assert_eq!(
            step_u64(&mut simulator, &[]),
            [5],
            "an async reset acts at once"
        );
        assert_eq!(step_u64(&mut simulator, &[]), [5]);
        simulator.set_reset(domain, false);
        assert_eq!(step_u64(&mut simulator, &[]), [5]);
        assert_eq!(step_u64(&mut simulator, &[]), [6]);
    }
}
