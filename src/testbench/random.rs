//! Random netlists for differential testing: each runs in the simulator
//! and in Verilator on the emitted Verilog with the same random stimuli.

use num_bigint::BigInt;

use super::tests::{Rng, differential_run, parallel_map};
use crate::bits::Bits;
use crate::ir::{
    BinaryOp, Clocking, ConstId, Contents, Design, Domain, DomainId, Edge, Init, Instance,
    InstanceId, Memory, MemoryId, Module, ModuleId, ModuleKind, Node, NodeId, NodeKind, Output,
    Port, ReadDuringWrite, ReadKind, ReduceOp, Reset, ResetKind, ResetPolarity, ShiftKind, Signal,
    WritePort, address_width,
};
use crate::lexer::Symbol;
use crate::schedule;
use crate::source::Span;

/// Source names nodes and instances may take: some are Verilog keywords,
/// some repeat, so escaping and suffixes are exercised.
const NAMES: [&str; 8] = ["q", "x", "x_1", "reg", "wire", "new", "begin", "out"];

const BINARY: [BinaryOp; 16] = [
    BinaryOp::And,
    BinaryOp::Or,
    BinaryOp::Xor,
    BinaryOp::Add,
    BinaryOp::Sub,
    BinaryOp::Mul,
    BinaryOp::DivU,
    BinaryOp::DivS,
    BinaryOp::RemU,
    BinaryOp::RemS,
    BinaryOp::Eq,
    BinaryOp::Ne,
    BinaryOp::LtU,
    BinaryOp::LeU,
    BinaryOp::LtS,
    BinaryOp::LeS,
];

impl Rng {
    /// A number in `0..n`.
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// Whether an event of probability `percent` in 100 happens.
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    /// A width: mostly narrow, sometimes one or two words, sometimes wider.
    fn width(&mut self) -> u32 {
        match self.below(10) {
            0..=4 => 1 + self.below(8) as u32,
            5..=7 => 9 + self.below(56) as u32,
            _ => 65 + self.below(66) as u32,
        }
    }

    fn pick<'t, T>(&mut self, items: &'t [T]) -> &'t T {
        &items[self.below(items.len())]
    }
}

/// The modules and domains of the design being generated.
struct Generator {
    rng: Rng,
    domains: Vec<Domain>,
    modules: Vec<Module>,
    /// For each module, whether each input must be free of poison.
    clean_inputs: Vec<Vec<bool>>,
}

/// A module being generated.
struct Builder<'g> {
    generator: &'g mut Generator,
    nodes: Vec<Node>,
    constants: Vec<Bits>,
    memories: Vec<Memory>,
    instances: Vec<Instance>,
    /// The values operations can read: each node with its domain, or
    /// `None` for one built from constants. Sync reads and registers are
    /// values too.
    values: Vec<(NodeId, Option<DomainId>)>,
    /// Whether each node is free of poison: built without poison,
    /// registers, memories, instances or division from clean inputs.
    clean: Vec<bool>,
    /// Whether each input is free of poison.
    clean_inputs: Vec<bool>,
}

