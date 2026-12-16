use num_bigint::BigInt;

use crate::bits::Bits;
use crate::lexer::Symbol;
use crate::schedule;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EnumId(pub u32);

#[derive(Debug, Clone)]
pub struct Design {
    pub modules: Vec<Module>,
    pub domains: Vec<Domain>,
    pub top: ModuleId,
    /// The top module's `#[formal(reset_cycles)]`, 1 without it.
    pub reset_cycles: u64,
    /// The enums that node labels name.
    pub enums: Vec<Enum>,
}

/// An enum that node labels name, for the Verilog output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enum {
    /// Its item's path from the root package: `a::TxState`.
    pub item: Symbol,
    /// Its name as declared: `TxState`.
    pub name: Symbol,
    /// Its generic arguments as in its mangled name: `_8`, or empty.
    pub arguments: String,
    /// Each variant's name and tag, in declaration order.
    pub variants: Vec<(Symbol, Bits)>,
}

/// What a node is to an enum, or which part of a value it selects. No
/// backend's meaning depends on it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Label {
    /// A `Const` holding the tag of a variant.
    Variant { enumeration: EnumId, variant: u32 },
    /// A `Slice` selecting the tag of a value of the enum.
    Tag(EnumId),
    /// A `Slice` selecting a field of a struct or an element of a tuple,
    /// by the path to it from the value the `Slice` reads: names and
    /// indices joined with `_`, as in `inner_a` or `1_a`.
    Field(Symbol),
    /// A `Slice` selecting the element of an array at a constant index, by
    /// the path to it.
    Element(Symbol),
}

