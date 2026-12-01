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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemoryId(pub u32);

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

    /// The design as simulation sees it: each extern instance replaced by
    /// an instance of its model, or left out if its outputs are all clocks
    /// and resets. The clocks and resets extern instances sourced become
    /// ports of every module that needs them, up to the top.
    pub fn simulation(&self) -> Result<Design, MissingModel> {
        let mut modules = self.modules.clone();

        // Instances come before the modules that instantiate them.
        for index in 0..modules.len() {
            if modules[index].as_extern().is_some() {
                continue;
            }
            let module = &modules[index];
            let mut instances = Vec::new();
            // Each instance's new index, and its new port for each old output.
            let mut moved: Vec<Option<(InstanceId, Vec<usize>)>> = Vec::new();
            for instance in &module.instances {
                let submodule = self.module(instance.module);
                let Some(definition) = submodule.as_extern() else {
                    let ports = (0..instance.outputs.len()).collect();
                    moved.push(Some((InstanceId(instances.len() as u32), ports)));
                    instances.push(instance.clone());
                    continue;
                };
                let Some(model) = &definition.model else {
                    if !submodule.outputs.is_empty() {
                        return Err(MissingModel {
                            module: definition.written.clone(),
                            span: instance.span,
                        });
                    }
                    moved.push(None);
                    continue;
                };

                let replaced = self.module(model.module);
                let mut inputs = vec![NodeId(0); replaced.inputs.len()];
                for (&input, &port) in instance.inputs.iter().zip(&model.inputs) {
                    inputs[port] = input;
                }
                let mut outputs = vec![NodeId(0); replaced.outputs.len()];
                for (&output, &port) in instance.outputs.iter().zip(&model.outputs) {
                    outputs[port] = output;
                }
                moved.push(Some((
                    InstanceId(instances.len() as u32),
                    model.outputs.clone(),
                )));
                instances.push(Instance {
                    module: model.module,
                    inputs,
                    outputs,
                    inouts: Vec::new(),
                    ..instance.clone()
                });
            }

            let mut needs = module.needs.clone();
            for instance in &instances {
                needs.extend(&modules[instance.module.0 as usize].needs);
            }
            needs.sort_unstable();
            needs.dedup();

            let module = &mut modules[index];
            for node in &mut module.nodes {
                if let NodeKind::InstanceOutput { instance, port } = &mut node.kind {
                    let (moved, ports) = moved[instance.0 as usize]
                        .as_ref()
                        .expect("an instance left out has no outputs");
                    *instance = *moved;
                    *port = ports[*port];
                }
            }
            module.instances = instances;
            module.needs = needs;
            module.sources.clear();
        }

        Ok(Design {
            modules,
            domains: self.domains.clone(),
            top: self.top,
        })
    }

    /// The design as one module without instances: every instance's
    /// nodes copied in, its ports replaced by wires. The design has no
    /// extern instances: see `simulation`.
    pub fn flatten(&self) -> Module {
        let top = self.top();
        let mut flat = Module {
            name: top.name.clone(),
            kind: ModuleKind::Normal,
            inputs: top.inputs.clone(),
            outputs: Vec::new(),
            inouts: top.inouts.clone(),
            nodes: Vec::new(),
            order: Vec::new(),
            constants: Vec::new(),
            memories: Vec::new(),
            observed: Vec::new(),
            assertions: Vec::new(),
            instances: Vec::new(),
            summary: top.summary.clone(),
            needs: top.needs.clone(),
            sources: Vec::new(),
        };
        let base = self.inline(&mut flat, top, None, &[]);
        flat.outputs = top
            .outputs
            .iter()
            .map(|output| Output {
                driver: Some(NodeId(base + output.node().0)),
                ..output.clone()
            })
            .collect();
        let dependencies = dependencies(&flat.nodes, &[], &[]);
        flat.order = schedule(&dependencies).expect("each module was checked for loops");
        flat
    }

    /// Appends `module`'s nodes to `flat`, then its instances' recursively,
    /// and returns the index of its first node. `inputs` replace its `Input`
    /// nodes. The top has none and keeps its `Input` nodes. `instances` leads
    /// from the top to `module`.
    fn inline(
        &self,
        flat: &mut Module,
        module: &Module,
        inputs: Option<&[NodeId]>,
        instances: &[(Option<Symbol>, Span)],
    ) -> u32 {
        let base = flat.nodes.len() as u32;
        let constants = flat.constants.len() as u32;
        flat.constants.extend(module.constants.iter().cloned());
        let memories = flat.memories.len() as u32;
        let at = |id: NodeId| NodeId(base + id.0);

        flat.memories.extend(module.memories.iter().map(|memory| {
            Memory {
                writes: memory
                    .writes
                    .iter()
                    .map(|port| WritePort {
                        address: at(port.address),
                        data: at(port.data),
                        enable: at(port.enable),
                        span: port.span,
                    })
                    .collect(),
                ..memory.clone()
            }
        }));
        flat.observed.extend(module.observed.iter().map(|observed| {
            Observed {
                node: at(observed.node),
                path: observed
                    .path
                    .iter()
                    .map(|&(node, value)| (at(node), value))
                    .collect(),
                ..observed.clone()
            }
        }));
        flat.assertions
            .extend(module.assertions.iter().map(|assertion| {
                Assertion {
                    condition: at(assertion.condition),
                    path: assertion
                        .path
                        .iter()
                        .map(|&(node, value)| (at(node), value))
                        .collect(),
                    instances: instances.to_vec(),
                    ..assertion.clone()
                }
            }));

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
                NodeKind::MemRead {
                    memory,
                    address,
                    kind,
                } => NodeKind::MemRead {
                    memory: MemoryId(memories + memory.0),
                    address: at(address),
                    kind,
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
                let submodule = self.module(instance.module);
                assert!(
                    submodule.as_extern().is_none(),
                    "a simulated design has no extern instances"
                );
                let inputs: Vec<NodeId> = instance.inputs.iter().map(|&input| at(input)).collect();
                let mut nested = instances.to_vec();
                nested.push((instance.name.clone(), instance.span));
                self.inline(flat, submodule, Some(&inputs), &nested)
            })
            .collect();

        for (index, node) in module.nodes.iter().enumerate() {
            if let NodeKind::InstanceOutput { instance, port } = node.kind {
                let submodule = self.module(module.instances[instance.0 as usize].module);
                let driver = NodeId(bases[instance.0 as usize] + submodule.outputs[port].node().0);
                flat.nodes[base as usize + index].kind = NodeKind::Wire { driver };
            }
        }

        base
    }
}