impl Builder<'_> {
    fn rng(&mut self) -> &mut Rng {
        &mut self.generator.rng
    }

    fn push(&mut self, kind: NodeKind, width: u32, domain: Option<DomainId>) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        let clean = match kind {
            NodeKind::Input(port) => self.clean_inputs[port],
            NodeKind::Const(_) => true,
            NodeKind::Poison
            | NodeKind::Reg { .. }
            | NodeKind::MemRead { .. }
            | NodeKind::InstanceOutput { .. }
            | NodeKind::Binary(
                BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS,
                ..,
            ) => false,
            kind => kind
                .operands()
                .all(|operand| self.clean[operand.0 as usize]),
        };
        self.clean.push(clean);
        // A combinational value built only from constants is in no domain.
        let domain = match kind {
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Reg { .. }
            | NodeKind::MemRead { .. }
            | NodeKind::InstanceOutput { .. } => domain,
            kind => kind
                .operands()
                .find_map(|operand| self.nodes[operand.0 as usize].domain),
        };
        // Only registers and `let`s have source names.
        let named = matches!(kind, NodeKind::Reg { .. } | NodeKind::Wire { .. });
        let (name, iteration) = match named && self.rng().chance(60) {
            true => self.name(),
            false => (None, Vec::new()),
        };
        self.nodes.push(Node {
            attributes: Vec::new(),
            kind,
            width,
            span: Span::command_line(),
            name,
            generated: false,
            pinned: false,
            domain,
            iteration,
            label: None,
        });
        self.values.push((id, domain));
        id
    }

    /// A source name and the values of its loops, as if declared in a `for`.
    fn name(&mut self) -> (Option<Symbol>, Vec<BigInt>) {
        let name = Symbol::from(*self.rng().pick(&NAMES));
        let iteration = match self.rng().chance(25) {
            true => vec![BigInt::from(self.rng().below(3) as i64 - 1)],
            false => Vec::new(),
        };
        (Some(name), iteration)
    }

    fn width(&self, node: NodeId) -> u32 {
        self.nodes[node.0 as usize].width
    }

    fn domain(&mut self) -> DomainId {
        let count = self.generator.domains.len();
        DomainId(self.rng().below(count) as u32)
    }

    fn constant(&mut self, width: u32) -> NodeId {
        let bits = self.rng().bits(width);
        let id = ConstId(self.constants.len() as u32);
        self.constants.push(bits);
        self.push(NodeKind::Const(id), width, None)
    }

    /// A value that may be read in `domain`: one in it or in none. Prefers
    /// recent values, so chains of operations form.
    fn operand(&mut self, domain: DomainId) -> NodeId {
        self.operand_where(domain, false)
    }

    /// `operand`, free of poison if `clean`.
    fn operand_where(&mut self, domain: DomainId, clean: bool) -> NodeId {
        let usable: Vec<NodeId> = self
            .values
            .iter()
            .filter(|(_, other)| other.is_none_or(|other| other == domain))
            .filter(|(node, _)| !clean || self.clean[node.0 as usize])
            .map(|&(node, _)| node)
            .collect();
        if usable.is_empty() || self.rng().chance(10) {
            let width = self.rng().width();
            return self.constant(width);
        }
        let recent = usable.len().saturating_sub(6);
        match self.rng().chance(50) {
            true => usable[recent + self.rng().below(usable.len() - recent)],
            false => *self.rng().pick(&usable),
        }
    }

    /// `operand`, sliced or extended to `width`.
    fn operand_of(&mut self, width: u32, domain: DomainId) -> NodeId {
        let node = self.operand(domain);
        self.resize(node, width, domain)
    }

    /// `operand_of`, free of poison.
    fn clean_operand_of(&mut self, width: u32, domain: DomainId) -> NodeId {
        let node = self.operand_where(domain, true);
        self.resize(node, width, domain)
    }

    fn resize(&mut self, node: NodeId, width: u32, domain: DomainId) -> NodeId {
        let from = self.width(node);
        let domain = self.nodes[node.0 as usize].domain.map(|_| domain);
        if from > width {
            let lo = self.rng().below((from - width + 1) as usize) as u32;
            self.push(NodeKind::Slice { value: node, lo }, width, domain)
        } else if from < width {
            let signed = self.rng().chance(50);
            let kind = NodeKind::Extend {
                value: node,
                signed,
            };
            self.push(kind, width, domain)
        } else {
            node
        }
    }

    /// One random operation in a random domain, its result sometimes
    /// named by a `let`.
    fn operation(&mut self) {
        let before = self.nodes.len();
        let domain = self.domain();
        self.operation_in(domain);
        if self.nodes.len() > before && self.rng().chance(25) {
            let driver = NodeId(self.nodes.len() as u32 - 1);
            let width = self.width(driver);
            let domain = self.nodes[driver.0 as usize].domain;
            self.push(NodeKind::Wire { driver }, width, domain);
        }
    }

    fn operation_in(&mut self, domain: DomainId) {
        let some = Some(domain);
        match self.rng().below(14) {
            0 => {
                let value = self.operand(domain);
                let width = self.width(value);
                self.push(NodeKind::Not(value), width, some);
            }
            1 => {
                let value = self.operand(domain);
                let op = *self
                    .rng()
                    .pick(&[ReduceOp::And, ReduceOp::Or, ReduceOp::Xor]);
                self.push(NodeKind::Reduce(op, value), 1, some);
            }
            2..=4 => {
                let left = self.operand(domain);
                let width = self.width(left);
                let right = self.operand_of(width, domain);
                let op = *self.rng().pick(&BINARY);
                let result = match op {
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::LtU
                    | BinaryOp::LeU
                    | BinaryOp::LtS
                    | BinaryOp::LeS => 1,
                    _ => width,
                };
                self.push(NodeKind::Binary(op, left, right), result, some);
            }
            5 => {
                let value = self.operand(domain);
                let width = self.width(value);
                let amount = self.operand(domain);
                let amount = match self.width(amount) {
                    wide if wide > 8 => {
                        let narrow = 1 + self.rng().below(8) as u32;
                        self.resize(amount, narrow, domain)
                    }
                    _ => amount,
                };
                let kind = *self.rng().pick(&[
                    ShiftKind::Left,
                    ShiftKind::RightLogical,
                    ShiftKind::RightArithmetic,
                ]);
                self.push(
                    NodeKind::Shift {
                        kind,
                        value,
                        amount,
                    },
                    width,
                    some,
                );
            }
            6 => {
                let high = self.operand(domain);
                let low = self.operand(domain);
                let width = self.width(high) + self.width(low);
                if width <= 160 {
                    self.push(NodeKind::Concat { high, low }, width, some);
                }
            }
            7 => {
                let value = self.operand(domain);
                let width = self.width(value);
                self.push(NodeKind::Reverse(value), width, some);
            }
            8 | 9 => {
                let select = self.operand_of(1, domain);
                let then = self.operand(domain);
                let width = self.width(then);
                let otherwise = self.operand_of(width, domain);
                let kind = NodeKind::Mux {
                    select,
                    then,
                    otherwise,
                };
                self.push(kind, width, some);
            }
            10 => {
                let value = self.operand(domain);
                let width = self.rng().width();
                self.resize(value, width, domain);
            }
            11 => {
                let driver = self.operand(domain);
                let width = self.width(driver);
                self.push(NodeKind::Wire { driver }, width, some);
            }
            12 => {
                let value = self.operand(domain);
                let count = 2 + self.rng().below(3) as u32;
                let width = self.width(value) * count;
                if width <= 160 {
                    self.push(NodeKind::Repeat(value), width, some);
                }
            }
            _ => {
                if self.memories.is_empty() || self.rng().chance(50) {
                    let width = self.rng().width();
                    match self.rng().chance(30) {
                        true => self.push(NodeKind::Poison, width, None),
                        false => self.constant(width),
                    };
                } else {
                    self.read();
                }
            }
        }
    }

    /// A read port of a random memory.
    fn read(&mut self) {
        let count = self.memories.len();
        let index = self.rng().below(count);
        let (domain, width, depth) = {
            let memory = &self.memories[index];
            (memory.domain, memory.width, memory.depth)
        };
        let address = self.operand_of(address_width(depth), domain);
        let kind = match self.rng().below(3) {
            0 => ReadKind::Async,
            1 => ReadKind::Sync(ReadDuringWrite::Old),
            _ => ReadKind::Sync(ReadDuringWrite::New),
        };
        let read = NodeKind::MemRead {
            memory: MemoryId(index as u32),
            address,
            kind,
        };
        self.push(read, width, Some(domain));
    }

    /// An instance of a random module generated before this one.
    fn instance(&mut self) {
        let count = self.generator.modules.len();
        let index = self.rng().below(count);
        let ports: Vec<(u32, DomainId, bool)> = self.generator.modules[index]
            .inputs
            .iter()
            .zip(&self.generator.clean_inputs[index])
            .map(|(port, &clean)| (port.width, port.domain, clean))
            .collect();
        let inputs = ports
            .into_iter()
            .map(|(width, domain, clean)| match clean {
                true => self.clean_operand_of(width, domain),
                false => self.operand_of(width, domain),
            })
            .collect();

        let id = InstanceId(self.instances.len() as u32);
        let outputs: Vec<(u32, DomainId)> = self.generator.modules[index]
            .outputs
            .iter()
            .map(|output| (output.width, output.domain))
            .collect();
        let outputs = outputs
            .into_iter()
            .enumerate()
            .map(|(port, (width, domain))| {
                let kind = NodeKind::InstanceOutput { instance: id, port };
                self.push(kind, width, Some(domain))
            })
            .collect();
        let (name, iteration) = match self.rng().chance(70) {
            true => self.name(),
            false => (None, Vec::new()),
        };
        self.instances.push(Instance {
            attributes: Vec::new(),
            module: ModuleId(index as u32),
            inputs,
            outputs,
            inouts: Vec::new(),
            name,
            pinned: false,
            model: false,
            span: Span::command_line(),
            iteration,
        });
    }

    /// The domains of the clocked memories: those with a write port, or
    /// with contents and a sync read port.
    fn clocked_memories(&self) -> Vec<DomainId> {
        let synced = |index: usize| {
            self.nodes.iter().any(|node| {
                matches!(
                    node.kind,
                    NodeKind::MemRead { memory, kind: ReadKind::Sync(_), .. }
                        if memory.0 as usize == index
                )
            })
        };
        (0..self.memories.len())
            .filter(|&index| {
                let memory = &self.memories[index];
                !memory.writes.is_empty() || !memory.init.is_empty() && synced(index)
            })
            .map(|index| self.memories[index].domain)
            .collect()
    }

    /// Generates the module's body, then its outputs, and returns it.
    fn module(mut self, name: &str, inputs: Vec<Port>) -> Module {
        for (index, port) in inputs.iter().enumerate() {
            self.push(NodeKind::Input(index), port.width, Some(port.domain));
        }

        // Registers read themselves until their `next` is chosen.
        let registers: Vec<NodeId> = (0..self.rng().below(5))
            .map(|_| {
                let domain = self.domain();
                let width = self.rng().width();
                let init = self.rng().chance(70).then(|| {
                    let bits = self.rng().bits(width);
                    self.constants.push(bits);
                    ConstId(self.constants.len() as u32 - 1)
                });
                let id = NodeId(self.nodes.len() as u32);
                let kind = NodeKind::Reg {
                    domain,
                    init,
                    next: id,
                    reset: None,
                };
                self.push(kind, width, Some(domain))
            })
            .collect();

        if self.rng().chance(30) {
            let domain = self.domain();
            let width = self.rng().width().min(40);
            let depth = 1 + self.rng().below(10) as u32;
            let words: Vec<Bits> = (0..self.rng().below(depth as usize + 1))
                .map(|_| self.rng().bits(width))
                .collect();
            let init = Contents::from_words(width, &words);
            let (name, iteration) = self.name();
            self.memories.push(Memory {
                attributes: Vec::new(),
                name: name.unwrap(),
                domain,
                width,
                depth,
                init,
                writes: Vec::new(),
                pinned: false,
                traced: false,
                span: Span::command_line(),
                iteration,
            });
        }

        let instances = match self.generator.modules.is_empty() {
            true => 0,
            false => self.rng().below(3),
        };
        let operations = 5 + self.rng().below(20);
        for step in 0..operations {
            if step < instances {
                self.instance();
            }
            self.operation();
        }

        for index in 0..self.memories.len() {
            let (domain, width, depth) = {
                let memory = &self.memories[index];
                (memory.domain, memory.width, memory.depth)
            };
            // Half the ports write part of a word.
            let writes = (0..self.rng().below(3))
                .map(|_| {
                    let (lo, part) = match self.rng().chance(50) {
                        true => {
                            let lo = self.rng().below(width as usize) as u32;
                            (lo, 1 + self.rng().below((width - lo) as usize) as u32)
                        }
                        false => (0, width),
                    };
                    WritePort {
                        address: self.clean_operand_of(address_width(depth), domain),
                        data: self.operand_of(part, domain),
                        enable: self.clean_operand_of(1, domain),
                        lo,
                        span: Span::command_line(),
                    }
                })
                .collect();
            self.memories[index].writes = writes;
        }

        // A register's `.next` is in its domain, or crosses from another one.
        for &register in &registers {
            let NodeKind::Reg { domain, init, .. } = self.nodes[register.0 as usize].kind else {
                unreachable!("a register");
            };
            let from = match self.rng().chance(15) {
                true => self.domain(),
                false => domain,
            };
            let width = self.width(register);
            let next = self.operand_of(width, from);
            self.nodes[register.0 as usize].kind = NodeKind::Reg {
                domain,
                init,
                next,
                reset: None,
            };
        }

        let outputs: Vec<Output> = (0..1 + self.rng().below(4))
            .map(|index| {
                let domain = self.domain();
                let node = self.operand(domain);
                Output {
                    attributes: Vec::new(),
                    name: Symbol::from(format!("y{index}").as_str()),
                    width: self.width(node),
                    signed: self.rng().chance(20),
                    domain: self.nodes[node.0 as usize].domain.unwrap_or(domain),
                    driver: Some(node),
                    reset: false,
                    passed: false,
                    layout: None,
                }
            })
            .collect();

        let mut needs = Vec::new();
        let clocked = self
            .nodes
            .iter()
            .filter_map(|node| match node.kind {
                NodeKind::Reg { domain, .. } => Some(domain),
                _ => None,
            })
            .chain(self.clocked_memories());
        for domain in clocked {
            needs.push(Clocking::new(domain, Signal::Clock));
            if self.generator.domains[domain.0 as usize].reset.is_some() {
                needs.push(Clocking::new(domain, Signal::Reset));
            }
        }
        for instance in &self.instances {
            let module = &self.generator.modules[instance.module.0 as usize];
            needs.extend(module.clock_ports());
        }
        needs.sort_unstable();
        needs.dedup();

        let wiring = schedule::Wiring {
            instances: &self.instances,
            sources: &[],
            driven: &[],
        };
        let generator = &self.generator;
        let graph =
            schedule::dependencies(&self.nodes, &wiring, &generator.modules, &generator.domains);
        let order = schedule::schedule(&graph.operands).expect("operations read earlier nodes");
        let (summary, reset_summary) = schedule::summarize(&self.nodes, &graph, &outputs);

        Module {
            attributes: Vec::new(),
            name: Symbol::from(name),
            declared: Symbol::from(name),
            written: Symbol::from(name),
            file: Symbol::from(""),
            kind: ModuleKind::Normal,
            inputs,
            outputs,
            inouts: Vec::new(),
            nodes: self.nodes,
            order,
            constants: self.constants,
            memories: self.memories,
            assertions: Vec::new(),
            instances: self.instances,
            summary,
            needs,
            sources: Vec::new(),
            driven: Vec::new(),
            inherited: Vec::new(),
            reset_summary,
        }
    }
}

