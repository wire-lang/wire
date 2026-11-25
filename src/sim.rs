use crate::ir::{BinaryOp, Module, NodeId, NodeKind, ShiftKind, mask, to_signed};

pub struct Simulator<'a> {
    module: &'a Module,
    values: Vec<u64>,
}

impl<'a> Simulator<'a> {
    pub fn new(module: &'a Module) -> Self {
        let mut simulator = Self {
            module,
            values: vec![0; module.nodes.len()],
        };

        simulator.reset();
        simulator
    }

    pub fn reset(&mut self) {
        for (index, node) in self.module.nodes.iter().enumerate() {
            if let NodeKind::Reg { init, .. } = node.kind {
                self.values[index] = init;
            }
        }
    }

    /// One clock cycle. Returns the outputs as seen before the clock edge.
    pub fn step(&mut self, inputs: &[u64]) -> Vec<u64> {
        for &id in &self.module.order {
            let node = self.module.node(id);
            let value = match node.kind {
                NodeKind::Input(port) => inputs[port],
                NodeKind::Const(value) => value,
                NodeKind::Not(operand) => !self.get(operand),
                NodeKind::Extend { value, signed } => {
                    if signed {
                        to_signed(self.get(value), self.module.node(value).width) as u64
                    } else {
                        self.get(value)
                    }
                }
                NodeKind::Slice { value, lo } => self.get(value) >> lo,
                NodeKind::Shift {
                    kind,
                    value,
                    amount,
                } => shift(
                    kind,
                    self.get(value),
                    self.get(amount),
                    self.module.node(value).width,
                ),
                NodeKind::Concat { high, low } => {
                    (self.get(high) << self.module.node(low).width) | self.get(low)
                }
                NodeKind::Wire { driver } => self.get(driver),
                NodeKind::Binary(op, left, right) => eval(
                    op,
                    self.get(left),
                    self.get(right),
                    self.module.node(left).width,
                ),
                NodeKind::Mux {
                    select,
                    then,
                    otherwise,
                } => {
                    if self.get(select) != 0 {
                        self.get(then)
                    } else {
                        self.get(otherwise)
                    }
                }
                NodeKind::Reg { .. } => continue,
            };
            self.values[id.0 as usize] = value & mask(node.width);
        }

        let outputs = self
            .module
            .outputs
            .iter()
            .map(|output| self.get(output.driver))
            .collect();

        let next: Vec<(usize, u64)> = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node.kind {
                NodeKind::Reg { next, .. } => Some((index, self.get(next))),
                _ => None,
            })
            .collect();

        for (index, value) in next {
            self.values[index] = value
        }

        outputs
    }

    fn get(&self, id: NodeId) -> u64 {
        self.values[id.0 as usize]
    }
}

fn eval(op: BinaryOp, left: u64, right: u64, width: u32) -> u64 {
    match op {
        BinaryOp::And => left & right,
        BinaryOp::Or => left | right,
        BinaryOp::Xor => left ^ right,
        BinaryOp::Add => left.wrapping_add(right),
        BinaryOp::Sub => left.wrapping_sub(right),
        BinaryOp::Mul => left.wrapping_mul(right),
        BinaryOp::Eq => u64::from(left == right),
        BinaryOp::Ne => u64::from(left != right),
        BinaryOp::LtU => u64::from(left < right),
        BinaryOp::LeU => u64::from(left <= right),
        BinaryOp::LtS => u64::from(to_signed(left, width) < to_signed(right, width)),
        BinaryOp::LeS => u64::from(to_signed(left, width) <= to_signed(right, width)),
    }
}

fn shift(kind: ShiftKind, value: u64, amount: u64, width: u32) -> u64 {
    let width = u64::from(width);
    match kind {
        ShiftKind::Left if amount >= width => 0,
        ShiftKind::Left => value << amount,
        ShiftKind::RightLogical if amount >= width => 0,
        ShiftKind::RightLogical => value >> amount,
        ShiftKind::RightArithmetic => (to_signed(value, width as u32) >> amount.min(63)) as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile;
    use crate::source::SourceId;

    #[test]
    fn free_running_counter_wraps() {
        let module = compile(
            SourceId::new(0),
            "module Free() -> (count: out u<8>) { reg c: u<8> = 0; c.next = c +% 1; count = c; }",
        )
        .unwrap();
        let mut simulator = Simulator::new(&module);

        let counts: Vec<u64> = (0..257).map(|_| simulator.step(&[])[0]).collect();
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
                let outputs = simulator.step(&[a as u64 & mask(4), b as u64 & mask(4)]);
                let signed: Vec<i64> = outputs
                    .iter()
                    .zip(&module.outputs)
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