/// An extern instance without a model, in a design being simulated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingModel {
    /// The extern module, as messages name it.
    pub module: Symbol,
    /// The instance.
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Instance {
    pub module: ModuleId,
    pub inputs: Vec<NodeId>,
    /// The `InstanceOutput` node of each output, in port order.
    pub outputs: Vec<NodeId>,
    /// The instantiating module's `inout` port for each of the module's.
    pub inouts: Vec<usize>,
    pub name: Option<Symbol>,
    pub span: Span,
    /// The values of the enclosing `for` loops, outermost first.
    pub iteration: Vec<BigInt>,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub name: Symbol,
    pub kind: ModuleKind,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Output>,
    /// Only the top module and extern modules have them.
    pub inouts: Vec<Inout>,
    pub nodes: Vec<Node>,
    pub order: Vec<NodeId>,
    pub constants: Vec<Bits>,
    pub memories: Vec<Memory>,
    /// The values the simulator checks for poison, besides write ports.
    pub observed: Vec<Observed>,
    pub assertions: Vec<Assertion>,
    pub instances: Vec<Instance>,
    /// For each output, the inputs it reads combinationally, ascending.
    pub summary: Vec<Vec<usize>>,
    /// The clocks and resets the module needs: those of the domains its
    /// registers, clocked memories and assertions use, and those its
    /// instances have ports for. Ascending.
    pub needs: Vec<Clocking>,
    /// The clocks and resets its extern instances drive.
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone)]
pub enum ModuleKind {
    Normal,
    Extern(Box<Extern>),
}