/// The fields of a port's struct or tuple type, for the Verilog output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The type as messages name it.
    pub ty: String,
    /// Every field that is no struct or tuple itself, from the top bits down.
    pub fields: Vec<LayoutField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutField {
    /// Its name, with the path to it inside nested fields: `in.a`.
    pub name: String,
    /// Its lowest bit in the port.
    pub lo: u32,
    pub width: u32,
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

    pub fn enumeration(&self, id: EnumId) -> &Enum {
        &self.enums[id.0 as usize]
    }

    /// The design as simulation sees it: each extern instance replaced by
    /// an instance of its model, or left out if its outputs are all clocks
    /// and resets. A model's `reset` outputs drive the resets the extern
    /// instance sourced with them. The other clocks and resets extern
    /// instances sourced become ports of every module that needs them, up
    /// to the top. Summaries are left as they are.
    pub fn simulation(&self) -> Result<Design, MissingModel> {
        let mut modules = self.modules.clone();
        // Instances take their names in the Verilog output, so that messages
        // and traces name them as the Verilog does. A model's instance takes
        // the name of the extern instance it stands for.
        let mut named = vec![false; modules.len()];
        let verilog = crate::verilog::signal_names(self);
        for (index, names) in verilog.iter().enumerate() {
            if let Some(names) = names {
                name_instances(&mut modules[index], &names.instances);
                named[index] = true;
            }
        }

        // Instances come before the modules that instantiate them.
        for index in 0..modules.len() {
            if modules[index].as_extern().is_some() {
                continue;
            }
            let module = &modules[index];
            let mut instances = Vec::new();
            // Each instance's new index, and its new port for each old output.
            let mut moved: Vec<Option<(InstanceId, Vec<usize>)>> = Vec::new();
            // The nodes added for the resets models drive.
            let mut added = Vec::new();
            let mut driven = module.driven.clone();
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
                let id = InstanceId(instances.len() as u32);
                for (port, output) in replaced.outputs.iter().enumerate() {
                    if output.reset {
                        let node = NodeId((module.nodes.len() + added.len()) as u32);
                        outputs[port] = node;
                        driven.push((output.domain, node));
                        added.push(Node {
                            kind: NodeKind::InstanceOutput { instance: id, port },
                            width: 1,
                            span: instance.span,
                            name: None,
                            generated: false,
                            pinned: false,
                            domain: Some(output.domain),
                            iteration: instance.iteration.clone(),
                            label: None,
                            attributes: Vec::new(),
                        });
                    }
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
                    model: true,
                    ..instance.clone()
                });
            }

            let mut needs = module.needs.clone();
            for instance in &instances {
                needs.extend(modules[instance.module.0 as usize].clock_ports());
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
            module.nodes.extend(added);
            module.instances = instances;
            module.needs = needs;
            module.sources.clear();
            module.inherited.clear();
            module.driven = driven;
        }

        let mut design = Design {
            modules,
            domains: self.domains.clone(),
            top: self.top,
            reset_cycles: self.reset_cycles,
            enums: self.enums.clone(),
        };
        // The instances inside models, which the Verilog output doesn't have,
        // as the simulated design's Verilog would name them.
        let simulated = crate::verilog::signal_names(&design);
        for (index, names) in simulated.iter().enumerate() {
            if let Some(names) = names
                && !named[index]
            {
                name_instances(&mut design.modules[index], &names.instances);
            }
        }
        Ok(design)
    }

    /// The design as one module without instances: every instance's
    /// nodes copied in, its ports replaced by wires. The design has no
    /// extern instances: see `simulation`. Also returns where each module
    /// instance's nodes are, the top module first, each instance before
    /// the instances inside it.
    pub fn flatten(&self) -> (Module, Vec<Placement>) {
        let top = self.top();
        let mut flat = Module {
            name: top.name.clone(),
            declared: top.declared.clone(),
            written: top.written.clone(),
            file: top.file.clone(),
            kind: ModuleKind::Normal,
            attributes: top.attributes.clone(),
            inputs: top.inputs.clone(),
            outputs: Vec::new(),
            inouts: top.inouts.clone(),
            nodes: Vec::new(),
            order: Vec::new(),
            constants: Vec::new(),
            memories: Vec::new(),
            assertions: Vec::new(),
            instances: Vec::new(),
            summary: top.summary.clone(),
            needs: top.needs.clone(),
            sources: Vec::new(),
            driven: Vec::new(),
            inherited: Vec::new(),
            reset_summary: top.reset_summary.clone(),
        };
        let mut placements = Vec::new();
        let at = Placement {
            module: self.top,
            base: 0,
            memories: 0,
            parent: None,
        };
        let base = self.inline(&mut flat, &mut placements, at, None, &[]);
        flat.outputs = top
            .outputs
            .iter()
            .map(|output| Output {
                driver: Some(NodeId(base + output.node().0)),
                ..output.clone()
            })
            .collect();
        // A reset the design drives is read from its driver.
        for node in &mut flat.nodes {
            if let NodeKind::Reset(domain) = node.kind
                && let Some(driver) = driver(&flat.driven, domain)
            {
                node.kind = NodeKind::Wire { driver };
            }
        }

        let wiring = schedule::Wiring {
            instances: &[],
            sources: &[],
            driven: &flat.driven,
        };
        let graph = schedule::dependencies(&flat.nodes, &wiring, &[], &self.domains);
        flat.order =
            schedule::schedule(&graph.operands).expect("each module was checked for loops");
        (flat, placements)
    }

    /// Appends the nodes of the module `placement` places to `flat`, then
    /// its instances' recursively, and returns the index of its first node.
    /// Records each placement in `placements`. `inputs` replace its `Input`
    /// nodes. The top has none and keeps its `Input` nodes. `instances`
    /// leads from the top to the module.
    fn inline(
        &self,
        flat: &mut Module,
        placements: &mut Vec<Placement>,
        placement: Placement,
        inputs: Option<&[NodeId]>,
        instances: &[(Option<Symbol>, Span)],
    ) -> u32 {
        let module = self.module(placement.module);
        let base = flat.nodes.len() as u32;
        let placed = placements.len();
        let memories = flat.memories.len() as u32;
        placements.push(Placement {
            base,
            memories,
            ..placement
        });
        let constants = flat.constants.len() as u32;
        flat.constants.extend(module.constants.iter().cloned());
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
                        ..*port
                    })
                    .collect(),
                ..memory.clone()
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
                NodeKind::Reg {
                    domain,
                    init,
                    next,
                    reset,
                } => NodeKind::Reg {
                    domain,
                    init: init.map(|init| ConstId(constants + init.0)),
                    next: at(next),
                    reset: reset.map(at),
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
            .enumerate()
            .map(|(index, instance)| {
                let submodule = self.module(instance.module);
                assert!(
                    submodule.as_extern().is_none(),
                    "a simulated design has no extern instances"
                );
                let inputs: Vec<NodeId> = instance.inputs.iter().map(|&input| at(input)).collect();
                let mut nested = instances.to_vec();
                nested.push((instance.name.clone(), instance.span));
                let child = Placement {
                    module: instance.module,
                    base: 0,
                    memories: 0,
                    parent: Some((placed, InstanceId(index as u32))),
                };
                self.inline(flat, placements, child, Some(&inputs), &nested)
            })
            .collect();

        for (index, node) in module.nodes.iter().enumerate() {
            if let NodeKind::InstanceOutput { instance, port } = node.kind {
                let submodule = self.module(module.instances[instance.0 as usize].module);
                let driver = NodeId(bases[instance.0 as usize] + submodule.outputs[port].node().0);
                flat.nodes[base as usize + index].kind = NodeKind::Wire { driver };
            }
        }
        // A reset passed up to a test keeps the driver found first, inside.
        for &(domain, node) in &module.driven {
            if driver(&flat.driven, domain).is_none() {
                flat.driven.push((domain, at(node)));
            }
        }

        base
    }
}

