use crate::ir::{BinaryOp, Module, NodeId, NodeKind};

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
                NodeKind::Extend(value) => self.get(value),
                NodeKind::Slice { value, lo } => self.get(value) >> lo,
                NodeKind::Wire { driver } => self.get(driver),
                NodeKind::Binary(op, left, right) => eval(op, self.get(left), self.get(right)),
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

fn eval(op: BinaryOp, left: u64, right: u64) -> u64 {
    match op {
        BinaryOp::And => left & right,
        BinaryOp::Or => left | right,
        BinaryOp::Xor => left ^ right,
        BinaryOp::Add => left.wrapping_add(right),
        BinaryOp::Sub => left.wrapping_sub(right),
        BinaryOp::Mul => left.wrapping_mul(right),
        BinaryOp::Eq => u64::from(left == right),
        BinaryOp::Ne => u64::from(left != right),
    }
}

fn mask(width: u32) -> u64 {
    if width == 64 {
        u64::MAX
    } else {
        (1 << width) - 1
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
}