/// A black box, instantiated by its external name.
#[derive(Debug, Clone)]
pub struct Extern {
    /// The name it is instantiated under.
    pub name: Symbol,
    /// As messages name it: `Ram::<8>`.
    pub written: Symbol,
    /// The parameter overrides, in the order written.
    pub params: Vec<(Symbol, Param)>,
    /// Its `clock` and `reset` ports, in declaration order.
    pub clocks: Vec<ClockPort>,
    pub model: Option<Model>,
}

/// A Verilog parameter value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    Int(BigInt),
    Bool(bool),
    Str(String),
    Constant { bits: Bits, signed: bool },
}

/// A `clock` or `reset` port of an extern module.
#[derive(Debug, Clone)]
pub struct ClockPort {
    /// Its external name.
    pub name: Symbol,
    pub clocking: Clocking,
    pub output: bool,
}

/// The module that stands for an extern module in simulation.
#[derive(Debug, Clone)]
pub struct Model {
    pub module: ModuleId,
    /// The model's input for each of the extern module's inputs.
    pub inputs: Vec<usize>,
    /// The model's output for each of the extern module's outputs.
    pub outputs: Vec<usize>,
}

/// A domain's clock or its reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Clocking {
    pub domain: DomainId,
    pub signal: Signal,
}

impl Clocking {
    pub fn new(domain: DomainId, signal: Signal) -> Self {
        Self { domain, signal }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Signal {
    Clock,
    Reset,
}

/// A clock or reset an extern instance drives: port `port` of the
/// instance's `Extern::clocks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub clocking: Clocking,
    pub instance: InstanceId,
    pub port: usize,
}

/// A top-level or extern `inout` port.
#[derive(Debug, Clone)]
pub struct Inout {
    pub name: Symbol,
    pub width: u32,
}

impl Module {
    /// The extern module this is, if it is one.
    pub fn as_extern(&self) -> Option<&Extern> {
        match &self.kind {
            ModuleKind::Extern(definition) => Some(definition),
            ModuleKind::Normal => None,
        }
    }

    /// The clocks and resets the module has ports for: those it needs and doesn't source.
    pub fn clock_ports(&self) -> impl Iterator<Item = Clocking> + '_ {
        self.needs.iter().copied().filter(|&clocking| {
            !self
                .sources
                .iter()
                .any(|source| source.clocking == clocking)
        })
    }

    /// The domains whose clock the module has a port for, ascending.
    pub fn clocked_domains(&self) -> Vec<DomainId> {
        self.clock_ports()
            .filter(|clocking| clocking.signal == Signal::Clock)
            .map(|clocking| clocking.domain)
            .collect()
    }

