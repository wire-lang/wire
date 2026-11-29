use num_bigint::BigInt;

use crate::bits::Bits;
use crate::lexer::Symbol;
use crate::source::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InstanceId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DomainId(pub u32);

#[derive(Debug, Clone)]
pub struct Design {
    pub modules: Vec<Module>,
    pub domains: Vec<Domain>,
    pub top: ModuleId,
}

impl Design {
    pub fn module(&self, id: ModuleId) -> &Module {
        &self.modules[id.0 as usize]
    }

    pub fn top(&self) -> &Module {
        self.module(self.top)
    }

    pub fn domain(&self, id: DomainId) -> &Domain {
        &self.domains[id.0 as usize]
    }

    /// The design as one module without instances: every instance's
    /// nodes copied in, its ports replaced by wires.
    pub fn flatten(&self) -> Module {
        let top = self.top();
        let mut flat = Module {
            name: top.name.clone(),
            inputs: top.inputs.clone(),
            outputs: Vec::new(),
            nodes: Vec::new(),
            order: Vec::new(),
            constants: Vec::new(),
            instances: Vec::new(),
            summary: top.summary.clone(),
            domains: top.domains.clone(),
        };
        let base = self.inline(&mut flat, top, None);
        flat.outputs = top
            .outputs
            .iter()
            .map(|output| Output {
                driver: NodeId(base + output.driver.0),
                ..output.clone()
            })
            .collect();
        let dependencies = dependencies(&flat.nodes, &[], &[]);
        flat.order = schedule(&dependencies).expect("each module was checked for loops");
        flat
    }

    /// Appends `module`'s nodes to `flat`, then its instances' recursively,
    /// and returns the index of its first node. `inputs` replace its `Input`
    /// nodes. The top has none and keeps its `Input` nodes.
    fn inline(&self, flat: &mut Module, module: &Module, inputs: Option<&[NodeId]>) -> u32 {
        let base = flat.nodes.len() as u32;
        let constants = flat.constants.len() as u32;
        flat.constants.extend(module.constants.iter().cloned());
        let at = |id: NodeId| NodeId(base + id.0);

        for node in &module.nodes {
            let kind = match node.kind {
                NodeKind::Input(port) => match inputs {
                    Some(inputs) => NodeKind::Wire {
                        driver: inputs[port],
                    },
                    None => node.kind,
                },
                NodeKind::Const(constant) => NodeKind::Const(ConstId(constants + constant.0)),
                NodeKind::Reg { domain, init, next } => NodeKind::Reg {
                    domain,
                    init: init.map(|init| ConstId(constants + init.0)),
                    next: at(next),
                },
                kind => kind.map_operands(at),
            };
            flat.nodes.push(Node {
                kind,
                ..node.clone()
            });
        }

        let bases: Vec<u32> = module
            .instances
            .iter()
            .map(|instance| {
                let inputs: Vec<NodeId> = instance.inputs.iter().map(|&input| at(input)).collect();
                self.inline(flat, self.module(instance.module), Some(&inputs))
            })
            .collect();

        for (index, node) in module.nodes.iter().enumerate() {
            if let NodeKind::InstanceOutput { instance, port } = node.kind {
                let submodule = self.module(module.instances[instance.0 as usize].module);
                let driver = NodeId(bases[instance.0 as usize] + submodule.outputs[port].driver.0);
                flat.nodes[base as usize + index].kind = NodeKind::Wire { driver };
            }
        }

        base
    }
}

#[derive(Debug, Clone)]
pub struct Instance {
    pub module: ModuleId,
    pub inputs: Vec<NodeId>,
    /// The `InstanceOutput` node of each output, in port order.
    pub outputs: Vec<NodeId>,
    pub name: Option<Symbol>,
    pub span: Span,
    /// The values of the enclosing `for` loops, outermost first.
    pub iteration: Vec<BigInt>,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub name: Symbol,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Output>,
    pub nodes: Vec<Node>,
    pub order: Vec<NodeId>,
    pub constants: Vec<Bits>,
    pub instances: Vec<Instance>,
    /// For each output, the inputs it reads combinationally, ascending.
    pub summary: Vec<Vec<usize>>,
    /// The domains whose clock and reset ports the module has: those of
    /// its registers and of its instances, ascending.
    pub domains: Vec<DomainId>,
}

impl Module {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn constant(&self, id: ConstId) -> &Bits {
        &self.constants[id.0 as usize]
    }
}

