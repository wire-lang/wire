use crate::bits::Bits;
use crate::ir::{BinaryOp, Design, Module, NodeId, NodeKind, ShiftKind};

pub struct Simulator {
    module: Module,
    values: Vec<Bits>,
}

impl Simulator {
    pub fn new(design: &Design) -> Self {
        let module = design.flatten();
        let values = module
            .nodes
            .iter()
            .map(|node| Bits::zero(node.width))
            .collect();
        let mut simulator = Self { module, values };
        simulator.reset();
        simulator
    }

    pub fn reset(&mut self) {
        for (index, node) in self.module.nodes.iter().enumerate() {
            if let NodeKind::Reg { init, .. } = node.kind {
                self.values[index] = self.module.constant(init).clone();
            }
        }
    }

    /// One clock cycle. Returns the outputs as seen before the clock edge.
    pub fn step(&mut self, inputs: &[Bits]) -> Vec<Bits> {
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

        let next: Vec<(usize, Bits)> = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node.kind {
                NodeKind::Reg { next, .. } => Some((index, self.get(next).clone())),
                _ => None,
            })
            .collect();
        for (index, value) in next {
            self.values[index] = value;
        }

        outputs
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
}