    /// The domains whose reset the module has a port for, ascending.
    pub fn reset_domains(&self) -> Vec<DomainId> {
        self.clock_ports()
            .filter(|clocking| clocking.signal == Signal::Reset)
            .map(|clocking| clocking.domain)
            .collect()
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn constant(&self, id: ConstId) -> &Bits {
        &self.constants[id.0 as usize]
    }

    pub fn memory(&self, id: MemoryId) -> &Memory {
        &self.memories[id.0 as usize]
    }
}

#[derive(Debug, Clone)]
pub struct Memory {
    pub name: Symbol,
    pub domain: DomainId,
    /// The width of a word.
    pub width: u32,
    pub depth: u32,
    /// The contents of the first words. The words after them start as poison.
    pub init: Vec<Bits>,
    pub writes: Vec<WritePort>,
    pub span: Span,
    /// The values of the enclosing `for` loops, outermost first.
    pub iteration: Vec<BigInt>,
}

impl Memory {
    /// The width of an address: enough bits for every word, at least 1.
    pub fn address_width(&self) -> u32 {
        address_width(self.depth)
    }
}

/// The address width of a memory `depth` words deep.
pub fn address_width(depth: u32) -> u32 {
    (u32::BITS - (depth - 1).leading_zeros()).max(1)
}

/// A write port. Its operands are read only at the clock edge.
#[derive(Debug, Clone, Copy)]
pub struct WritePort {
    pub address: NodeId,
    pub data: NodeId,
    pub enable: NodeId,
    pub span: Span,
}

/// A value that must not hold poison where it runs.
#[derive(Debug, Clone)]
pub struct Observed {
    pub node: NodeId,
    pub kind: ObservedKind,
    /// Where it runs: each node must hold the given value.
    pub path: Vec<(NodeId, bool)>,
    pub span: Span,
}

/// An `assert`, `assume` or `cover` with a hardware condition.
#[derive(Debug, Clone)]
pub struct Assertion {
    pub kind: AssertionKind,
    pub domain: DomainId,
    pub condition: NodeId,
    pub message: Option<Box<str>>,
    /// Where it runs: each node must hold the given value.
    pub path: Vec<(NodeId, bool)>,
    /// The condition.
    pub span: Span,
    /// The instances from the top module down to the assertion's module,
    /// each with its name and where it is instantiated. Only `flatten` sets them.
    pub instances: Vec<(Option<Symbol>, Span)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssertionKind {
    Assert,
    Assume,
    Cover,
}

impl AssertionKind {
    /// The keyword: `assert`.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Assert => "assert",
            Self::Assume => "assume",
            Self::Cover => "cover",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservedKind {
    /// The condition of an `if`.
    Condition,
    /// Whether the pattern of a `match` arm matches.
    Test,
    /// A `match` guard.
    Guard,
    /// The address of a memory read.
    ReadAddress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadKind {
    /// Combinational.
    Async,
    /// Samples the address at the edge and holds the word until the next one.
    Sync(ReadDuringWrite),
}

/// What a sync read of an address written at the same edge returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadDuringWrite {
    Old,
    New,
}

#[derive(Debug, Clone)]
pub struct Port {
    pub name: Symbol,
    pub width: u32,
    pub signed: bool,
    /// The domain of its values.
    pub domain: DomainId,
    /// The parts of its type that not every bit pattern is a value of.
    pub limits: Vec<Limit>,
}

/// A part of a value whose bits must hold one of the part type's values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Limit {
    /// An `Index<bound>` at bits `lo .. lo + width`.
    Index { lo: u32, width: u32, bound: u32 },
    /// An enum whose tag is at bits `lo .. lo + width`: each variant's tag,
    /// with the limits of its payload.
    Enum {
        lo: u32,
        width: u32,
        variants: Vec<(Bits, Vec<Limit>)>,
    },
}

impl Limit {
    /// Whether `value` keeps this limit.
    pub fn holds(&self, value: &Bits) -> bool {
        match self {
            Self::Index { lo, width, bound } => value
                .slice(*lo, *width)
                .to_u32()
                .is_some_and(|index| index < *bound),
            Self::Enum {
                lo,
                width,
                variants,
            } => {
                let tag = value.slice(*lo, *width);
                variants
                    .iter()
                    .find(|(variant, _)| *variant == tag)
                    .is_some_and(|(_, limits)| limits.iter().all(|limit| limit.holds(value)))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Output {
    pub name: Symbol,
    pub width: u32,
    pub signed: bool,
    /// The domain of its values.
    pub domain: DomainId,
    /// `None` only in an extern module.
    pub driver: Option<NodeId>,
}

impl Output {
    /// The node driving the output, which every module but an extern module has.
    pub fn node(&self) -> NodeId {
        self.driver
            .expect("only an extern module's outputs have no driver")
    }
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
    /// Whether `name` is generated, as a pipeline stage register's is.
    /// Written names are claimed first.
    pub generated: bool,
    /// The domain of its value, or `None` for a value built only from constants.
    pub domain: Option<DomainId>,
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
    /// A read port. A sync read's address is read only at the clock edge.
    MemRead {
        memory: MemoryId,
        address: NodeId,
        kind: ReadKind,
    },
}

impl NodeKind {
    pub fn operands(self) -> impl Iterator<Item = NodeId> {
        let operands = match self {
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. }
            | NodeKind::MemRead {
                kind: ReadKind::Sync(_),
                ..
            } => [None, None, None],
            NodeKind::MemRead {
                address,
                kind: ReadKind::Async,
                ..
            } => [Some(address), None, None],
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
            Self::MemRead {
                memory,
                address,
                kind,
            } => Self::MemRead {
                memory,
                address: f(address),
                kind,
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
            let mut stack = vec![output.node()];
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