impl Generator {
    fn new(seed: u64) -> Self {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let domains = (0..1 + rng.below(3))
            .map(|index| {
                let reset = rng.chance(75).then(|| Reset {
                    name: Symbol::from(format!("rst{index}").as_str()),
                    kind: match rng.chance(50) {
                        true => ResetKind::Sync,
                        false => ResetKind::Async,
                    },
                    polarity: match rng.chance(50) {
                        true => ResetPolarity::High,
                        false => ResetPolarity::Low,
                    },
                });
                Domain {
                    name: Symbol::from(format!("D{index}").as_str()),
                    clock: Symbol::from(format!("clk{index}").as_str()),
                    reset,
                    edge: match rng.chance(70) {
                        true => Edge::Rising,
                        false => Edge::Falling,
                    },
                    init: match rng.chance(70) {
                        true => Init::Defined,
                        false => Init::Unknown,
                    },
                    // Few periods, so edges of different domains coincide.
                    period_ps: *rng.pick(&[10, 20, 30, 40]),
                }
            })
            .collect();
        Self {
            rng,
            domains,
            modules: Vec::new(),
            clean_inputs: Vec::new(),
        }
    }

    /// Input ports for a module.
    fn inputs(&mut self) -> Vec<Port> {
        (0..1 + self.rng.below(4))
            .map(|index| Port {
                attributes: Vec::new(),
                name: Symbol::from(format!("a{index}").as_str()),
                width: self.rng.width(),
                signed: self.rng.chance(20),
                domain: DomainId(self.rng.below(self.domains.len()) as u32),
                limits: Vec::new(),
                layout: None,
            })
            .collect()
    }