#[derive(Debug, Clone)]
pub struct Port {
    pub name: Symbol,
    pub width: u32,
    pub signed: bool,
    /// The domain of its values.
    pub domain: DomainId,
}

#[derive(Debug, Clone)]
pub struct Output {
    pub name: Symbol,
    pub width: u32,
    pub signed: bool,
    /// The domain of its values.
    pub domain: DomainId,
    pub driver: NodeId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Domain {
    pub name: Symbol,
    pub clock: Symbol,
    pub reset: Option<Reset>,
    pub edge: Edge,
    pub init: Init,
    pub period_ps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reset {
    pub name: Symbol,
    pub kind: ResetKind,
    pub polarity: ResetPolarity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKind {
    Sync,
    Async,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetPolarity {
    High,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Rising,
    Falling,
}

/// Whether registers with a reset value start at it at power-on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Init {
    Defined,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: NodeKind,
    pub width: u32,
    pub span: Span,
    /// The source name of a register or `let`, or `None` for temporaries.
    pub name: Option<Symbol>,
    /// The values of the enclosing `for` loops, outermost first.
    pub iteration: Vec<BigInt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftKind {
    Left,
    RightLogical,
    RightArithmetic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReduceOp {
    And,
    Or,
    Xor,
}

#[derive(Debug, Clone, Copy)]
pub enum NodeKind {
    Input(usize),
    Const(ConstId),
    /// An undefined value: poison in simulation, `x` in Verilog.
    Poison,
    Not(NodeId),
    /// The AND, OR or XOR of every bit of the operand.
    Reduce(ReduceOp, NodeId),
    Binary(BinaryOp, NodeId, NodeId),
    Extend {
        value: NodeId,
        signed: bool,
    },
    Slice {
        value: NodeId,
        lo: u32,
    },
    Shift {
        kind: ShiftKind,
        value: NodeId,
        amount: NodeId,
    },
    Concat {
        high: NodeId,
        low: NodeId,
    },
    /// The bits of the operand in the opposite order.
    Reverse(NodeId),
    Mux {
        select: NodeId,
        then: NodeId,
        otherwise: NodeId,
    },
    Wire {
        driver: NodeId,
    },
    Reg {
        domain: DomainId,
        /// The reset value, or `None` for a register without one.
        init: Option<ConstId>,
        next: NodeId,
    },
    InstanceOutput {
        instance: InstanceId,
        port: usize,
    },
}

impl NodeKind {
    pub fn operands(self) -> impl Iterator<Item = NodeId> {
        let operands = match self {
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. } => [None, None, None],
            NodeKind::Not(operand)
            | NodeKind::Reduce(_, operand)
            | NodeKind::Reverse(operand)
            | NodeKind::Wire { driver: operand }
            | NodeKind::Extend { value: operand, .. }
            | NodeKind::Slice { value: operand, .. } => [Some(operand), None, None],
            NodeKind::Binary(_, left, right) => [Some(left), Some(right), None],
            NodeKind::Shift {
                value: first,
                amount: second,
                ..
            }
            | NodeKind::Concat {
                high: first,
                low: second,
            } => [Some(first), Some(second), None],
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => [Some(select), Some(then), Some(otherwise)],
        };
        operands.into_iter().flatten()
    }

    /// The same node reading `f(id)` wherever it reads `id`.
    pub fn map_operands(self, f: impl Fn(NodeId) -> NodeId) -> Self {
        match self {
            Self::Input(_) | Self::Const(_) | Self::Poison | Self::InstanceOutput { .. } => self,
            Self::Not(operand) => Self::Not(f(operand)),
            Self::Reduce(op, operand) => Self::Reduce(op, f(operand)),
            Self::Reverse(operand) => Self::Reverse(f(operand)),
            Self::Binary(op, left, right) => Self::Binary(op, f(left), f(right)),
            Self::Extend { value, signed } => Self::Extend {
                value: f(value),
                signed,
            },
            Self::Slice { value, lo } => Self::Slice {
                value: f(value),
                lo,
            },
            Self::Shift {
                kind,
                value,
                amount,
            } => Self::Shift {
                kind,
                value: f(value),
                amount: f(amount),
            },
            Self::Concat { high, low } => Self::Concat {
                high: f(high),
                low: f(low),
            },
            Self::Mux {
                select,
                then,
                otherwise,
            } => Self::Mux {
                select: f(select),
                then: f(then),
                otherwise: f(otherwise),
            },
            Self::Wire { driver } => Self::Wire { driver: f(driver) },
            Self::Reg { domain, init, next } => Self::Reg {
                domain,
                init,
                next: f(next),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    And,
    Or,
    Xor,
    Add,
    Sub,
    Mul,
    // A zero divisor gives poison.
    DivU,
    DivS,
    RemU,
    RemS,
    Eq,
    Ne,
    LtU,
    LeU,
    LtS,
    LeS,
}

/// Each node's combinational operands. An instance output's operands are
/// the instance inputs its submodule's summary lists, so loops through
/// submodules are found without flattening.
pub fn dependencies(
    nodes: &[Node],
    instances: &[Instance],
    modules: &[Module],
) -> Vec<Vec<NodeId>> {
    nodes
        .iter()
        .map(|node| match node.kind {
            NodeKind::InstanceOutput { instance, port } => {
                let instance = &instances[instance.0 as usize];
                modules[instance.module.0 as usize].summary[port]
                    .iter()
                    .map(|&input| instance.inputs[input])
                    .collect()
            }
            kind => kind.operands().collect(),
        })
        .collect()
}

/// For each output, the inputs it reads combinationally, ascending.
pub fn summarize(
    nodes: &[Node],
    dependencies: &[Vec<NodeId>],
    outputs: &[Output],
) -> Vec<Vec<usize>> {
    outputs
        .iter()
        .map(|output| {
            let mut seen = vec![false; nodes.len()];
            let mut stack = vec![output.driver];
            let mut inputs = Vec::new();
            while let Some(id) = stack.pop() {
                let index = id.0 as usize;
                if std::mem::replace(&mut seen[index], true) {
                    continue;
                }
                if let NodeKind::Input(port) = nodes[index].kind {
                    inputs.push(port);
                }
                stack.extend(&dependencies[index]);
            }
            inputs.sort_unstable();
            inputs
        })
        .collect()
}

/// Orders nodes so each one comes after its `dependencies`. If there is a
/// combinational loop, returns one loop instead, in data-flow order.
pub fn schedule(dependencies: &[Vec<NodeId>]) -> Result<Vec<NodeId>, Vec<NodeId>> {
    const UNVISITED: u32 = u32::MAX;

    let count = dependencies.len();
    let mut index = vec![UNVISITED; count];
    let mut lowlink = vec![0; count];
    let mut on_stack = vec![false; count];
    let mut stack = Vec::new();
    let mut next_index = 0;
    let mut order = Vec::with_capacity(count);

    for root in 0..count {
        if index[root] != UNVISITED {
            continue;
        }

        let mut frames = vec![(root, 0_usize)];
        index[root] = next_index;
        lowlink[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;

        while let Some(&(node, position)) = frames.last() {
            match dependencies[node].get(position).copied() {
                Some(operand) => {
                    frames.last_mut().unwrap().1 += 1;
                    let operand = operand.0 as usize;

                    if index[operand] == UNVISITED {
                        index[operand] = next_index;
                        lowlink[operand] = next_index;
                        next_index += 1;
                        stack.push(operand);
                        on_stack[operand] = true;
                        frames.push((operand, 0));
                    } else if on_stack[operand] {
                        lowlink[node] = lowlink[node].min(index[operand]);
                    }
                }
                None => {
                    frames.pop();
                    if let Some(&(parent, _)) = frames.last() {
                        lowlink[parent] = lowlink[parent].min(lowlink[node]);
                    }

                    if lowlink[node] != index[node] {
                        continue;
                    }

                    let mut component = Vec::new();
                    loop {
                        let member = stack.pop().unwrap();
                        on_stack[member] = false;
                        component.push(NodeId(member as u32));
                        if member == node {
                            break;
                        }
                    }

                    let reads_itself = dependencies[node]
                        .iter()
                        .any(|operand| operand.0 as usize == node);
                    if component.len() > 1 || reads_itself {
                        return Err(find_cycle(dependencies, &component));
                    }

                    order.push(NodeId(node as u32));
                }
            }
        }
    }

    Ok(order)
}

fn find_cycle(dependencies: &[Vec<NodeId>], component: &[NodeId]) -> Vec<NodeId> {
    let mut path = vec![component[0]];

    loop {
        let current = *path.last().unwrap();
        let next = dependencies[current.0 as usize]
            .iter()
            .copied()
            .find(|operand| component.contains(operand))
            .expect("every node in a loop reads another node in it");

        if let Some(position) = path.iter().position(|&id| id == next) {
            let mut cycle = path.split_off(position);
            cycle.reverse();
            return cycle;
        }

        path.push(next);
    }
}