/// The node in `driven` that holds the level of `domain`'s reset.
pub fn driver(driven: &[(DomainId, NodeId)], domain: DomainId) -> Option<NodeId> {
    driven
        .iter()
        .find(|&&(other, _)| other == domain)
        .map(|&(_, node)| node)
}

/// Where a module instance's nodes are in a flattened design.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub module: ModuleId,
    /// The flattened index of its first node.
    pub base: u32,
    /// The flattened index of its first memory.
    pub memories: u32,
    /// The placement of the instantiating module, and the instance there,
    /// or `None` for the top module.
    pub parent: Option<(usize, InstanceId)>,
}

/// Gives each instance of `module` its name in `names`, pinned.
fn name_instances(module: &mut Module, names: &[String]) {
    for (instance, name) in module.instances.iter_mut().zip(names) {
        instance.name = Some(Symbol::from(crate::verilog::unescaped(name)));
        instance.pinned = true;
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
    /// Whether `name` is pinned by `#[name]`, so it is used exactly.
    pub pinned: bool,
    /// Whether it is a model standing for an extern instance, in a
    /// simulated design.
    pub model: bool,
    pub span: Span,
    /// The values of the enclosing `for` loops, outermost first.
    pub iteration: Vec<BigInt>,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub name: Symbol,
    /// Its item's name as declared, without generic arguments: `SyncPtr`.
    pub declared: Symbol,
    /// As messages name it: `UartTx::<8>`.
    pub written: Symbol,
    /// The file that declares it, as the Verilog output names it.
    pub file: Symbol,
    pub kind: ModuleKind,
    pub attributes: Vec<Attribute>,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Output>,
    /// Only the top module and extern modules have them.
    pub inouts: Vec<Inout>,
    pub nodes: Vec<Node>,
    pub order: Vec<NodeId>,
    pub constants: Vec<Bits>,
    pub memories: Vec<Memory>,
    pub assertions: Vec<Assertion>,
    pub instances: Vec<Instance>,
    /// For each output, the inputs it reads combinationally, ascending.
    pub summary: Vec<Vec<usize>>,
    /// The clocks and resets the module needs: the clocks of the domains
    /// its registers, clocked memories and assertions use, the resets its
    /// assertions and its registers with a reset value and no own reset
    /// read, and those its instances have ports for. Ascending.
    pub needs: Vec<Clocking>,
    /// The clocks and resets its extern instances drive.
    pub sources: Vec<Source>,
    /// The resets its instances' `reset` outputs drive, each with the
    /// `InstanceOutput` node that holds its level. In a flattened design,
    /// the node that drives it.
    pub driven: Vec<(DomainId, NodeId)>,
    /// The clocks, and the resets no `reset` output drives, that its
    /// instances source inside them and that it needs. Only a test module
    /// has them, and only before its extern instances are replaced.
    pub inherited: Vec<Clocking>,
    /// For each output, the domains whose async reset port reaches it
    /// combinationally, ascending.
    pub reset_summary: Vec<Vec<DomainId>>,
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

/// A Verilog attribute `#[verilog]` gives, `(* name = value *)`, which
/// only the Verilog output reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: Symbol,
    pub value: Option<Param>,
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
    pub attributes: Vec<Attribute>,
}

impl Module {
    /// The extern module this is, if it is one.
    pub fn as_extern(&self) -> Option<&Extern> {
        match &self.kind {
            ModuleKind::Extern(definition) => Some(definition),
            ModuleKind::Normal => None,
        }
    }

    /// The clocks and resets the module has ports for: those it needs and
    /// neither sources, drives nor inherits.
    pub fn clock_ports(&self) -> impl Iterator<Item = Clocking> + '_ {
        self.needs.iter().copied().filter(|&clocking| {
            !self
                .sources
                .iter()
                .any(|source| source.clocking == clocking)
                && !(clocking.signal == Signal::Reset && self.driver(clocking.domain).is_some())
                && !self.inherited.contains(&clocking)
        })
    }

    /// The node holding the level of `domain`'s reset, if the module's
    /// instances drive it.
    pub fn driver(&self, domain: DomainId) -> Option<NodeId> {
        driver(&self.driven, domain)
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
    pub init: Contents,
    pub writes: Vec<WritePort>,
    /// Whether `name` is pinned by `#[name]`, so it is used exactly.
    pub pinned: bool,
    /// Whether traces hold its words.
    pub traced: bool,
    pub attributes: Vec<Attribute>,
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

/// Words of one width, packed into one bit vector with word 0 in the low bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    /// The width of a word, at least 1.
    width: u32,
    bits: Bits,
}

impl Contents {
    /// `count` words of `width` zero bits.
    pub fn zeros(width: u32, count: u32) -> Self {
        Self {
            width,
            bits: Bits::zero(width * count),
        }
    }

    /// The words of `bits`, each `width` bits.
    pub fn from_bits(width: u32, bits: Bits) -> Self {
        assert!(bits.width().is_multiple_of(width), "a partial word");
        Self { width, bits }
    }

    /// `words`, each `width` bits.
    #[cfg(test)]
    pub fn from_words(width: u32, words: &[Bits]) -> Self {
        let mut contents = Self::zeros(width, words.len() as u32);
        for (index, word) in words.iter().enumerate() {
            contents.set(index as u32, word);
        }
        contents
    }

    pub fn len(&self) -> u32 {
        self.bits.width() / self.width
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Word `index`, if there is one.
    pub fn get(&self, index: u32) -> Option<Bits> {
        (index < self.len()).then(|| self.bits.slice(index * self.width, self.width))
    }

    pub fn iter(&self) -> impl Iterator<Item = Bits> + '_ {
        (0..self.len()).map(|index| self.bits.slice(index * self.width, self.width))
    }

    /// Sets word `index`, which must exist, to `word`.
    pub fn set(&mut self, index: u32, word: &Bits) {
        assert_eq!(word.width(), self.width, "word {index}");
        self.bits.set_slice(index * self.width, word);
    }

    /// The words as one bit vector, word 0 in the low bits.
    pub fn into_bits(self) -> Bits {
        self.bits
    }

    /// Keeps the first `count` words.
    pub fn truncate(&mut self, count: u32) {
        if count < self.len() {
            self.bits = self.bits.slice(0, count * self.width);
        }
    }
}

/// `_0`, `_1_2`, `_n1`: each enclosing loop's value, outermost first.
pub fn loop_suffix(iteration: &[BigInt]) -> String {
    iteration
        .iter()
        .map(|value| match value.sign() {
            num_bigint::Sign::Minus => format!("_n{}", value.magnitude()),
            _ => format!("_{value}"),
        })
        .collect()
}

/// The domains that `memories` use, with the span of a user of each: the
/// memory's own domain if it has a write port, and the domain of each sync
/// read of a memory with a write port or contents. `nodes` hold the reads.
/// A domain can be listed more than once.
pub fn memory_uses(nodes: &[Node], memories: &[&Memory]) -> Vec<(DomainId, Span)> {
    let clocked = |memory: &Memory| !memory.writes.is_empty() || !memory.init.is_empty();
    let writes = memories
        .iter()
        .filter(|memory| !memory.writes.is_empty())
        .map(|memory| (memory.domain, memory.span));
    let reads = nodes.iter().filter_map(|node| {
        let NodeKind::MemRead {
            memory,
            kind: ReadKind::Sync(_),
            ..
        } = node.kind
        else {
            return None;
        };
        let memory = memories[memory.0 as usize];
        if !clocked(memory) {
            return None;
        }
        Some(match node.domain {
            Some(domain) if domain != memory.domain => (domain, node.span),
            _ => (memory.domain, memory.span),
        })
    });
    writes.chain(reads).collect()
}

/// The address width of a memory `depth` words deep.
pub fn address_width(depth: u32) -> u32 {
    (u32::BITS - (depth - 1).leading_zeros()).max(1)
}

/// A write port. Its operands are read only at the clock edge.
#[derive(Debug, Clone, Copy)]
pub struct WritePort {
    pub address: NodeId,
    /// What it writes into bits `lo .. lo + width(data)` of the word.
    pub data: NodeId,
    pub enable: NodeId,
    /// The lowest bit of the word it writes.
    pub lo: u32,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadKind {
    /// Combinational.
    Async,
    /// Samples the address at the edge and holds the word until the next one.
    Sync(ReadDuringWrite),
}

/// What a sync read of an address written at the same edge returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// The fields of its type, if it is a struct or a tuple.
    pub layout: Option<Layout>,
    pub attributes: Vec<Attribute>,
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
    /// Whether it is a `reset @domain` output, whose driver holds the
    /// level of `domain`'s reset.
    pub reset: bool,
    /// Whether it is a `reset` output that passes a reset driven inside
    /// the module up to a test. Its driver is a `Reset` node.
    pub passed: bool,
    /// The fields of its type, if it is a struct or a tuple.
    pub layout: Option<Layout>,
    pub attributes: Vec<Attribute>,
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
    /// Whether `name` is pinned by `#[name]`, so it is used exactly.
    /// Pinned names are claimed before all others.
    pub pinned: bool,
    /// The domain of its value, or `None` for a value built only from constants.
    pub domain: Option<DomainId>,
    /// The values of the enclosing `for` loops, outermost first.
    pub iteration: Vec<BigInt>,
    /// What it is to an enum or which part it selects, which only names
    /// things in the Verilog output.
    pub label: Option<Label>,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShiftKind {
    Left,
    RightLogical,
    RightArithmetic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReduceOp {
    And,
    Or,
    Xor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    Input(usize),
    Const(ConstId),
    /// An undefined value: poison in simulation, `x` in Verilog.
    Poison,
    /// The level of the domain's reset signal.
    Reset(DomainId),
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
    /// The operand, as many times as fill the node's width, one after another.
    Repeat(NodeId),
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
        /// Its own reset, asserted while 1, which replaces its domain's.
        reset: Option<NodeId>,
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
            | NodeKind::Reset(_)
            | NodeKind::Reg { reset: None, .. }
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
            NodeKind::Reg {
                reset: Some(reset), ..
            } => [Some(reset), None, None],
            NodeKind::Not(operand)
            | NodeKind::Reduce(_, operand)
            | NodeKind::Repeat(operand)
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
            Self::Input(_)
            | Self::Const(_)
            | Self::Poison
            | Self::Reset(_)
            | Self::InstanceOutput { .. } => self,
            Self::Not(operand) => Self::Not(f(operand)),
            Self::Reduce(op, operand) => Self::Reduce(op, f(operand)),
            Self::Repeat(operand) => Self::Repeat(f(operand)),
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
            Self::Reg {
                domain,
                init,
                next,
                reset,
            } => Self::Reg {
                domain,
                init,
                next: f(next),
                reset: reset.map(&f),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
