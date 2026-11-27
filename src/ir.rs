use crate::bits::Bits;
use crate::lexer::Symbol;
use crate::source::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstId(pub u32);

#[derive(Debug, Clone)]
pub struct Module {
    pub name: Symbol,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Output>,
    pub nodes: Vec<Node>,
    pub order: Vec<NodeId>,
    pub constants: Vec<Bits>,
}

impl Module {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn constant(&self, id: ConstId) -> &Bits {
        &self.constants[id.0 as usize]
    }

    /// Whether the module has registers, and so `clk` and `rst` ports.
    pub fn has_registers(&self) -> bool {
        self.nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::Reg { .. }))
    }
}

#[derive(Debug, Clone)]
pub struct Port {
    pub name: Symbol,
    pub width: u32,
    pub signed: bool,
}

#[derive(Debug, Clone)]
pub struct Output {
    pub name: Symbol,
    pub width: u32,
    pub signed: bool,
    pub driver: NodeId,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: NodeKind,
    pub width: u32,
    pub span: Span,
    /// The source name of a register or `let`, or `None` for temporaries.
    pub name: Option<Symbol>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftKind {
    Left,
    RightLogical,
    RightArithmetic,
}

#[derive(Debug, Clone, Copy)]
pub enum NodeKind {
    Input(usize),
    Const(ConstId),
    Not(NodeId),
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
    Mux {
        select: NodeId,
        then: NodeId,
        otherwise: NodeId,
    },
    Wire {
        driver: NodeId,
    },
    Reg {
        init: ConstId,
        next: NodeId,
    },
}

impl NodeKind {
    pub fn operands(self) -> impl Iterator<Item = NodeId> {
        let operands = match self {
            NodeKind::Input(_) | NodeKind::Const(_) | NodeKind::Reg { .. } => [None, None, None],
            NodeKind::Not(operand)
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    And,
    Or,
    Xor,
    Add,
    Sub,
    Mul,
    Eq,
    Ne,
    LtU,
    LeU,
    LtS,
    LeS,
}

/// Orders nodes so each one comes after its `operands()`. If there is a
/// combinational loop, returns one loop instead, in data-flow order.
pub fn schedule(nodes: &[Node]) -> Result<Vec<NodeId>, Vec<NodeId>> {
    const UNVISITED: u32 = u32::MAX;

    let count = nodes.len();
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
            match nodes[node].kind.operands().nth(position) {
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

                    let reads_itself = nodes[node]
                        .kind
                        .operands()
                        .any(|operand| operand.0 as usize == node);
                    if component.len() > 1 || reads_itself {
                        return Err(find_cycle(nodes, &component));
                    }

                    order.push(NodeId(node as u32));
                }
            }
        }
    }

    Ok(order)
}

fn find_cycle(nodes: &[Node], component: &[NodeId]) -> Vec<NodeId> {
    let mut path = vec![component[0]];

    loop {
        let current = *path.last().unwrap();
        let next = nodes[current.0 as usize]
            .kind
            .operands()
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