    fn builder(&mut self, clean_inputs: Vec<bool>) -> Builder<'_> {
        Builder {
            generator: self,
            nodes: Vec::new(),
            constants: Vec::new(),
            memories: Vec::new(),
            instances: Vec::new(),
            values: Vec::new(),
            clean: Vec::new(),
            clean_inputs,
        }
    }
}

/// A random design: up to two modules, each instantiating those before
/// it, then a top module.
pub(crate) fn random_design(seed: u64) -> Design {
    let mut generator = Generator::new(seed);
    let submodules = generator.rng.below(3);
    for index in 0..=submodules {
        let inputs = generator.inputs();
        let top = index == submodules;
        let name = match top {
            true => "Top".to_string(),
            false => format!("M{index}"),
        };
        // The testbench drives the top's inputs with defined values.
        let clean: Vec<bool> = inputs
            .iter()
            .map(|_| top || generator.rng.chance(50))
            .collect();
        let module = generator.builder(clean.clone()).module(&name, inputs);
        generator.modules.push(module);
        generator.clean_inputs.push(clean);
    }
    Design {
        top: ModuleId(submodules as u32),
        modules: generator.modules,
        domains: generator.domains,
        reset_cycles: 1,
        enums: Vec::new(),
    }
}

/// The value of the environment variable `name`, a number, else `default`.
fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

#[test]
fn random_designs_are_well_formed() {
    for seed in 0..200 {
        let design = random_design(seed);
        let module = design.simulation().unwrap();
        let mut simulator = crate::sim::Simulator::new(&module);
        if let Some((_, domains)) = simulator.next_edge() {
            simulator.step(domains[0]).unwrap();
        }
        crate::verilog::emit_verilog(&design);
    }
}

/// `WIRE_DIFF_CASES` designs, 20 by default, from the seeds after
/// `WIRE_DIFF_SEED`, 0 by default.
#[test]
#[ignore = "needs Verilator 5"]
fn random_designs_match_verilator() {
    let cases = setting("WIRE_DIFF_CASES", 20);
    let first = setting("WIRE_DIFF_SEED", 0);
    let seeds: Vec<u64> = (first..first + cases).collect();
    let runs = parallel_map(seeds.clone(), |seed| {
        differential_run(random_design(seed), 40, seed)
    });
    for (seed, run) in seeds.into_iter().zip(runs) {
        if let Err(failure) = run {
            panic!("seed {seed} (WIRE_DIFF_SEED={seed} WIRE_DIFF_CASES=1):\n{failure}");
        }
    }
}
