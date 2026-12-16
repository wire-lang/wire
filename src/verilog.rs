use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;

use num_bigint::{BigInt, BigUint, Sign};

use crate::bits::Bits;
use crate::ir::{
    AssertionKind, Attribute, BinaryOp, Clocking, Contents, Design, Domain, DomainId, Edge, EnumId,
    Extern, Init, Label, Layout, Memory, Module, ModuleId, Node, NodeId, NodeKind, Param,
    ReadDuringWrite, ReadKind, ReduceOp, Reset, ResetKind, ResetPolarity, ShiftKind, Signal,
    loop_suffix,
};
use crate::lexer::Symbol;

/// The first line of every module's text. Other tools reject or warn about
/// a design in which only some modules have a time scale. The modules have
/// no delays, and a precision of 1 ns refines no design that has 1 ns or
/// finer.
pub const TIMESCALE: &str = "`timescale 1ns / 1ns";

/// One Verilog module per emitted module, with its name: each module the
/// top module reaches through instances, other than extern modules. A
/// module comes after every module it instantiates. Each text starts with
/// `TIMESCALE`.
///
/// Every memory's contents are in its module, as where the modules are
/// printed and there is no directory for memory files.
pub fn emit_verilog(design: &Design) -> Vec<(Symbol, String)> {
    emit(design, Form::Printed).modules
}

/// The files of the Verilog output, by name: `Name.v` for each module of
/// `emit_verilog`, and after them the memory files that the modules read.
pub fn emit_files(design: &Design) -> Vec<(String, String)> {
    let emitted = emit(design, Form::Files);
    let modules = emitted
        .modules
        .into_iter()
        .map(|(name, text)| (format!("{name}.v"), text));
    modules.chain(emitted.memory_files).collect()
}

/// Where memory contents go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Nowhere: the texts only give the names.
    Names,
    /// Into the modules.
    Printed,
    /// Into memory files where single assignments would be too many.
    Files,
}

/// What `emit` returns.
struct Emitted {
    modules: Vec<(Symbol, String)>,
    /// The memory files, by name.
    memory_files: Vec<(String, String)>,
    /// The names in each module, by module id.
    signals: Vec<Option<SignalNames>>,
}

/// The names of a module's nodes, instances and memories in its Verilog,
/// as identifiers: an escaped one is `\name ` with its terminating space.
pub struct SignalNames {
    pub nodes: Vec<String>,
    pub instances: Vec<String>,
    pub memories: Vec<String>,
    /// The tags of named values, which are named after their values.
    pub tags: Vec<NodeId>,
}

/// The names in the Verilog of each emitted module of `design`, by module
/// id, or `None` for a module that is not emitted.
pub fn signal_names(design: &Design) -> Vec<Option<SignalNames>> {
    emit(design, Form::Names).signals
}

/// The emitted modules, their memory files, and the names in each module.
/// Memory contents go where `form` says, and they name nothing.
fn emit(design: &Design, form: Form) -> Emitted {
    let mut emitted = vec![false; design.modules.len()];
    let mut stack = vec![design.top];
    while let Some(id) = stack.pop() {
        let module = design.module(id);
        if module.as_extern().is_none() && !std::mem::replace(&mut emitted[id.0 as usize], true) {
            stack.extend(module.instances.iter().map(|instance| instance.module));
        }
    }
    // The pinned names of each module's instances, which nothing inside the
    // module may take. A model's instance reserves nothing, as the extern
    // instance it stands for reserves nothing inside the model.
    let mut reserved: Vec<HashSet<String>> = vec![HashSet::new(); design.modules.len()];
    for module in &design.modules {
        for instance in module
            .instances
            .iter()
            .filter(|instance| instance.pinned && !instance.model)
        {
            let name = instance
                .name
                .as_ref()
                .expect("a pinned instance has a name");
            reserved[instance.module.0 as usize].insert(name.to_string());
        }
    }
    let flopped = reset_read_as_data(design, &emitted);
    let externs = extern_below(design);
    // The names each emitted module declares, which its instances avoid.
    let mut declared: Vec<HashSet<String>> = vec![HashSet::new(); design.modules.len()];
    let mut modules = Vec::new();
    let mut memory_files = Vec::new();
    let mut signals: Vec<Option<SignalNames>> = (0..design.modules.len()).map(|_| None).collect();
    for (index, module) in design.modules.iter().enumerate() {
        if let Some(definition) = module.as_extern() {
            declared[index] = extern_names(module, definition);
        } else if emitted[index] {
            let (text, names, signal, files) = emit_module(
                design,
                module,
                &declared,
                &reserved[index],
                &externs,
                &Waivers {
                    top: ModuleId(index as u32) == design.top,
                    resets: &flopped.resets,
                    flopped: &flopped.modules[index],
                },
                form,
            );
            memory_files.extend(files);
            declared[index] = names;
            signals[index] = Some(signal);
            modules.push((module.name.clone(), text));
        }
    }
    Emitted {
        modules,
        memory_files,
        signals,
    }
}

/// Whether each module is an extern module or instantiates one, at any depth.
fn extern_below(design: &Design) -> Vec<bool> {
    let mut externs: Vec<Option<bool>> = vec![None; design.modules.len()];
    for start in 0..design.modules.len() {
        // Depth first: a module is settled once every module it instantiates is.
        let mut stack = vec![(start, false)];
        while let Some((index, expanded)) = stack.pop() {
            if externs[index].is_some() {
                continue;
            }
            let module = &design.modules[index];
            let children = module
                .instances
                .iter()
                .map(|instance| instance.module.0 as usize);
            if module.as_extern().is_some() {
                externs[index] = Some(true);
            } else if expanded {
                let mut below = children;
                externs[index] = Some(below.any(|child| externs[child] == Some(true)));
            } else {
                stack.push((index, true));
                stack.extend(children.map(|child| (child, false)));
            }
        }
    }
    externs
        .into_iter()
        .map(|extern_| extern_ == Some(true))
        .collect()
}

/// The names an extern module declares: its ports, by external name.
fn extern_names(module: &Module, definition: &Extern) -> HashSet<String> {
    module
        .inputs
        .iter()
        .map(|port| port.name.to_string())
        .chain(module.outputs.iter().map(|output| output.name.to_string()))
        .chain(module.inouts.iter().map(|inout| inout.name.to_string()))
        .chain(definition.clocks.iter().map(|clock| clock.name.to_string()))
        .collect()
}

/// Whether one of `module`'s outputs passes `domain`'s reset up to a test.
fn passes(module: &Module, domain: DomainId) -> bool {
    module
        .outputs
        .iter()
        .any(|output| output.passed && output.domain == domain)
}

/// The name of a domain's clock or reset.
fn clocking_name(design: &Design, clocking: Clocking) -> &Symbol {
    let domain = design.domain(clocking.domain);
    match clocking.signal {
        Signal::Clock => &domain.clock,
        Signal::Reset => &domain.reset.as_ref().expect("a domain with a reset").name,
    }
}

/// The domains whose clock `module` needs, ascending.
fn clocked(module: &Module) -> impl Iterator<Item = DomainId> + '_ {
    module
        .needs
        .iter()
        .filter(|clocking| clocking.signal == Signal::Clock)
        .map(|clocking| clocking.domain)
}

/// What decides the waivers of one module.
struct Waivers<'w> {
    /// Whether the module is the design's top.
    top: bool,
    /// The domains whose reset Verilator reports as `SYNCASYNCNET`.
    resets: &'w HashSet<DomainId>,
    flopped: &'w Flopped,
}

/// The declarations of one module that Verilator reports as `SYNCASYNCNET`.
#[derive(Default)]
struct Flopped {
    /// Nodes, each by the node whose name is declared.
    nodes: HashSet<NodeId>,
    inputs: HashSet<usize>,
    outputs: HashSet<usize>,
    /// The values Verilator would report if they did not print inside their
    /// readers. One that a long line puts on a wire of its own is reported.
    nested: HashSet<NodeId>,
}

/// The declarations of a design that Verilator reports as `SYNCASYNCNET`.
struct FloppedDesign {
    resets: HashSet<DomainId>,
    /// By module.
    modules: Vec<Flopped>,
}

/// The declarations of the signals of `design` that both assert an async
/// reset and are read at a clock edge, by an emitted register, memory port
/// or assertion, directly or through combinational logic and instance
/// ports. `emitted` marks the emitted modules.
///
/// The asserting side follows each bit through what passes it on unchanged,
/// as Verilator does: wires, ports, slices, concatenations, replications,
/// extensions and reversals. An extern
/// instance's inputs count as read at an edge, since its blocks are not
/// visible, and its async reset inputs as asserting. Verilator reports the
/// signal at the last declared value that way.
fn reset_read_as_data(design: &Design, emitted: &[bool]) -> FloppedDesign {
    let printings: Vec<Option<Declared>> = design
        .modules
        .iter()
        .zip(emitted)
        .map(|(module, &emitted)| emitted.then(|| Declared::new(design, module)))
        .collect();
    // One value per domain's reset, then each placed module's nodes.
    let domains = design.domains.len();
    let mut graph = ResetGraph {
        passes: vec![Vec::new(); domains],
        reads: vec![Vec::new(); domains],
        owners: vec![None; domains],
        asserting: Vec::new(),
        sampled: Vec::new(),
    };
    graph.place(design, &printings, design.top, None);

    let mut sampled = vec![false; graph.reads.len()];
    let mut stack = graph.sampled.clone();
    while let Some(value) = stack.pop() {
        if !std::mem::replace(&mut sampled[value], true) {
            stack.extend(&graph.reads[value]);
        }
    }

    let mut flopped = FloppedDesign {
        resets: HashSet::new(),
        modules: design.modules.iter().map(|_| Flopped::default()).collect(),
    };
    for &seed in &graph.asserting {
        // The values that hold the bit, from the reset back to its origin.
        let mut way = vec![seed];
        let mut seen = HashSet::from([(seed, 0)]);
        let (mut value, mut bit) = (seed, 0);
        while let Some(next) = graph.passes[value]
            .iter()
            .find_map(|&(operand, passed)| Some((operand, passed.bit(bit)?)))
            && seen.insert(next)
        {
            (value, bit) = next;
            way.push(value);
        }
        if !way.iter().any(|&value| sampled[value]) {
            continue;
        }
        // Verilator reports the origin if it is declared. If the origin
        // prints inside a wider value, it reports the first value after it
        // that is the bit alone, since it looks no wider value up.
        for (position, &value) in way.iter().rev().enumerate() {
            let Some((id, node)) = graph.owners[value] else {
                flopped.resets.insert(DomainId(value as u32));
                break;
            };
            let declared = printings[id.0 as usize]
                .as_ref()
                .expect("a placed module is emitted");
            let alone = position == 0 || design.module(id).node(node).width == 1;
            let module = &mut flopped.modules[id.0 as usize];
            match declared.declaration(design, design.module(id), node) {
                Declaration::Nested => {
                    module.nested.insert(node);
                    continue;
                }
                Declaration::None => continue,
                _ if !alone => continue,
                Declaration::Node(node) => module.nodes.insert(node),
                Declaration::Input(port) => module.inputs.insert(port),
                Declaration::Output(port) => module.outputs.insert(port),
            };
            break;
        }
    }
    flopped
}

/// Where a value is declared.
enum Declaration {
    /// On a line of its own, under the name of this node.
    Node(NodeId),
    /// As an input port.
    Input(usize),
    /// As the output port that takes it.
    Output(usize),
    /// Nowhere: it prints inside its reader.
    Nested,
    /// Nowhere: it prints as a literal or as another signal's name.
    None,
}

/// How a module's nodes print, and which of them are declared.
struct Declared {
    printing: Printing,
    literals: Vec<Option<String>>,
    nested: Vec<bool>,
    /// For each node, the first output it drives.
    drives: HashMap<NodeId, usize>,
}

impl Declared {
    fn new(design: &Design, module: &Module) -> Self {
        let literals = literals(module);
        let printing = Printing::new(design, module, &literals);
        let nested = nesting(design, module, &literals, &printing).nested;
        let mut drives = HashMap::new();
        for (index, output) in module.outputs.iter().enumerate() {
            drives
                .entry(printing.canon[output.node().0 as usize])
                .or_insert(index);
        }
        Self {
            printing,
            literals,
            nested,
            drives,
        }
    }

    /// Where `id`, a node that prints as itself, is declared.
    fn declaration(&self, design: &Design, module: &Module, id: NodeId) -> Declaration {
        let index = id.0 as usize;
        let printing = &self.printing;
        if self.literals[index].is_some() || !printing.live[index] {
            return Declaration::None;
        }
        match module.node(id).kind {
            NodeKind::Input(port) => Declaration::Input(port),
            NodeKind::Reset(_) => Declaration::None,
            NodeKind::MemRead {
                kind: ReadKind::Sync(ReadDuringWrite::New),
                ..
            } => Declaration::None,
            NodeKind::InstanceOutput { instance, port } => {
                let submodule = module.instances[instance.0 as usize].module;
                match design.module(submodule).outputs[port].reset {
                    true => Declaration::None,
                    false => Declaration::Node(id),
                }
            }
            _ if let Some(&output) = printing.assigned[index].as_ref() => {
                Declaration::Output(output)
            }
            _ if self.nested[index] => match self.drives.get(&id) {
                Some(&output) => Declaration::Output(output),
                None => Declaration::Nested,
            },
            _ => Declaration::Node(printing.shown(id)),
        }
    }
}

/// Which bit of an operand a bit of a value is, where the value passes the
/// operand's bits on unchanged.
#[derive(Debug, Clone, Copy)]
enum Passed {
    /// The same bit.
    Same,
    /// The bit this many above: a slice.
    Above(u32),
    /// The operand is bits `lo .. lo + width` of the value: an operand of a
    /// concatenation, or the value an extension extends.
    Part { lo: u32, width: u32 },
    /// The operand, this wide, is repeated.
    Copies(u32),
    /// Every bit above the operand, this wide, is its top bit.
    Sign(u32),
    /// The value is the operand, this wide, in the opposite order.
    Mirrored(u32),
}

impl Passed {
    /// The operand's bit that `bit` of the value is, if it is one of them.
    fn bit(self, bit: u32) -> Option<u32> {
        match self {
            Self::Same => Some(bit),
            Self::Above(lo) => Some(bit + lo),
            Self::Part { lo, width } => bit.checked_sub(lo).filter(|&bit| bit < width),
            Self::Copies(width) => Some(bit % width),
            Self::Sign(width) => (bit >= width).then_some(width - 1),
            Self::Mirrored(width) => Some(width - 1 - bit),
        }
    }
}

/// The values of a design with its instances placed, as `reset_read_as_data`
/// sees them. Value `d` for `d` below the domain count is domain `d`'s reset.
/// A module placed at `base` has value `base + i` for its node `i`. Edges
/// lead to the node each operand prints as, so a node that prints as
/// another is never reached.
struct ResetGraph {
    /// The values whose bits each value passes on unchanged, and which bits.
    passes: Vec<Vec<(usize, Passed)>>,
    /// What each value reads combinationally.
    reads: Vec<Vec<usize>>,
    /// The module and node of each value that is a node.
    owners: Vec<Option<(ModuleId, NodeId)>>,
    /// The values that assert an async reset, each one bit wide.
    asserting: Vec<usize>,
    /// The values read at a clock edge.
    sampled: Vec<usize>,
}

impl ResetGraph {
    /// Places the module `id`, whose `Input` nodes take `inputs`, and its
    /// instances. Returns its base.
    fn place(
        &mut self,
        design: &Design,
        printings: &[Option<Declared>],
        id: ModuleId,
        inputs: Option<&[usize]>,
    ) -> usize {
        let async_reset = |domain: DomainId| {
            design
                .domain(domain)
                .reset
                .as_ref()
                .is_some_and(|reset| reset.kind == ResetKind::Async)
        };
        let module = design.module(id);
        let printing = &printings[id.0 as usize]
            .as_ref()
            .expect("an instantiated module is emitted")
            .printing;
        let base = self.passes.len();
        self.passes.resize(base + module.nodes.len(), Vec::new());
        self.reads.resize(base + module.nodes.len(), Vec::new());
        self.owners
            .extend((0..module.nodes.len() as u32).map(|node| Some((id, NodeId(node)))));
        let at = |node: NodeId| base + printing.canon[node.0 as usize].0 as usize;

        for (index, node) in module.nodes.iter().enumerate() {
            let value = base + index;
            match node.kind {
                NodeKind::Input(port) => {
                    if let Some(inputs) = inputs {
                        self.passes[value].push((inputs[port], Passed::Same));
                        self.reads[value].push(inputs[port]);
                    }
                }
                NodeKind::Reg {
                    domain,
                    init,
                    reset,
                    ..
                } => {
                    if printing.emitted(NodeId(index as u32)) {
                        match own_reset(module, reset) {
                            OwnReset::Node(reset) => self.asserting.push(at(reset)),
                            OwnReset::None if init.is_some() && async_reset(domain) => {
                                self.asserting.push(domain.0 as usize);
                            }
                            _ => {}
                        }
                    }
                }
                NodeKind::InstanceOutput { .. } => {}
                NodeKind::Reset(domain) => {
                    self.passes[value].push((domain.0 as usize, Passed::Same));
                    self.reads[value].push(domain.0 as usize);
                }
                kind => {
                    let width = |operand: NodeId| module.node(operand).width;
                    let passed = match kind {
                        NodeKind::Wire { driver } => vec![(driver, Passed::Same)],
                        NodeKind::Slice { value, lo } => vec![(value, Passed::Above(lo))],
                        NodeKind::Concat { high, low } => {
                            let (lo, high_width) = (width(low), width(high));
                            vec![
                                (low, Passed::Part { lo: 0, width: lo }),
                                (
                                    high,
                                    Passed::Part {
                                        lo,
                                        width: high_width,
                                    },
                                ),
                            ]
                        }
                        NodeKind::Repeat(operand) => {
                            vec![(operand, Passed::Copies(width(operand)))]
                        }
                        NodeKind::Reverse(operand) => vec![(operand, Passed::Mirrored(node.width))],
                        NodeKind::Extend {
                            value: operand,
                            signed,
                        } => {
                            let width = width(operand);
                            let mut passed = vec![(operand, Passed::Part { lo: 0, width })];
                            if signed {
                                passed.push((operand, Passed::Sign(width)));
                            }
                            passed
                        }
                        _ => Vec::new(),
                    };
                    let passed = passed.into_iter();
                    self.passes[value]
                        .extend(passed.map(|(operand, passed)| (at(operand), passed)));

                    let operands = printing.operands(module, NodeId(index as u32));
                    self.reads[value].extend(operands.into_iter().map(at));
                }
            }
        }

        let edges = edge_operands(
            module,
            |node| printing.emitted(node),
            |memory| printing.memories[memory],
        );
        self.sampled.extend(edges.into_iter().map(at));
        for assertion in &module.assertions {
            if async_reset(assertion.domain) {
                self.sampled.push(assertion.domain.0 as usize);
            }
        }
        for &(domain, node) in &module.driven {
            self.passes[domain.0 as usize].push((at(node), Passed::Same));
            self.reads[domain.0 as usize].push(at(node));
        }

        for instance in &module.instances {
            let submodule = design.module(instance.module);
            let connected: Vec<usize> = instance.inputs.iter().map(|&input| at(input)).collect();
            if let Some(definition) = submodule.as_extern() {
                self.sampled.extend(connected);
                for port in &definition.clocks {
                    if !port.output
                        && port.clocking.signal == Signal::Reset
                        && async_reset(port.clocking.domain)
                    {
                        self.asserting.push(port.clocking.domain.0 as usize);
                    }
                }
                continue;
            }
            let child = self.place(design, printings, instance.module, Some(&connected));
            let child_printing = &printings[instance.module.0 as usize]
                .as_ref()
                .expect("an instantiated module is emitted")
                .printing;
            for &output in &instance.outputs {
                let NodeKind::InstanceOutput { port, .. } = module.node(output).kind else {
                    unreachable!("an instance output is an `InstanceOutput` node");
                };
                let driver = submodule.outputs[port].node();
                let driver = child + child_printing.canon[driver.0 as usize].0 as usize;
                self.passes[base + output.0 as usize].push((driver, Passed::Same));
                self.reads[base + output.0 as usize].push(driver);
            }
        }
        base
    }
}

/// The text of `module`, every name it declares, the names of its nodes
/// and instances, and its memory files. `declarations` holds the names of the modules
/// before it in the design, and `reserved` the pinned names of the
/// module's instances, which no name inside it takes.
fn emit_module(
    design: &Design,
    module: &Module,
    declarations: &[HashSet<String>],
    reserved: &HashSet<String>,
    externs: &[bool],
    waivers: &Waivers,
    form: Form,
) -> (String, HashSet<String>, SignalNames, Vec<(String, String)>) {
    let mut out = String::new();
    let mut memory_files = Vec::new();

    let mut taken: HashSet<String> = module
        .inputs
        .iter()
        .map(|port| port.name.to_string())
        .chain(module.outputs.iter().map(|output| output.name.to_string()))
        .chain(module.inouts.iter().map(|inout| inout.name.to_string()))
        .chain(reserved.iter().cloned())
        .collect();

    // The clocks and resets it needs are ports, or wires for those it sources.
    for &clocking in &module.needs {
        taken.insert(clocking_name(design, clocking).to_string());
    }

    let inside = |index: usize| &declarations[module.instances[index].module.0 as usize];
    let (mut names, instance_names, memory_names) = node_names(design, module, &mut taken, &inside);

    // Constants and poison print in place, except where a select needs a
    // name. Aliases print as their drivers, and named wires and outputs take
    // the temporaries that feed them.
    let mut literals = literals(module);
    let printing = Printing::new(design, module, &literals);
    let bases = select_bases(module, &literals, &printing);
    // What only assertions read goes inside `ifndef SYNTHESIS` with them.
    let region = region(design, module, &printing, externs);

    // Each sync read is named after its memory, and so is the register
    // holding the address of each one with `new`.
    let registered = sync_read_names(module, &printing, &memory_names, &mut names, &mut taken);

    // The loop variables of each memory's contents are named after it.
    let loop_variables = loop_variables(module, &printing, &memory_names, &mut taken);

    // The variants of enums print as `localparam`s, and the tags of named
    // values and the tests of variants on them are named after them.
    let enums = enum_names(
        design,
        module,
        &printing,
        &region,
        &mut literals,
        &mut names,
        &mut taken,
    );
    let (read, unused) = reads(module, &literals, &printing, None);
    // A declaration outside the region is waived by what reads it outside,
    // since `SYNTHESIS` removes the region.
    let (_, unused_outside) = reads(module, &literals, &printing, Some(&region));
    let waived = |id: NodeId, inside: bool| match inside {
        true => unused[id.0 as usize],
        false => unused_outside[id.0 as usize],
    };

    // The wires at the ports of instances, claimed by instance and then by
    // port, inputs first: the conversion wire of each signed input, keyed by
    // instance and port, and the wire of each read output, which for a
    // signed one is the signed wire, keyed by its node, with an unsigned
    // conversion. An unread output is not connected, so it has none.
    let mut signed_inputs: HashMap<(usize, usize), String> = HashMap::new();
    let mut signed_outputs: HashMap<NodeId, String> = HashMap::new();
    for (index, instance) in module.instances.iter().enumerate() {
        let submodule = design.module(instance.module);
        let instance_name = unescaped(&instance_names[index]);
        for (port, input) in submodule.inputs.iter().enumerate() {
            if input.signed {
                let wire = generated(&mut taken, format!("{instance_name}_{}", input.name));
                signed_inputs.insert((index, port), wire);
            }
        }
        for (port, &id) in submodule.outputs.iter().zip(&instance.outputs) {
            if !read[id.0 as usize] {
                continue;
            }
            let wire = generated(&mut taken, format!("{instance_name}_{}", port.name));
            if port.signed {
                let unsigned = format!("{instance_name}_{}_u", port.name);
                names[id.0 as usize] = Some(generated(&mut taken, unsigned));
                signed_outputs.insert(id, wire);
            } else {
                names[id.0 as usize] = Some(wire);
            }
        }
    }

    // The conversion of each signed input port that something reads.
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Input(port) = node.kind
            && module.inputs[port].signed
            && printing.emitted(NodeId(index as u32))
        {
            let unsigned = format!("{}_u", module.inputs[port].name);
            names[index] = Some(generated(&mut taken, unsigned));
        }
    }

    // An own reset without a name is named after the first register it
    // resets, unless an output takes it.
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Reg { reset, .. } = node.kind
            && printing.emitted(NodeId(index as u32))
            && let OwnReset::Node(reset) = own_reset(module, reset)
            && let Some(register) = names[index].clone()
        {
            let shown = printing.shown(reset).0 as usize;
            if names[shown].is_none()
                && literals[shown].is_none()
                && printing.assigned[shown].is_none()
            {
                let reset = format!("{}_reset", unescaped(&register));
                names[shown] = Some(generated(&mut taken, reset));
            }
        }
    }

    let flags = cover_flags(module, &mut taken);

    // A signed input is read whole by its conversion wire. Only readers
    // outside the region count.
    let mut unread_inputs = vec![false; module.inputs.len()];
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Input(port) = node.kind {
            unread_inputs[port] = match module.inputs[port].signed {
                true => !printing.emitted(NodeId(index as u32)) || region.nodes[index],
                false => unused_outside[index],
            };
        }
    }

    // Outside the region, a domain's clock is read by its emitted registers,
    // the emitted memories it writes or reads and the instances with a port
    // for it. Its reset is read by the emitted registers it loads, the
    // emitted nodes that read it as a value and the instances with a port
    // for it.
    let clocking_read = |clocking: Clocking| {
        let id = clocking.domain;
        let registers = module.nodes.iter().enumerate().any(|(index, node)| {
            printing.emitted(NodeId(index as u32))
                && !region.nodes[index]
                && match node.kind {
                    NodeKind::Reg {
                        domain,
                        init,
                        reset,
                        ..
                    } if domain == id => match clocking.signal {
                        Signal::Clock => true,
                        Signal::Reset => init.is_some() && reset.is_none(),
                    },
                    NodeKind::Reset(domain) => domain == id && clocking.signal == Signal::Reset,
                    NodeKind::MemRead {
                        memory,
                        kind: ReadKind::Sync(_),
                        ..
                    } => {
                        let memory = module.memory(memory);
                        clocking.signal == Signal::Clock && memory.domain == id && declared(memory)
                    }
                    _ => false,
                }
        });
        let writes = clocking.signal == Signal::Clock
            && module.memories.iter().enumerate().any(|(index, memory)| {
                printing.memories[index]
                    && !region.memories[index]
                    && memory.domain == id
                    && !memory.writes.is_empty()
            });
        let instances = module
            .instances
            .iter()
            .enumerate()
            .any(|(index, instance)| {
                !region.instances[index]
                    && design
                        .module(instance.module)
                        .clock_ports()
                        .any(|port| port == clocking)
            });
        registers || writes || instances
    };
    let unread = |clocking: Clocking| !clocking_read(clocking);

    // Each port's declaration, whether nothing reads it, whether it is an
    // async reset that is also read at a clock edge, and its name.
    let flopped = waivers.flopped;
    let flopped_reset = |clocking: Clocking| {
        clocking.signal == Signal::Reset && waivers.resets.contains(&clocking.domain)
    };
    let mut ports: Vec<(String, bool, bool, &Symbol, Option<&Layout>)> = Vec::new();

    for clocking in module.clock_ports() {
        let name = clocking_name(design, clocking);
        let declaration = format!("input wire {}", ident(name));
        let flopped = waivers.top && flopped_reset(clocking);
        ports.push((declaration, unread(clocking), flopped, name, None));
    }

    for (index, (port, &unread)) in module.inputs.iter().zip(&unread_inputs).enumerate() {
        let declaration = format!(
            "{}input wire {}{}{}",
            attribute_prefix(&port.attributes),
            signedness(port.signed),
            range(port.width),
            ident(&port.name)
        );
        ports.push((
            declaration,
            unread,
            flopped.inputs.contains(&index),
            &port.name,
            port.layout.as_ref(),
        ));
    }

    for (index, output) in module.outputs.iter().enumerate() {
        let declaration = format!(
            "{}output wire {}{}{}",
            attribute_prefix(&output.attributes),
            signedness(output.signed),
            range(output.width),
            ident(&output.name)
        );
        ports.push((
            declaration,
            false,
            flopped.outputs.contains(&index),
            &output.name,
            output.layout.as_ref(),
        ));
    }

    for inout in &module.inouts {
        let declaration = format!(
            "{}inout wire {}{}",
            attribute_prefix(&inout.attributes),
            range(inout.width),
            ident(&inout.name)
        );
        ports.push((declaration, false, false, &inout.name, None));
    }

    match module.file.as_str().is_empty() {
        true => writeln!(out, "// {}", module.written).unwrap(),
        false => writeln!(out, "// {}  ({})", module.written, module.file).unwrap(),
    }
    writeln!(out, "{TIMESCALE}").unwrap();
    writeln!(
        out,
        "{}module {} (",
        attribute_prefix(&module.attributes),
        ident(&module.name).trim_end()
    )
    .unwrap();

    for (index, (port, unread, flopped, name, layout)) in ports.iter().enumerate() {
        // The fields of a struct or tuple port, which the vector hides.
        if let Some(layout) = layout {
            writeln!(out, "    // {name}: {}", layout.ty).unwrap();
            for field in &layout.fields {
                let bits = match field.width {
                    1 => format!("[{}]", field.lo),
                    width => format!("[{}:{}]", field.lo + width - 1, field.lo),
                };
                writeln!(out, "    //   {bits} {}", field.name).unwrap();
            }
        }

        // An escaped name's terminating space is redundant before a line break.
        let line = if index + 1 == ports.len() {
            port.trim_end().to_string()
        } else {
            format!("{port},")
        };
        // Verilator reserves these names in the C++ model of a top module.
        let reserved = waivers.top && VERILATOR_RESERVED.binary_search(&name.as_str()).is_ok();
        if reserved {
            writeln!(out, "    /* verilator lint_off SYMRSVDWORD */").unwrap();
        }
        declare_flopped(&mut out, *flopped, *unread, &line);
        if reserved {
            writeln!(out, "    /* verilator lint_on SYMRSVDWORD */").unwrap();
        }
    }
    writeln!(out, ");").unwrap();

    // Verilator reports a replication of more copies once it proves the
    // operand constant, which it may do from another module.
    let replicating = module.nodes.iter().enumerate().any(|(index, node)| {
        printing.live[index]
            && replicated(module, node).is_some_and(|copies| copies > REPLICATION_LIMIT)
    });
    if replicating {
        writeln!(out, "    /* verilator lint_off WIDTHCONCAT */").unwrap();
    }

    for localparam in &enums.localparams {
        writeln!(out, "    {localparam}").unwrap();
    }

    // The clocks and resets the module sources, drives or inherits, and
    // needs. A reset an output passes up is that output.
    for &clocking in &module.needs {
        let driven = clocking.signal == Signal::Reset && module.driver(clocking.domain).is_some();
        let passed = clocking.signal == Signal::Reset && passes(module, clocking.domain);
        if !passed
            && (driven
                || module.inherited.contains(&clocking)
                || module
                    .sources
                    .iter()
                    .any(|source| source.clocking == clocking))
        {
            let declaration = format!("wire {};", ident(clocking_name(design, clocking)));
            let flopped = flopped_reset(clocking);
            declare_flopped(&mut out, flopped, unread(clocking), &declaration);
        }
    }

    // The region starts with its `localparam`s, memories and registers.
    let mut region_head = String::new();
    for localparam in &enums.region_localparams {
        writeln!(region_head, "    {localparam}").unwrap();
    }

    let file_names = memory_file_names(&memory_names);
    for (index, memory) in module.memories.iter().enumerate() {
        if !printing.memories[index] {
            continue;
        }
        let out = match region.memories[index] {
            true => &mut region_head,
            false => &mut out,
        };
        let memory_name = memory_names[index].as_str();
        let declaration = format!(
            "{}reg {}{memory_name} [0:{}];",
            attribute_prefix(&memory.attributes),
            range(memory.width),
            memory.depth - 1
        );
        // Only a memory with attributes is emitted without a read. Outside
        // the region, only reads outside it count.
        let read = module.nodes.iter().enumerate().any(|(node, read)| {
            matches!(read.kind, NodeKind::MemRead { memory, .. } if memory.0 as usize == index)
                && printing.emitted(NodeId(node as u32))
                && (region.memories[index] || !region.nodes[node])
        });
        declare_flopped(out, false, !read, &declaration);
        if form == Form::Names || memory.init.is_empty() {
            continue;
        }

        if form == Form::Files && in_file(&memory.init) {
            let file = format!("{}.{}.mem", module.name, file_names[index]);
            let last = memory.init.len() - 1;
            writeln!(
                out,
                "    initial $readmemh(\"{file}\", {memory_name}, 0, {last});"
            )
            .unwrap();
            memory_files.push((file, memory_file(&memory.init)));
        } else {
            let variables = &loop_variables[index];
            for variable in variables {
                writeln!(out, "    integer {variable};").unwrap();
            }
            writeln!(out, "    initial begin").unwrap();
            let word = |address: u32| constant_literal(&memory.init.get(address).unwrap());
            fills(&memory.init, &mut |fill| match fill {
                Fill::Word(address) => {
                    writeln!(out, "        {memory_name}[{address}] = {};", word(address)).unwrap();
                }
                Fill::Nest(nest) => {
                    nest.print(out, memory_name, variables, &word(nest.start));
                }
            });
            writeln!(out, "    end").unwrap();
        }
    }

    let mut nesting = nesting(design, module, &literals, &printing);
    for tag in &enums.tags {
        nesting.nested[tag.0 as usize] = false;
    }

    // The fields and elements of named values are named after them, and
    // each such field is a `wire`.
    let parts = part_names(module, &printing, &names);
    for (index, part) in parts.iter().enumerate() {
        if matches!(part, Some((_, true))) {
            nesting.nested[index] = false;
        }
    }

    // Each instance as it prints, with the conversion wires of its signed
    // inputs, what its connections name and the instance outputs they read.
    let print_instances = |printer: &Printer| -> Vec<PrintedInstance> {
        let mut printed = Vec::new();
        for (index, instance) in module.instances.iter().enumerate() {
            let submodule = design.module(instance.module);
            let mut connections = Vec::new();
            let mut unconnected = false;

            match submodule.as_extern() {
                Some(definition) => {
                    for clock in &definition.clocks {
                        let net = match clock.output && !module.needs.contains(&clock.clocking) {
                            true => {
                                unconnected = true;
                                String::new()
                            }
                            false => ident(clocking_name(design, clock.clocking)).into_owned(),
                        };
                        connections.push(format!(".{}({net})", ident(&clock.name)));
                    }
                }
                None => {
                    for clocking in submodule.clock_ports() {
                        let name = ident(clocking_name(design, clocking));
                        connections.push(format!(".{name}({name})"));
                    }
                }
            }

            // A connection is a name or a literal. The conversion at a signed
            // input is a wire, which takes an expression.
            let mut conversions = String::new();
            let mut names = Vec::new();
            for (port, (input, &value)) in submodule.inputs.iter().zip(&instance.inputs).enumerate()
            {
                names_read(module, &literals, &printing, printer, value, &mut names);
                let net = match signed_inputs.get(&(index, port)) {
                    Some(signed) => {
                        let conversion = format!(
                            "wire signed {}{} = $signed({});",
                            range(input.width),
                            signed.trim_end(),
                            printer.value(value).text
                        );
                        writeln!(conversions, "    {}", printer.fit(4, conversion)).unwrap();
                        signed.as_str()
                    }
                    None => printer.text(value),
                };
                connections.push(format!(".{}({net})", ident(&input.name)));
            }

            for (port, &node) in submodule.outputs.iter().zip(&instance.outputs) {
                let reset = Clocking::new(port.domain, Signal::Reset);
                let net = if port.reset && module.needs.contains(&reset) {
                    ident(clocking_name(design, reset))
                } else if !port.reset && read[node.0 as usize] {
                    let name = signed_outputs.get(&node).map(String::as_str);
                    Cow::Borrowed(name.unwrap_or_else(|| printer.name(node)))
                } else {
                    unconnected = true;
                    Cow::Borrowed("")
                };
                connections.push(format!(".{}({net})", ident(&port.name)));
            }

            for (port, &inout) in submodule.inouts.iter().zip(&instance.inouts) {
                let net = ident(&module.inouts[inout].name);
                connections.push(format!(".{}({net})", ident(&port.name)));
            }

            let (instantiated, params) = match submodule.as_extern() {
                Some(definition) if !definition.params.is_empty() => {
                    let params: Vec<String> = definition
                        .params
                        .iter()
                        .map(|(name, value)| format!(".{}({})", ident(name), param_literal(value)))
                        .collect();
                    (&definition.name, format!(" #({})", params.join(", ")))
                }
                Some(definition) => (&definition.name, String::new()),
                None => (&submodule.name, String::new()),
            };
            let head = format!(
                "    {}{params} {} (",
                ident(instantiated).trim_end(),
                instance_names[index].trim_end(),
            );
            let mut line = format!("{head}{});", connections.join(", "));
            // A line too long has one connection per line.
            if columns(&line) > LINE_LIMIT {
                line = format!(
                    "{head}\n        {}\n    );",
                    connections.join(",\n        ")
                );
            }
            // The attributes go after the indent and count toward no limit.
            let attributes = attribute_prefix(&module.instances[index].attributes);
            line.insert_str(4, &attributes);
            let mut text = String::new();
            if unconnected {
                writeln!(text, "    /* verilator lint_off PINCONNECTEMPTY */").unwrap();
                writeln!(text, "{line}").unwrap();
                writeln!(text, "    /* verilator lint_on PINCONNECTEMPTY */").unwrap();
            } else {
                writeln!(text, "{line}").unwrap();
            }
            printed.push(PrintedInstance {
                text,
                conversions,
                reads: instance_outputs(module, &names),
                names: names.into_iter().collect(),
            });
        }
        printed
    };

    // Everything from the wires on, printed by `printer`: what is outside
    // the region, what is inside it, the assertions, and the rest.
    let print_body = |printer: &Printer| {
        let mut outside = String::new();
        let mut inside = String::new();
        let mut checks = String::new();
        let mut tail = String::new();

        // The lines of the wires, outside the region and inside it, and the
        // declarations of the instance outputs, which go above their
        // instances or their first readers.
        let mut lines: [Vec<Line>; 2] = [Vec::new(), Vec::new()];
        let mut pending: HashMap<NodeId, String> = HashMap::new();

        for &id in &module.order {
            let index = id.0 as usize;
            let node = module.node(id);
            // An alias or a duplicate prints as another node, a node that
            // nothing reads is not emitted, and a nested one prints inside
            // its reader.
            if !printing.emitted(id) || printer.inside(id) {
                continue;
            }
            let in_region = region.nodes[index];
            let mut text = String::new();
            let out = &mut text;
            let mut names = Vec::new();
            for operand in printing.operands(module, id) {
                names_read(module, &literals, &printing, printer, operand, &mut names);
            }
            let reads = instance_outputs(module, &names);
            if let Some(case) = printing.cases.get(&id) {
                let declared = printing.shown(id);
                let target = printer.name(declared);
                let declaration = format!(
                    "{}reg {}{target};",
                    attribute_prefix(&module.node(declared).attributes),
                    range(node.width)
                );
                let unread = waived(declared, in_region);
                declare_flopped(out, flopped.nodes.contains(&declared), unread, &declaration);
                print_case(out, printer, case, target.trim_end());
                lines[in_region as usize].push(Line {
                    text,
                    declares: declared,
                    reads,
                });
                continue;
            }
            let value = match node.kind {
                NodeKind::Input(port) if module.inputs[port].signed => {
                    format!("$unsigned({})", ident(&module.inputs[port].name))
                }
                NodeKind::Input(_) | NodeKind::Reg { .. } | NodeKind::Reset(_) => continue,
                _ if literals[index].is_some() => match bases[index] {
                    true => printer.text(id).to_string(),
                    false => continue,
                },
                NodeKind::MemRead {
                    kind: ReadKind::Sync(ReadDuringWrite::Old),
                    ..
                } => continue,
                // A named wire that takes a temporary is declared in its place.
                NodeKind::Wire { .. } if printing.took[index].is_some() => continue,
                NodeKind::Wire { driver } => printer.value(driver).text,
                NodeKind::InstanceOutput { .. } if !read[index] => continue,
                NodeKind::InstanceOutput { .. } => match signed_outputs.get(&id) {
                    Some(signed) => {
                        let declaration = format!("wire signed {}{signed};", range(node.width));
                        declare_flopped(out, flopped.nodes.contains(&id), false, &declaration);
                        format!("$unsigned({signed})")
                    }
                    None => {
                        let declaration =
                            format!("wire {}{};", range(node.width), printer.name(id));
                        let unread = waived(id, in_region);
                        declare_flopped(out, flopped.nodes.contains(&id), unread, &declaration);
                        pending.insert(id, text);
                        continue;
                    }
                },
                // An output that takes a temporary prints its expression.
                _ if printing.assigned[index].is_some() => continue,
                _ => printer.expression(id).text,
            };
            let declared = printing.shown(id);
            let declaration = format!(
                "wire {}{} = {value};",
                range(node.width),
                printer.name(declared).trim_end()
            );
            let declaration = printer.fit(4, declaration);
            let attributes = attribute_prefix(&module.node(declared).attributes);
            let declaration = format!("{attributes}{declaration}");
            // A value a long line put on this wire is declared here. A
            // signed port or instance output is declared above its conversion.
            let converted = matches!(
                node.kind,
                NodeKind::Input(_) | NodeKind::InstanceOutput { .. }
            );
            let flopped =
                !converted && (flopped.nodes.contains(&declared) || flopped.nested.contains(&id));
            declare_flopped(out, flopped, waived(declared, in_region), &declaration);
            match node.kind {
                NodeKind::InstanceOutput { .. } => {
                    pending.insert(id, text);
                }
                _ => lines[in_region as usize].push(Line {
                    text,
                    declares: declared,
                    reads,
                }),
            }
        }

        let instances = print_instances(printer);
        // Each instance follows the last line that declares a value it
        // names and the instances whose outputs it reads, and each instance
        // output's wire goes directly above the first line that reads it or
        // above its instance.
        for in_region in [false, true] {
            let lines = &lines[in_region as usize];
            let part: Vec<bool> = region
                .instances
                .iter()
                .map(|&inside| inside == in_region)
                .collect();
            let slots = instance_slots(module, &instances, &part, lines);
            let out = match in_region {
                true => &mut inside,
                false => &mut outside,
            };
            for (slot, indices) in slots.iter().enumerate() {
                if let Some(line) = slot.checked_sub(1).map(|at| &lines[at]) {
                    for id in &line.reads {
                        flush(out, &mut pending, *id);
                    }
                    out.push_str(&line.text);
                }
                for &index in indices {
                    let instance = &instances[index];
                    for id in &instance.reads {
                        flush(out, &mut pending, *id);
                    }
                    out.push_str(&instance.conversions);
                    for id in &module.instances[index].outputs {
                        flush(out, &mut pending, *id);
                    }
                    out.push_str(&instance.text);
                }
            }
        }
        debug_assert!(
            pending.is_empty(),
            "an instance output without its instance"
        );

        // Per domain, one `always` block for the registers its reset loads,
        // one per own reset for the registers it loads, and one for every
        // other register of the domain, outside the region and then inside.
        for in_region in [false, true] {
            let out = match in_region {
                true => &mut inside,
                false => &mut outside,
            };
            for id in clocked(module) {
                let domain = design.domain(id);
                // The assignments each reset register gets in reset and out of it.
                let mut resets = Vec::new();
                let mut updates = Vec::new();
                // The same for each own reset, in node order.
                let mut owned: Vec<(NodeId, Vec<String>, Vec<String>)> = Vec::new();
                // Registers that load `.next` at every edge, or their reset value
                // if they are always in reset.
                let mut free = Vec::new();

                for (index, node) in module.nodes.iter().enumerate() {
                    let NodeKind::Reg {
                        domain: owner,
                        init,
                        next,
                        reset,
                    } = node.kind
                    else {
                        continue;
                    };
                    if owner != id
                        || !printing.emitted(NodeId(index as u32))
                        || region.nodes[index] != in_region
                    {
                        continue;
                    }

                    let reg = printer.name(NodeId(index as u32)).trim_end();
                    // The load of `.next`, at `indent` columns.
                    let update = |indent| {
                        let line = format!("{reg} <= {};", printer.value(next).text);
                        printer.fit(indent, line)
                    };
                    let Some(init) = init else {
                        free.push(update(8));
                        continue;
                    };
                    let load = format!("{reg} <= {};", constant_literal(module.constant(init)));
                    match own_reset(module, reset) {
                        OwnReset::None if domain.reset.is_some() => {
                            resets.push(load);
                            updates.push(update(12));
                        }
                        OwnReset::None | OwnReset::Constant(false) => free.push(update(8)),
                        OwnReset::Constant(true) => free.push(load),
                        OwnReset::Node(reset) => {
                            let update = update(12);
                            match owned.iter_mut().find(|(other, ..)| *other == reset) {
                                Some((_, loads, nexts)) => {
                                    loads.push(load);
                                    nexts.push(update);
                                }
                                None => owned.push((reset, vec![load], vec![update])),
                            }
                        }
                    }
                }

                if let Some(reset) = &domain.reset
                    && !updates.is_empty()
                {
                    let condition = asserted(reset);
                    reset_block(out, &events(domain), &condition, &resets, &updates);
                }

                for (reset, loads, nexts) in &owned {
                    let reset = printer.text(*reset);
                    let events = format!("{} or posedge {reset}", clock_event(domain).trim_end());
                    reset_block(out, &events, reset, loads, nexts);
                }

                if !free.is_empty() {
                    writeln!(out, "    always @({}) begin", clock_event(domain)).unwrap();
                    for line in &free {
                        writeln!(out, "        {line}").unwrap();
                    }
                    writeln!(out, "    end").unwrap();
                }
            }
        }

        // Per memory, one `always` block for its write ports and sync reads
        // in its domain, one in the region for its sync reads there in its
        // domain, and one for each sync read in another domain.
        for (index, memory) in module.memories.iter().enumerate() {
            if !printing.memories[index] {
                continue;
            }
            let memory_name = memory_names[index].as_str();
            // Each block: whether it is in the region, its domain and its lines.
            let mut blocks: Vec<(bool, DomainId, Vec<String>)> = vec![
                (false, memory.domain, Vec::new()),
                (true, memory.domain, Vec::new()),
            ];
            let lines = &mut blocks[region.memories[index] as usize].2;
            for port in &memory.writes {
                let part = match module.node(port.data).width {
                    width if width == memory.width => String::new(),
                    1 => format!("[{}]", port.lo),
                    width => format!("[{}:{}]", port.lo + width - 1, port.lo),
                };
                let line = format!(
                    "if ({}) {memory_name}[{}]{part} <= {};",
                    printer.value(port.enable).text,
                    printer.value(port.address).text,
                    printer.value(port.data).text
                );
                lines.push(printer.fit(8, line));
            }
            for (id, node) in module.nodes.iter().enumerate() {
                let id = NodeId(id as u32);
                match node.kind {
                    NodeKind::MemRead {
                        memory,
                        address,
                        kind: ReadKind::Sync(policy),
                    } if memory.0 as usize == index && printing.emitted(id) => {
                        let in_region = region.nodes[id.0 as usize];
                        let domain = node.domain.unwrap_or(module.memory(memory).domain);
                        let lines = match domain == module.memory(memory).domain {
                            true => &mut blocks[in_region as usize].2,
                            false => {
                                blocks.push((in_region, domain, Vec::new()));
                                &mut blocks.last_mut().expect("just pushed").2
                            }
                        };
                        let line = match policy {
                            ReadDuringWrite::Old => format!(
                                "{} <= {memory_name}[{}];",
                                printer.name(id).trim_end(),
                                printer.value(address).text
                            ),
                            ReadDuringWrite::New => {
                                format!("{} <= {};", registered[&id], printer.value(address).text)
                            }
                        };
                        lines.push(printer.fit(8, line));
                    }
                    _ => {}
                }
            }
            for (in_region, domain, lines) in &blocks {
                if lines.is_empty() {
                    continue;
                }
                let out = match in_region {
                    true => &mut inside,
                    false => &mut outside,
                };
                let domain = design.domain(*domain);
                writeln!(out, "    always @({}) begin", clock_event(domain)).unwrap();
                for line in lines {
                    writeln!(out, "        {line}").unwrap();
                }
                writeln!(out, "    end").unwrap();
            }
        }

        emit_assertions(&mut checks, design, module, printer, &flags);

        let out = &mut tail;
        for (index, output) in module.outputs.iter().enumerate() {
            if output.passed {
                continue;
            }
            let driver = output.node();
            let canon = printing.canon[driver.0 as usize];
            let value = if printing.assigned[canon.0 as usize] == Some(index) {
                printer.expression(canon).text
            } else if output.signed {
                format!("$signed({})", printer.value(driver).text)
            } else {
                printer.value(driver).text
            };
            let line = format!("assign {} = {value};", ident(&output.name).trim_end());
            writeln!(out, "    {}", printer.fit(4, line)).unwrap();
        }

        if replicating {
            writeln!(out, "    /* verilator lint_on WIDTHCONCAT */").unwrap();
        }
        writeln!(out, "endmodule").unwrap();
        (outside, inside, checks, tail)
    };

    // A line that is too long puts its widest nested temporary on a wire of
    // its own, and the body prints again, until every line fits. Each print
    // names the temporaries it declares, which the split ones join.
    let owners = owners(module, &printing, &names, &memory_names, &instance_names);
    let mut split = HashSet::new();
    let mut wide = HashSet::new();
    let (body, names, taken) = loop {
        let inside = |id: NodeId| nesting.nested[id.0 as usize] && !split.contains(&id);
        let proved = proved_orderings(module, &printing, &inside);
        let (names, claimed) = temporary_names(
            module,
            &printing,
            &literals,
            &bases,
            &owners,
            &inside,
            &parts,
            &names,
            taken.clone(),
        );
        let printer = Printer {
            module,
            names: &names,
            memory_names: &memory_names,
            literals: &literals,
            printing: &printing,
            registered: &registered,
            nesting: &nesting,
            proved: &proved,
            split: RefCell::new(std::mem::take(&mut split)),
            wide: RefCell::new(std::mem::take(&mut wide)),
            reads_wide: Cell::default(),
            printed: RefCell::default(),
            line: RefCell::default(),
            long: RefCell::default(),
            unnamed: Cell::default(),
        };
        let before = printer.split.borrow().len();
        printer.prepare();
        // A temporary that `prepare` split is declared, so it needs a name.
        if printer.split.borrow().len() != before {
            split = printer.split.take();
            wide = printer.wide.take();
            continue;
        }
        printer.unnamed.set(false);
        let body = print_body(&printer);
        debug_assert!(!printer.unnamed.get(), "a node printed without a name");
        let long = printer.long.take();
        split = printer.split.take();
        wide = printer.wide.take();
        if long.is_empty() {
            break (body, names, claimed);
        }
        split.extend(long);
    };
    let name = |id: NodeId| names[id.0 as usize].as_str();

    for (index, node) in module.nodes.iter().enumerate() {
        let id = NodeId(index as u32);
        if let NodeKind::MemRead {
            memory,
            address,
            kind: ReadKind::Sync(policy),
        } = node.kind
            && declared(module.memory(memory))
            && printing.emitted(id)
        {
            let in_region = region.nodes[index];
            let out = match in_region {
                true => &mut region_head,
                false => &mut out,
            };
            match policy {
                ReadDuringWrite::Old => {
                    let declaration = format!("reg {}{};", range(node.width), name(id));
                    let unread = waived(id, in_region);
                    declare_flopped(out, flopped.nodes.contains(&id), unread, &declaration);
                }
                ReadDuringWrite::New => {
                    let width = module.node(address).width;
                    writeln!(out, "    reg {}{};", range(width), registered[&id]).unwrap();
                }
            }
        }
    }

    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Reg {
            domain,
            init,
            reset,
            ..
        } = node.kind
            && printing.emitted(NodeId(index as u32))
        {
            let id = NodeId(index as u32);
            let in_region = region.nodes[index];
            let out = match in_region {
                true => &mut region_head,
                false => &mut out,
            };
            let reg = name(id);
            declare_flopped(
                out,
                flopped.nodes.contains(&id),
                waived(id, in_region),
                &format!(
                    "{}reg {}{reg};",
                    attribute_prefix(&node.attributes),
                    range(node.width)
                ),
            );
            // A register always in reset starts in it.
            let held = own_reset(module, reset) == OwnReset::Constant(true);
            if let Some(init) = init
                && (design.domain(domain).init == Init::Defined || held)
            {
                writeln!(
                    out,
                    "    initial {} = {};",
                    reg.trim_end(),
                    constant_literal(module.constant(init))
                )
                .unwrap();
            }
        }
    }

    let (outside, inside, checks, tail) = body;
    out.push_str(&outside);
    if !(region_head.is_empty() && inside.is_empty() && checks.is_empty()) {
        writeln!(out, "`ifndef SYNTHESIS").unwrap();
        out.push_str(&region_head);
        out.push_str(&inside);
        out.push_str(&checks);
        writeln!(out, "`endif").unwrap();
    }
    out.push_str(&tail);
    let out = merge_waivers(&waive_orderings(&out));

    let signals = SignalNames {
        nodes: names,
        instances: instance_names,
        memories: memory_names,
        tags: enums.tags,
    };
    (out, taken, signals, memory_files)
}

/// Verilog names of nodes, instances and memories: pinned names first, then
/// written names, then loop-suffixed ones, then generated ones, then
/// numbered duplicates, then `<Module>_<n>` for instances without a source
/// name. Instance `i` also avoids the names `inside(i)` its module declares.
/// A node without a source name has none yet.
fn node_names<'d>(
    design: &Design,
    module: &Module,
    taken: &mut HashSet<String>,
    inside: &dyn Fn(usize) -> &'d HashSet<String>,
) -> (Vec<Option<String>>, Vec<String>, Vec<String>) {
    let mut names: Vec<Option<String>> = vec![None; module.nodes.len()];
    let mut instances: Vec<Option<String>> = vec![None; module.instances.len()];
    let mut memories: Vec<Option<String>> = vec![None; module.memories.len()];
    let mut duplicates = Vec::new();
    let mut duplicate_instances = Vec::new();
    let mut duplicate_memories = Vec::new();

    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Input(port) = node.kind
            && !module.inputs[port].signed
        {
            names[index] = Some(ident(&module.inputs[port].name).into_owned());
        }
        // A reset read as a value is read from its port or wire.
        if let NodeKind::Reset(domain) = node.kind {
            let reset = Clocking::new(domain, Signal::Reset);
            names[index] = Some(ident(clocking_name(design, reset)).into_owned());
        }
    }

    // Elaboration has checked that pinned names are free.
    let mut pin = |name: &Option<Symbol>| {
        let name = name.as_ref().expect("a pinned name");
        taken.insert(name.to_string());
        Some(ident(name).into_owned())
    };
    for (index, node) in module.nodes.iter().enumerate() {
        if node.pinned {
            names[index] = pin(&node.name);
        }
    }
    for (index, instance) in module.instances.iter().enumerate() {
        if instance.pinned {
            instances[index] = pin(&instance.name);
        }
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if memory.pinned {
            memories[index] = pin(&Some(memory.name.clone()));
        }
    }

    // The names of written nodes, or of generated ones if `generated`.
    let nodes = |generated: bool| {
        module.nodes.iter().map(
            move |node| match node.generated == generated && !node.pinned {
                true => (&node.name, node.iteration.as_slice()),
                false => (&None, &[][..]),
            },
        )
    };
    let named = module
        .instances
        .iter()
        .map(|instance| match instance.pinned {
            true => (&None, &[][..]),
            false => (&instance.name, instance.iteration.as_slice()),
        });
    let memory_names: Vec<Option<Symbol>> = module
        .memories
        .iter()
        .map(|memory| (!memory.pinned).then(|| memory.name.clone()))
        .collect();
    let stored = module
        .memories
        .iter()
        .zip(&memory_names)
        .map(|(memory, name)| (name, memory.iteration.as_slice()));
    let nowhere = |_: usize, _: &str| false;
    let in_instance = |index: usize, name: &str| inside(index).contains(name);
    for suffixed in [false, true] {
        let mut claim = Claim {
            suffixed,
            taken: &mut *taken,
            avoid: &nowhere,
        };
        claim.names(nodes(false), &mut names, &mut duplicates);
        claim.avoid = &in_instance;
        claim.names(named.clone(), &mut instances, &mut duplicate_instances);
        claim.avoid = &nowhere;
        claim.names(stored.clone(), &mut memories, &mut duplicate_memories);
    }

    for suffixed in [false, true] {
        let mut claim = Claim {
            suffixed,
            taken: &mut *taken,
            avoid: &nowhere,
        };
        claim.names(nodes(true), &mut names, &mut duplicates);
    }

    for (index, source) in duplicates {
        let unique = Symbol::from(fresh(taken, source).as_str());
        names[index] = Some(ident(&unique).into_owned());
    }

    for (index, source) in duplicate_instances {
        let unique = fresh_avoiding(taken, source, inside(index));
        instances[index] = Some(ident(&Symbol::from(unique.as_str())).into_owned());
    }

    for (index, source) in duplicate_memories {
        let unique = Symbol::from(fresh(taken, source).as_str());
        memories[index] = Some(ident(&unique).into_owned());
    }

    // Unnamed instances are numbered per module name.
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let instances = instances
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            name.unwrap_or_else(|| {
                let declared = design
                    .module(module.instances[index].module)
                    .declared
                    .as_str();
                let count = counts.entry(declared).or_default();
                let base = format!("{declared}_{count}");
                *count += 1;
                let unique = fresh_avoiding(taken, base, inside(index));
                ident(&Symbol::from(unique.as_str())).into_owned()
            })
        })
        .collect();
    let memories = memories
        .into_iter()
        .map(|name| name.expect("every memory has a source name"))
        .collect();
    (names, instances, memories)
}

/// Names each emitted sync read of a declared memory `<memory>_rdata`, unless
/// it has a source name, and returns the register holding the address of
/// each one with `new`, `<memory>_raddr`. A memory's sync reads are numbered
/// in node order, emitted or not, and each after the first has its number
/// after both names.
fn sync_read_names(
    module: &Module,
    printing: &Printing,
    memory_names: &[String],
    names: &mut [Option<String>],
    taken: &mut HashSet<String>,
) -> HashMap<NodeId, String> {
    let mut registered = HashMap::new();
    let mut counts = vec![0; module.memories.len()];
    for (index, node) in module.nodes.iter().enumerate() {
        let NodeKind::MemRead {
            memory,
            kind: ReadKind::Sync(policy),
            ..
        } = node.kind
        else {
            continue;
        };
        let number = counts[memory.0 as usize];
        counts[memory.0 as usize] += 1;
        let id = NodeId(index as u32);
        if !declared(module.memory(memory)) || !printing.emitted(id) {
            continue;
        }
        let base = unescaped(&memory_names[memory.0 as usize]);
        let suffix = match number {
            0 => String::new(),
            number => format!("_{number}"),
        };
        if names[index].is_none() {
            names[index] = Some(generated(taken, format!("{base}_rdata{suffix}")));
        }
        if policy == ReadDuringWrite::New {
            registered.insert(id, generated(taken, format!("{base}_raddr{suffix}")));
        }
    }
    registered
}

/// The names temporaries are named after, and each node's owner among
/// them: the first of the outputs, the emitted nodes with a source name,
/// the emitted memories and the instances that reads it, directly or
/// through nodes without a source name other than sync reads and
/// temporaries that another named `Wire` or another output takes.
struct Owners {
    names: Vec<String>,
    of: Vec<Option<usize>>,
}

/// What claims the temporaries its operands reach.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claimant {
    /// A node with a source name.
    Node(NodeId),
    /// An output, by index.
    Output(usize),
    /// A memory or an instance.
    Other,
}

fn owners(
    module: &Module,
    printing: &Printing,
    names: &[Option<String>],
    memory_names: &[String],
    instance_names: &[String],
) -> Owners {
    let mut owners = Owners {
        names: Vec::new(),
        of: vec![None; module.nodes.len()],
    };
    // What a node reads, a register's `.next` included.
    let reads = |id: NodeId| {
        let mut operands = printing.operands(module, id);
        if let NodeKind::Reg { .. } = module.node(id).kind {
            operands.extend(edge_operand(module, module.node(id)));
        }
        operands
    };
    // A claimant is the named node or the output whose operands are walked.
    let mut claim = |name: &str, operands: Vec<NodeId>, claimant: Claimant| {
        let rank = owners.names.len();
        owners.names.push(unescaped(name).to_string());
        let mut stack = operands;
        while let Some(id) = stack.pop() {
            let id = printing.canon[id.0 as usize];
            let index = id.0 as usize;
            let node = module.node(id);
            let through = node.name.is_none()
                && !matches!(
                    node.kind,
                    NodeKind::MemRead {
                        kind: ReadKind::Sync(_),
                        ..
                    }
                );
            let taken = printing.taker[index]
                .is_some_and(|taker| claimant != Claimant::Node(taker))
                || printing.assigned[index]
                    .is_some_and(|output| claimant != Claimant::Output(output));
            if through && !taken && owners.of[index].is_none() {
                owners.of[index] = Some(rank);
                stack.extend(reads(id));
            }
        }
    };

    for (index, output) in module.outputs.iter().enumerate() {
        claim(
            output.name.as_str(),
            vec![output.node()],
            Claimant::Output(index),
        );
    }
    for (index, node) in module.nodes.iter().enumerate() {
        let id = NodeId(index as u32);
        if let Some(name) = &names[index]
            && node.name.is_some()
            && printing.emitted(id)
        {
            claim(name, reads(id), Claimant::Node(id));
        }
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if !printing.memories[index] {
            continue;
        }
        let mut operands: Vec<NodeId> = write_operands(memory).collect();
        for (read, node) in module.nodes.iter().enumerate() {
            if let NodeKind::MemRead {
                memory: from,
                address,
                kind: ReadKind::Sync(_),
            } = node.kind
                && from.0 as usize == index
                && printing.emitted(NodeId(read as u32))
            {
                operands.push(address);
            }
        }
        claim(&memory_names[index], operands, Claimant::Other);
    }
    for (index, instance) in module.instances.iter().enumerate() {
        claim(
            &instance_names[index],
            instance.inputs.clone(),
            Claimant::Other,
        );
    }
    owners
}

/// The name of each part of a named value, and whether it is a field: a
/// `Slice` that a field or element label names, whose operand prints as a
/// name that is no temporary's. A part that a named wire or an output takes
/// has none. Of the labelled nodes that print as one, the first names it.
fn part_names(
    module: &Module,
    printing: &Printing,
    names: &[Option<String>],
) -> Vec<Option<(String, bool)>> {
    let count = module.nodes.len();
    let mut labels: Vec<Option<&Label>> = vec![None; count];
    for (index, node) in module.nodes.iter().enumerate() {
        let canon = printing.canon[index].0 as usize;
        if let Some(label @ (Label::Field(_) | Label::Element(_))) = &node.label
            && labels[canon].is_none()
            && matches!(module.nodes[canon].kind, NodeKind::Slice { .. })
        {
            labels[canon] = Some(label);
        }
    }

    let part = |index: usize| {
        let label = labels[index]?;
        let NodeKind::Slice { value, .. } = module.nodes[index].kind else {
            return None;
        };
        if names[index].is_some()
            || printing.taker[index].is_some()
            || printing.assigned[index].is_some()
        {
            return None;
        }

        // The name the value prints as, without its escape.
        let shown = printing.shown(value).0 as usize;
        let base = match printing.assigned[shown] {
            Some(output) => module.outputs[output].name.as_str(),
            None => unescaped(names[shown].as_deref()?),
        };
        match label {
            Label::Field(path) => Some((format!("{base}_{path}"), true)),
            Label::Element(path) => Some((format!("{base}_{path}"), false)),
            _ => unreachable!("only fields and elements are kept"),
        }
    };
    (0..count).map(part).collect()
}

/// Every node's name: `names` where it has one, the output's name for a
/// temporary an output takes, the part's name for a part of a named value
/// the body declares, `<owner>_t<k>` for any other temporary the body
/// declares while `inside` says which temporaries print inside their
/// readers, or `_t<k>` for one without an owner, and nothing for any other
/// node. `k` counts in node order, per owner. Returns the
/// names and `taken` with the temporaries' names claimed.
#[allow(clippy::too_many_arguments)]
fn temporary_names(
    module: &Module,
    printing: &Printing,
    literals: &[Option<String>],
    bases: &[bool],
    owners: &Owners,
    inside: &dyn Fn(NodeId) -> bool,
    parts: &[Option<(String, bool)>],
    names: &[Option<String>],
    mut taken: HashSet<String>,
) -> (Vec<String>, HashSet<String>) {
    let mut counts = vec![0; owners.names.len()];
    let mut unowned = 0;
    let mut all = Vec::with_capacity(names.len());
    for (index, name) in names.iter().enumerate() {
        if let Some(name) = name {
            all.push(name.clone());
            continue;
        }
        let id = NodeId(index as u32);
        if let Some(output) = printing.assigned[index] {
            all.push(ident(&module.outputs[output].name).into_owned());
            continue;
        }
        let declared = printing.emitted(id)
            && !inside(id)
            && printing.taker[index].is_none()
            && match module.node(id).kind {
                _ if literals[index].is_some() => bases[index],
                NodeKind::Input(_)
                | NodeKind::Reset(_)
                | NodeKind::InstanceOutput { .. }
                | NodeKind::MemRead {
                    kind: ReadKind::Sync(_),
                    ..
                } => false,
                _ => true,
            };
        if !declared {
            all.push(String::new());
            continue;
        }
        if let Some((part, _)) = &parts[index] {
            all.push(generated(&mut taken, part.clone()));
            continue;
        }
        let base = match owners.of[index] {
            Some(owner) => {
                let k = counts[owner];
                counts[owner] += 1;
                format!("{}_t{k}", owners.names[owner])
            }
            None => {
                unowned += 1;
                format!("_t{}", unowned - 1)
            }
        };
        all.push(generated(&mut taken, base));
    }
    (all, taken)
}

/// Claims source names: those of entries inside loops if `suffixed`, else
/// outside them. A name already taken, or one `avoid` rejects for its
/// entry's index, goes to the duplicates instead.
struct Claim<'c> {
    suffixed: bool,
    taken: &'c mut HashSet<String>,
    avoid: &'c dyn Fn(usize, &str) -> bool,
}

impl Claim<'_> {
    fn names<'m>(
        &mut self,
        entries: impl Iterator<Item = (&'m Option<Symbol>, &'m [BigInt])>,
        names: &mut [Option<String>],
        duplicates: &mut Vec<(usize, String)>,
    ) {
        for (index, (name, iteration)) in entries.enumerate() {
            let Some(source) = name else {
                continue;
            };
            if iteration.is_empty() == self.suffixed {
                continue;
            }
            let name = format!("{source}{}", loop_suffix(iteration));
            if !(self.avoid)(index, &name) && self.taken.insert(name.clone()) {
                names[index] = Some(ident(&Symbol::from(name.as_str())).into_owned());
            } else {
                duplicates.push((index, name));
            }
        }
    }
}

/// The fewest equal words in a row that are assigned by loops.
const LOOP_RUN: u32 = 16;

/// The most iterations of one loop.
const LOOP_COUNT: u32 = 2048;

/// The iterations of each loop inside the outer loop of a nest.
const LOOP_BLOCK: u32 = 1024;

/// The suffixes of a memory's loop variables, outermost first.
const LOOP_VARIABLES: [&str; 3] = ["i", "j", "k"];

/// The most words of a memory's contents that are assigned on their own
/// lines. With more, the contents go to a memory file.
const FILE_WORDS: u32 = 256;

/// Whether `contents` go to a memory file.
fn in_file(contents: &Contents) -> bool {
    let mut words = 0u32;
    fills(contents, &mut |fill| {
        if let Fill::Word(_) = fill {
            words += 1;
        }
    });
    words > FILE_WORDS
}

/// The name each memory of a module has in the name of its memory file:
/// its name without the escape, or with the first of `__2`, `__3`, ... that
/// is free if an earlier memory took it. Names that differ only in ASCII
/// case are one name, as they may be one file.
fn memory_file_names(memory_names: &[String]) -> Vec<String> {
    let mut taken = HashSet::new();
    let mut names = Vec::new();
    for name in memory_names {
        let base = unescaped(name);
        let mut name = base.to_string();
        let mut suffix = 2;
        while !taken.insert(name.to_ascii_lowercase()) {
            name = format!("{base}__{suffix}");
            suffix += 1;
        }
        names.push(name);
    }
    names
}

/// The text of a memory file: the words of `contents` from address 0, one
/// per line, in hex digits enough for a word.
fn memory_file(contents: &Contents) -> String {
    let mut text = String::new();
    for word in contents.iter() {
        let digits = word.width().div_ceil(4) as usize;
        writeln!(text, "{:0digits$x}", word.to_biguint()).unwrap();
    }
    text
}

/// One step of the `initial` block that assigns a memory's contents.
#[derive(Clone, Copy)]
enum Fill {
    /// The word at this address, on its own line.
    Word(u32),
    Nest(Nest),
}

/// Calls `each` with the steps that assign the words of `contents`, in
/// address order: a nest of loops for each run of at least `LOOP_RUN`
/// equal words, and one step per other word.
fn fills(contents: &Contents, each: &mut impl FnMut(Fill)) {
    let mut start = 0;
    let mut value: Option<Bits> = None;
    for (address, word) in contents.iter().enumerate() {
        let address = address as u32;
        if value.as_ref() != Some(&word) {
            if value.is_some() {
                run_fills(start, address - start, each);
            }
            start = address;
            value = Some(word);
        }
    }
    if value.is_some() {
        run_fills(start, contents.len() - start, each);
    }
}

/// The steps for `len` equal words from `start`. A run of at most
/// `LOOP_COUNT` words is one loop. A longer one is a nest whose inner loops
/// cover blocks of a power of `LOOP_BLOCK` words, as many blocks as the outer
/// loop's `LOOP_COUNT` allows. The words left after them are a run of their own.
fn run_fills(mut start: u32, mut len: u32, each: &mut impl FnMut(Fill)) {
    while len >= LOOP_RUN {
        let (mut block, mut levels) = (1, 1);
        while len / block > LOOP_COUNT {
            block *= LOOP_BLOCK;
            levels += 1;
        }
        let count = len / block;
        each(Fill::Nest(Nest {
            start,
            levels,
            count,
        }));
        start += count * block;
        len -= count * block;
    }
    for address in start..start + len {
        each(Fill::Word(address));
    }
}

/// A nest of `levels` loops that assigns one value to the words from
/// `start`. The outer loop runs `count` times, and each loop inside it
/// `LOOP_BLOCK` times.
#[derive(Clone, Copy)]
struct Nest {
    start: u32,
    levels: u32,
    count: u32,
}

impl Nest {
    /// Prints the loops over `variables`, outermost first, around the
    /// assignment of `value` to each word of `memory`.
    fn print(&self, out: &mut String, memory: &str, variables: &[String], value: &str) {
        let mut terms = Vec::new();
        if self.start > 0 {
            terms.push(self.start.to_string());
        }
        for level in 0..self.levels {
            let indent = "    ".repeat(level as usize + 2);
            let variable = &variables[level as usize];
            let bound = if level == 0 { self.count } else { LOOP_BLOCK };
            writeln!(
                out,
                "{indent}for ({variable} = 0; {variable} < {bound}; {variable} = {variable} + 1) begin"
            )
            .unwrap();
            let step = LOOP_BLOCK.pow(self.levels - 1 - level);
            terms.push(match step {
                1 => variable.clone(),
                step => format!("{variable} * {step}"),
            });
        }
        let indent = "    ".repeat(self.levels as usize + 2);
        writeln!(out, "{indent}{memory}[{}] = {value};", terms.join(" + ")).unwrap();
        for level in (0..self.levels).rev() {
            writeln!(out, "{}end", "    ".repeat(level as usize + 2)).unwrap();
        }
    }
}

/// Names the loop variables of each emitted memory's contents
/// `<memory>_i`, `<memory>_j` and `<memory>_k`, as many as its deepest nest
/// of loops needs.
fn loop_variables(
    module: &Module,
    printing: &Printing,
    memory_names: &[String],
    taken: &mut HashSet<String>,
) -> Vec<Vec<String>> {
    let mut variables = Vec::new();
    for (index, memory) in module.memories.iter().enumerate() {
        let mut levels = 0;
        if printing.memories[index] {
            fills(&memory.init, &mut |fill| {
                if let Fill::Nest(nest) = fill {
                    levels = levels.max(nest.levels);
                }
            });
        }
        let base = unescaped(&memory_names[index]);
        variables.push(
            LOOP_VARIABLES[..levels as usize]
                .iter()
                .map(|suffix| generated(taken, format!("{base}_{suffix}")))
                .collect(),
        );
    }
    variables
}

/// Whether a memory is declared: one without write ports or contents holds
/// only poison, so its reads are `x`.
fn declared(memory: &Memory) -> bool {
    !memory.writes.is_empty() || !memory.init.is_empty()
}

/// The Verilog attribute instance that prints `attributes` before a
/// declaration, with a space after it, or nothing without attributes.
fn attribute_prefix(attributes: &[Attribute]) -> String {
    if attributes.is_empty() {
        return String::new();
    }
    let printed: Vec<String> = attributes
        .iter()
        .map(|attribute| match &attribute.value {
            // Verilator ends an attribute at `*)`, even inside a string.
            Some(value) => {
                let value = param_literal(value).replace("*)", "*\\051");
                format!("{} = {value}", attribute.name)
            }
            None => attribute.name.to_string(),
        })
        .collect();
    format!("(* {} *) ", printed.join(", "))
}

/// `1'b0` or `1'b1` for one bit, `W'dV` in decimal for a value below 10,
/// and `W'hV` in lowercase hex for any other.
fn constant_literal(bits: &Bits) -> String {
    let value = bits.to_biguint();
    if bits.width() == 1 {
        format!("1'b{value}")
    } else if value < BigUint::from(10u8) {
        format!("{}'d{value}", bits.width())
    } else {
        format!("{}'h{value:x}", bits.width())
    }
}

/// `W'dV`, as an extern module's parameter prints a constant.
fn decimal_literal(bits: &Bits) -> String {
    format!("{}'d{}", bits.width(), bits.to_biguint())
}

/// An extern module's parameter value. An integer that fits in 32-bit two's
/// complement is decimal, any other a sized literal.
fn param_literal(param: &Param) -> String {
    match param {
        Param::Int(value) if i32::try_from(value).is_ok() => value.to_string(),
        Param::Int(value) => match value.sign() {
            Sign::Minus => {
                let magnitude = value.magnitude();
                format!("-{}'sd{magnitude}", magnitude.bits() + 1)
            }
            _ => format!("{}'d{value}", value.bits()),
        },
        Param::Bool(value) => format!("1'b{}", u8::from(*value)),
        Param::Str(text) => param_string(text),
        Param::Constant {
            bits,
            signed: false,
        } => decimal_literal(bits),
        Param::Constant { bits, signed: true } => {
            let value = bits.to_bigint(true);
            match value.sign() {
                Sign::Minus => format!("-{}'sd{}", bits.width(), value.magnitude()),
                _ => format!("{}'sd{value}", bits.width()),
            }
        }
    }
}

/// `text` as a Verilog string literal for a parameter, with `\`, `"` and every byte
/// outside printable ASCII escaped.
fn param_string(text: &str) -> String {
    let mut literal = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'\\' => literal.push_str("\\\\"),
            b'"' => literal.push_str("\\\""),
            b'\n' => literal.push_str("\\n"),
            b'\t' => literal.push_str("\\t"),
            b' '..=b'~' => literal.push(byte as char),
            _ => write!(literal, "\\{byte:03o}").unwrap(),
        }
    }
    literal.push('"');
    literal
}

/// The flag register of each cover, by the cover's index among the
/// module's assertions, claimed in order from `taken`.
fn cover_flags(module: &Module, taken: &mut HashSet<String>) -> HashMap<usize, String> {
    let mut flags = HashMap::new();
    for (index, assertion) in module.assertions.iter().enumerate() {
        if assertion.kind == AssertionKind::Cover {
            let flag = fresh(taken, format!("_cover{}", flags.len()));
            flags.insert(index, flag);
        }
    }
    flags
}

/// Per domain with assertions, an `always` block that checks them where
/// they run while the domain's reset is deasserted. Each cover reports its
/// first hit once, with its flag from `flags`.
fn emit_assertions(
    out: &mut String,
    design: &Design,
    module: &Module,
    printer: &Printer,
    flags: &HashMap<usize, String>,
) {
    let covers: Vec<usize> = (0..module.assertions.len())
        .filter(|&index| module.assertions[index].kind == AssertionKind::Cover)
        .collect();
    for index in &covers {
        let flag = &flags[index];
        writeln!(out, "    reg {flag};").unwrap();
        writeln!(out, "    initial {flag} = 1'b0;").unwrap();
    }

    for id in clocked(module) {
        let domain = design.domain(id);
        let indent = match domain.reset {
            Some(_) => 12,
            None => 8,
        };
        let assertions = module
            .assertions
            .iter()
            .enumerate()
            .filter(|(_, assertion)| assertion.domain == id);
        let mut lines = Vec::new();
        for (index, assertion) in assertions {
            // An escaped name keeps its terminating space before `&&` and `)`.
            let mut terms: Vec<String> = assertion
                .path
                .iter()
                .map(|&(node, value)| {
                    let term = printer.value(node);
                    match value {
                        true => term.term(),
                        false => format!("!{}", term.unary()),
                    }
                })
                .collect();
            let condition = printer.value(assertion.condition);
            match assertion.kind {
                AssertionKind::Cover => {
                    let flag = &flags[&index];
                    let number = covers.iter().position(|&cover| cover == index);
                    let number = number.expect("a cover");
                    terms.push(condition.term());
                    terms.push(format!("!{flag}"));
                    let line = format!("if ({}) begin", terms.join(" && "));
                    lines.push(printer.fit(indent, line));
                    lines.push(format!("    {flag} <= 1'b1;"));
                    lines.push(format!("    $display(\"wire$cover %m {number}\");"));
                    lines.push("end".to_string());
                }
                kind => {
                    terms.push(format!("!{}", condition.unary()));
                    let message = match &assertion.message {
                        Some(message) => string_literal(message),
                        None => string_literal(&format!("{} failed", kind.keyword())),
                    };
                    let line = format!("if ({}) $error({message});", terms.join(" && "));
                    lines.push(printer.fit(indent, line));
                }
            }
        }
        if lines.is_empty() {
            continue;
        }

        writeln!(out, "    always @({}) begin", clock_event(domain)).unwrap();
        let indent = " ".repeat(indent);
        if let Some(reset) = &domain.reset {
            writeln!(out, "        if (!({})) begin", asserted(reset)).unwrap();
        }
        for line in &lines {
            writeln!(out, "{indent}{line}").unwrap();
        }
        if domain.reset.is_some() {
            writeln!(out, "        end").unwrap();
        }
        writeln!(out, "    end").unwrap();
    }
}

/// `text` as a Verilog string literal that `$display` and `$error` print
/// as written: `%` is doubled, and quotes, backslashes, backticks and
/// characters outside printable ASCII are escaped.
fn string_literal(text: &str) -> String {
    let mut literal = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'"' => literal.push_str("\\\""),
            b'\\' => literal.push_str("\\\\"),
            b'%' => literal.push_str("%%"),
            b'\n' => literal.push_str("\\n"),
            b'\t' => literal.push_str("\\t"),
            b'`' => literal.push_str("\\140"),
            b' '..=b'~' => literal.push(byte as char),
            _ => write!(literal, "\\{byte:03o}").unwrap(),
        }
    }
    literal.push('"');
    literal
}

/// The nodes a module reads at clock edges: the next values of the
/// registers and the addresses of the sync reads from declared memories
/// that `emitted` accepts, the write-port operands of the memories that
/// `memory_emitted` accepts, and the conditions of assertions and those
/// they run under.
fn edge_operands(
    module: &Module,
    emitted: impl Fn(NodeId) -> bool,
    memory_emitted: impl Fn(usize) -> bool,
) -> Vec<NodeId> {
    let mut operands = Vec::new();
    for assertion in &module.assertions {
        operands.push(assertion.condition);
        operands.extend(assertion.path.iter().map(|&(node, _)| node));
    }
    for (index, node) in module.nodes.iter().enumerate() {
        if let Some(operand) = edge_operand(module, node)
            && emitted(NodeId(index as u32))
        {
            operands.push(operand);
        }
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if memory_emitted(index) {
            operands.extend(write_operands(memory));
        }
    }
    operands
}

/// The address, data and enable of each write port of `memory`.
fn write_operands(memory: &Memory) -> impl Iterator<Item = NodeId> + '_ {
    memory
        .writes
        .iter()
        .flat_map(|port| [port.address, port.data, port.enable])
}

/// What a register or a sync read from a declared memory reads at a clock
/// edge: its next value or its address. A register always in reset reads
/// nothing.
fn edge_operand(module: &Module, node: &Node) -> Option<NodeId> {
    match node.kind {
        NodeKind::Reg { reset, .. } if own_reset(module, reset) == OwnReset::Constant(true) => None,
        NodeKind::Reg { next, .. } => Some(next),
        NodeKind::MemRead {
            memory,
            address,
            kind: ReadKind::Sync(_),
        } if declared(module.memory(memory)) => Some(address),
        _ => None,
    }
}

/// The combinational operands Verilog reads: a read from a memory that
/// isn't declared reads no address, and a register doesn't read a
/// constant own reset.
fn verilog_operands(module: &Module, kind: NodeKind) -> impl Iterator<Item = NodeId> {
    let reads = match kind {
        NodeKind::MemRead { memory, .. } => declared(module.memory(memory)),
        NodeKind::Reg { reset, .. } => !matches!(own_reset(module, reset), OwnReset::Constant(_)),
        _ => true,
    };
    kind.operands().filter(move |_| reads)
}

/// A register's own reset, as the Verilog sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnReset {
    None,
    Constant(bool),
    Node(NodeId),
}

/// What `reset`, a register's own reset, is in `module`.
fn own_reset(module: &Module, reset: Option<NodeId>) -> OwnReset {
    let Some(mut reset) = reset else {
        return OwnReset::None;
    };
    while let NodeKind::Wire { driver } = module.node(reset).kind
        && module.node(reset).name.is_none()
    {
        reset = driver;
    }
    match module.node(reset).kind {
        NodeKind::Const(constant) => OwnReset::Constant(!module.constant(constant).is_zero()),
        _ => OwnReset::Node(reset),
    }
}

/// An `always` block on `events` that loads `resets` while `condition`
/// holds and `updates` otherwise.
fn reset_block(
    out: &mut String,
    events: &str,
    condition: &str,
    resets: &[String],
    updates: &[String],
) {
    writeln!(out, "    always @({events}) begin").unwrap();
    writeln!(out, "        if ({condition}) begin").unwrap();
    for line in resets {
        writeln!(out, "            {line}").unwrap();
    }
    writeln!(out, "        end else begin").unwrap();
    for line in updates {
        writeln!(out, "            {line}").unwrap();
    }
    writeln!(out, "        end").unwrap();
    writeln!(out, "    end").unwrap();
}

/// Which nodes the Verilog names where something reads them, and whether
/// some bit of each is never read. A reader names what a node prints as.
/// A slice reads its range of its operand, and every other reader all of
/// it, except that a reader that prints a literal in place names nothing.
/// With `region`, only readers outside it count.
fn reads(
    module: &Module,
    literals: &[Option<String>],
    printing: &Printing,
    region: Option<&Region>,
) -> (Vec<bool>, Vec<bool>) {
    let mut whole = vec![false; module.nodes.len()];
    let mut ranges = vec![Vec::new(); module.nodes.len()];
    let literal = |id: NodeId| literals[printing.canon[id.0 as usize].0 as usize].is_some();

    each_read(module, printing, region, |reader, operand| {
        let node = reader.map(|reader| module.node(reader));
        let selects = node.is_some_and(|node| selected(module, node) == Some(operand));
        if literal(operand) && !selects {
            return;
        }
        let shown = printing.shown(operand).0 as usize;
        match node.map(|node| (node.kind, node.width)) {
            Some((NodeKind::Slice { lo, .. }, width)) => ranges[shown].push((lo, lo + width)),
            _ => whole[shown] = true,
        }
    });

    let read = (0..module.nodes.len())
        .map(|index| whole[index] || !ranges[index].is_empty())
        .collect();
    let unused = module
        .nodes
        .iter()
        .zip(whole)
        .zip(ranges)
        .map(|((node, whole), mut ranges)| {
            if whole {
                return false;
            }
            ranges.sort_unstable();
            let mut covered = 0;
            for (lo, hi) in ranges {
                if lo > covered {
                    return true;
                }
                covered = covered.max(hi);
            }
            covered < node.width
        })
        .collect();
    (read, unused)
}

/// How the nodes of a module print where they are read.
struct Printing {
    /// For each enum of the design, the first one that shares its `localparam`s.
    groups: Vec<EnumId>,
    /// The node each node prints as: itself, or for an alias, what its
    /// driver prints as.
    canon: Vec<NodeId>,
    /// For a temporary, the named `Wire` declared in its place.
    taker: Vec<Option<NodeId>>,
    /// For a named `Wire`, the temporary it is declared in place of.
    took: Vec<Option<NodeId>>,
    /// For a temporary, the output whose `assign` takes its operator.
    assigned: Vec<Option<usize>>,
    /// Whether each node is emitted: whether it is read.
    live: Vec<bool>,
    /// Whether each memory is emitted: whether an emitted read reads it.
    memories: Vec<bool>,
    /// How many places read each node as printed, a node that reads an
    /// operand twice counting twice.
    readers: Vec<usize>,
    /// The chains that print as a `case` statement, by their first `Mux`.
    cases: HashMap<NodeId, Case>,
    /// For each `Mul` that multiplies two extensions of one kind, the
    /// values they extend.
    products: Vec<Option<Product>>,
}

impl Printing {
    fn new(design: &Design, module: &Module, literals: &[Option<String>]) -> Self {
        let count = module.nodes.len();
        // An alias prints as its driver does. A temporary or literal equal to
        // an earlier one, by operator, width and what its operands print as,
        // prints as that one.
        let mut canon: Vec<NodeId> = (0..count as u32).map(NodeId).collect();
        let mut first: HashMap<(u32, Shared), NodeId> = HashMap::new();
        let groups = enum_groups(design);
        for &id in &module.order {
            let node = module.node(id);
            let index = id.0 as usize;
            if let NodeKind::Wire { driver } = node.kind
                && node.name.is_none()
            {
                canon[index] = canon[driver.0 as usize];
            } else if let Some(key) = shared(&groups, module, literals, id, &canon) {
                canon[index] = *first.entry((node.width, key)).or_insert(id);
            }
        }

        let products = products(module, &canon);

        // Chains are found on the nodes as they print without them, and
        // then read what their `case` statements read.
        let printing = Self::reading(module, literals, groups, canon, HashMap::new(), products);
        let cases = chains(module, literals, &printing);
        if cases.is_empty() {
            return printing;
        }
        let Self {
            groups,
            canon,
            products,
            ..
        } = printing;
        Self::reading(module, literals, groups, canon, cases, products)
    }

    /// What is emitted, taken and read when `cases` print as `case` statements.
    fn reading(
        module: &Module,
        literals: &[Option<String>],
        groups: Vec<EnumId>,
        canon: Vec<NodeId>,
        cases: HashMap<NodeId, Case>,
        products: Vec<Option<Product>>,
    ) -> Self {
        let count = module.nodes.len();
        let (live, memories) = live(module, &canon, &cases, &products);
        let mut printing = Self {
            groups,
            canon,
            taker: vec![None; count],
            took: vec![None; count],
            assigned: vec![None; count],
            live,
            memories,
            readers: vec![0; count],
            cases,
            products,
        };

        // An emitted named wire takes the temporary its driver prints as,
        // unless an earlier one took it.
        for &id in &module.order {
            let node = module.node(id);
            if let NodeKind::Wire { driver } = node.kind
                && node.name.is_some()
                && printing.live[id.0 as usize]
            {
                let temporary = printing.canon[driver.0 as usize];
                let index = temporary.0 as usize;
                if temporary_kind(module, literals, temporary) && printing.taker[index].is_none() {
                    printing.taker[index] = Some(id);
                    printing.took[id.0 as usize] = Some(temporary);
                }
            }
        }

        // An unsigned output takes the temporary its driver prints as, unless
        // a named wire or an earlier output took it.
        let mut readers = vec![0; count];
        for index in 0..count {
            let id = NodeId(index as u32);
            if printing.reads_operands(module, id) {
                for operand in printing.operands(module, id) {
                    readers[printing.canon[operand.0 as usize].0 as usize] += 1;
                }
            }
        }
        let outputs = module.outputs.iter().map(|output| output.node());
        let inputs = module
            .instances
            .iter()
            .flat_map(|instance| &instance.inputs);
        for operand in edge_operands(
            module,
            |id| printing.live[id.0 as usize],
            |index| printing.memories[index],
        )
        .into_iter()
        .chain(outputs)
        .chain(inputs.copied())
        {
            readers[printing.canon[operand.0 as usize].0 as usize] += 1;
        }
        // A signed output takes a product that nothing else reads, since
        // another reader would name the signed port.
        for (index, output) in module.outputs.iter().enumerate() {
            let temporary = printing.canon[output.node().0 as usize];
            let at = temporary.0 as usize;
            let product = printing.products[at].is_some() && readers[at] == 1;
            if (!output.signed || product)
                && temporary_kind(module, literals, temporary)
                && printing.taker[at].is_none()
                && printing.assigned[at].is_none()
                && !printing.cases.contains_key(&temporary)
            {
                printing.assigned[at] = Some(index);
            }
        }
        printing.readers = readers;
        printing
    }

    /// The node whose name a reader of `id` prints, unless it prints a
    /// literal: the node `id` prints as, or the named wire that took it.
    fn shown(&self, id: NodeId) -> NodeId {
        let canon = self.canon[id.0 as usize];
        self.taker[canon.0 as usize].unwrap_or(canon)
    }

    /// Whether `id` is emitted as itself: it is read, and it is not an alias
    /// or a duplicate.
    fn emitted(&self, id: NodeId) -> bool {
        let index = id.0 as usize;
        self.canon[index] == id && self.live[index]
    }

    /// What the Verilog of `id` reads: the operands of its node, those of
    /// its `case` statement, or the values a product's extensions extend.
    fn operands(&self, module: &Module, id: NodeId) -> Vec<NodeId> {
        operands(module, &self.cases, &self.products, id)
    }

    /// Whether the Verilog of `id` reads its operands: every emitted node
    /// except a named wire declared in its temporary's place.
    fn reads_operands(&self, module: &Module, id: NodeId) -> bool {
        let index = id.0 as usize;
        self.emitted(id)
            && !(matches!(module.node(id).kind, NodeKind::Wire { .. })
                && self.took[index].is_some())
    }
}

/// What a module declares and names after enums.
struct EnumNames {
    /// The `localparam` declarations, one per line.
    localparams: Vec<String>,
    /// Those that only the region and assertions read.
    region_localparams: Vec<String>,
    /// The tags of named values, each always a `wire` named after its value.
    tags: Vec<NodeId>,
}

/// Declares a `localparam` for each variant whose labelled constant
/// something emitted reads, and makes every labelled constant of it print
/// as its name. Names the tag of each named value `v_tag`, and each test of
/// a variant on it or on a named value without a payload `v_is_Variant`.
/// Claims the names in that order.
fn enum_names(
    design: &Design,
    module: &Module,
    printing: &Printing,
    region: &Region,
    literals: &mut [Option<String>],
    names: &mut [Option<String>],
    taken: &mut HashSet<String>,
) -> EnumNames {
    // Each labelled constant's enum, as the first enum sharing its `localparam`s, and variant.
    let variant_label = |id: NodeId| match module.node(id).label {
        Some(Label::Variant {
            enumeration,
            variant,
        }) => Some((printing.groups[enumeration.0 as usize], variant)),
        _ => None,
    };

    // The variants that something outside the region reads.
    let mut read_outside = vec![false; module.nodes.len()];
    each_read(module, printing, Some(region), |_, operand| {
        read_outside[printing.canon[operand.0 as usize].0 as usize] = true;
    });
    let mut outside: HashSet<(EnumId, u32)> = HashSet::new();

    // The variants read, by enum, in the order of each enum's first read constant.
    let mut read: Vec<(EnumId, BTreeSet<u32>)> = Vec::new();
    for index in 0..module.nodes.len() {
        let id = NodeId(index as u32);
        let Some((group, variant)) = variant_label(id) else {
            continue;
        };
        if printing.canon[index] != id || printing.readers[index] == 0 {
            continue;
        }
        if read_outside[index] {
            outside.insert((group, variant));
        }
        match read.iter_mut().find(|(other, _)| *other == group) {
            Some((_, variants)) => {
                variants.insert(variant);
            }
            None => read.push((group, BTreeSet::from([variant]))),
        }
    }

    let mut localparams = Vec::new();
    let mut region_localparams = Vec::new();
    let mut declared: HashMap<(EnumId, u32), String> = HashMap::new();
    for (group, variants) in &read {
        let enumeration = design.enumeration(*group);
        // Enums of one item with different tags tell their names apart by their arguments.
        let clash = read.iter().any(|(other, _)| {
            other != group && design.enumeration(*other).item == enumeration.item
        });
        let base = match clash {
            true => format!("{}{}", enumeration.name, enumeration.arguments),
            false => enumeration.name.to_string(),
        };
        for &variant in variants {
            let (variant_name, tag) = &enumeration.variants[variant as usize];
            let unique = fresh(taken, format!("{base}_{variant_name}"));
            let name = ident(&Symbol::from(unique.as_str())).into_owned();
            let localparam = format!(
                "localparam {}{} = {};",
                range(tag.width()),
                name.trim_end(),
                constant_literal(tag)
            );
            match outside.contains(&(*group, variant)) {
                true => localparams.push(localparam),
                false => region_localparams.push(localparam),
            }
            declared.insert((*group, variant), name);
        }
    }
    for (index, literal) in literals.iter_mut().enumerate() {
        if let Some(label) = variant_label(NodeId(index as u32))
            && let Some(name) = declared.get(&label)
        {
            *literal = Some(name.clone());
        }
    }

    // The name of a node that prints as a source name, or of the output that
    // takes it, without its escape.
    let source_name = |names: &[Option<String>], id: NodeId| {
        if let Some(output) = printing.assigned[id.0 as usize] {
            return Some(module.outputs[output].name.to_string());
        }
        let node = module.node(id);
        let named = match node.kind {
            NodeKind::Input(port) => !module.inputs[port].signed,
            _ => node.name.is_some(),
        };
        let name = names[id.0 as usize].as_deref().filter(|_| named)?;
        Some(unescaped(name).to_string())
    };
    let own_name =
        |index: usize| printing.taker[index].is_none() && printing.assigned[index].is_none();

    let mut tagged = vec![false; module.nodes.len()];
    for (index, node) in module.nodes.iter().enumerate() {
        if let Some(Label::Tag(_)) = node.label {
            tagged[printing.canon[index].0 as usize] = true;
        }
    }
    // The value each named tag is the tag of.
    let mut tags = Vec::new();
    let mut values: HashMap<NodeId, String> = HashMap::new();
    for (index, node) in module.nodes.iter().enumerate() {
        let NodeKind::Slice { value, .. } = node.kind else {
            continue;
        };
        if !tagged[index] || !own_name(index) {
            continue;
        }
        let Some(value) = source_name(names, printing.shown(value)) else {
            continue;
        };
        names[index] = Some(generated(taken, format!("{value}_tag")));
        tags.push(NodeId(index as u32));
        values.insert(NodeId(index as u32), value);
    }

    for (index, node) in module.nodes.iter().enumerate() {
        let NodeKind::Binary(BinaryOp::Eq, left, right) = node.kind else {
            continue;
        };
        if printing.canon[index].0 as usize != index || !own_name(index) {
            continue;
        }
        let canon = |id: NodeId| printing.canon[id.0 as usize];
        let (label, other) = match (variant_label(canon(left)), variant_label(canon(right))) {
            (Some(label), _) => (label, right),
            (None, Some(label)) => (label, left),
            (None, None) => continue,
        };
        let shown = printing.shown(other);
        let value = match values.get(&shown) {
            Some(value) => value.clone(),
            None => match source_name(names, shown) {
                Some(value) => value,
                None => continue,
            },
        };
        let (group, variant) = label;
        let variant = &design.enumeration(group).variants[variant as usize].0;
        names[index] = Some(generated(taken, format!("{value}_is_{variant}")));
    }

    EnumNames {
        localparams,
        region_localparams,
        tags,
    }
}

/// A chain of `Mux` nodes that prints as one `case` statement.
struct Case {
    /// The value every test compares.
    subject: NodeId,
    /// Each arm's labels, the constants its test compares the subject
    /// with, and its value, in chain order.
    arms: Vec<(Vec<NodeId>, NodeId)>,
    /// The last `otherwise`.
    default: NodeId,
}

impl Case {
    /// What the `case` statement reads: its subject, then each arm's
    /// labels and value, then its default.
    fn operands(&self) -> impl Iterator<Item = NodeId> + '_ {
        let arms = self
            .arms
            .iter()
            .flat_map(|(labels, value)| labels.iter().copied().chain([*value]));
        std::iter::once(self.subject)
            .chain(arms)
            .chain([self.default])
    }
}

/// What the Verilog of `id` reads: the operands of its node, those of its
/// `case` statement, or the values a product's extensions extend.
fn operands(
    module: &Module,
    cases: &HashMap<NodeId, Case>,
    products: &[Option<Product>],
    id: NodeId,
) -> Vec<NodeId> {
    if let Some(case) = cases.get(&id) {
        return case.operands().collect();
    }
    if let Some(product) = products[id.0 as usize] {
        return vec![product.left, product.right];
    }
    verilog_operands(module, module.node(id).kind).collect()
}

/// A `Mul` of two extensions of one kind, which prints as a multiply of
/// the values they extend: `$signed(a) * $signed(b)` or `a * b`.
#[derive(Debug, Clone, Copy)]
struct Product {
    signed: bool,
    left: NodeId,
    right: NodeId,
}

/// The product each node prints as, if it is one.
fn products(module: &Module, canon: &[NodeId]) -> Vec<Option<Product>> {
    let extension = |id: NodeId| match module.node(canon[id.0 as usize]).kind {
        NodeKind::Extend { value, signed } => Some((value, signed)),
        _ => None,
    };
    module
        .nodes
        .iter()
        .map(|node| match node.kind {
            NodeKind::Binary(BinaryOp::Mul, left, right) => {
                let (left, signed) = extension(left)?;
                let (right, right_signed) = extension(right)?;
                (signed == right_signed).then_some(Product {
                    signed,
                    left,
                    right,
                })
            }
            _ => None,
        })
        .collect()
}

/// The fewest `Mux` nodes a chain has.
const CHAIN_LENGTH: usize = 3;

/// The chains of a module, by their first `Mux`, found from the last node
/// in `order` back. A chain is at least `CHAIN_LENGTH` `Mux` nodes whose
/// selects test one value against distinct constants, each `otherwise` but
/// the last being the next `Mux`, which exactly one place reads and no
/// named wire takes. The subject doesn't print as a literal: simulators
/// never run an `always @*` block that reads no signal.
fn chains(
    module: &Module,
    literals: &[Option<String>],
    printing: &Printing,
) -> HashMap<NodeId, Case> {
    let canon = |id: NodeId| printing.canon[id.0 as usize];
    let mut linked = vec![false; module.nodes.len()];
    let mut cases = HashMap::new();
    for &head in module.order.iter().rev() {
        if linked[head.0 as usize] || !printing.emitted(head) {
            continue;
        }
        let NodeKind::Mux {
            select,
            then,
            otherwise,
        } = module.node(head).kind
        else {
            continue;
        };
        let Some((subject, labels)) = tested(module, literals, &printing.canon, select) else {
            continue;
        };
        let mut seen: HashSet<&Bits> = HashSet::new();
        if !distinct(module, &printing.canon, &labels, &mut seen) {
            continue;
        }

        let mut links = vec![head];
        let mut arms = vec![(labels, then)];
        let mut default = otherwise;
        loop {
            let next = canon(default);
            let index = next.0 as usize;
            let NodeKind::Mux {
                select,
                then,
                otherwise,
            } = module.node(next).kind
            else {
                break;
            };
            if !printing.emitted(next)
                || !temporary_kind(module, literals, next)
                || printing.readers[index] != 1
                || printing.taker[index].is_some()
            {
                break;
            }
            let Some((other, labels)) = tested(module, literals, &printing.canon, select) else {
                break;
            };
            if other != subject || !distinct(module, &printing.canon, &labels, &mut seen) {
                break;
            }
            links.push(next);
            arms.push((labels, then));
            default = otherwise;
        }

        if arms.len() < CHAIN_LENGTH {
            continue;
        }
        let arms = merged(arms, default, &printing.canon);
        if arms.is_empty() {
            continue;
        }
        for link in links {
            linked[link.0 as usize] = true;
        }
        let case = Case {
            subject,
            arms,
            default,
        };
        cases.insert(head, case);
    }
    cases
}

/// `arms` without those whose values print the same as `default`, and with
/// the arms whose values print the same as one: the first of them, with the
/// labels of the others after its own.
fn merged(
    arms: Vec<(Vec<NodeId>, NodeId)>,
    default: NodeId,
    canon: &[NodeId],
) -> Vec<(Vec<NodeId>, NodeId)> {
    let default = canon[default.0 as usize];
    let mut merged: Vec<(Vec<NodeId>, NodeId)> = Vec::new();
    let mut first: HashMap<NodeId, usize> = HashMap::new();
    for (labels, value) in arms {
        if canon[value.0 as usize] == default {
            continue;
        }
        match first.get(&canon[value.0 as usize]) {
            Some(&index) => merged[index].0.extend(labels),
            None => {
                first.insert(canon[value.0 as usize], merged.len());
                merged.push((labels, value));
            }
        }
    }
    merged
}

/// The value `select` tests and the constants it compares it with: an `Eq`
/// of a value that doesn't print as a literal and a `Const`, or an `Or` of
/// such tests of one value. The constants come in the order the `Or` reads
/// them.
fn tested(
    module: &Module,
    literals: &[Option<String>],
    canon: &[NodeId],
    select: NodeId,
) -> Option<(NodeId, Vec<NodeId>)> {
    let canon_of = |id: NodeId| canon[id.0 as usize];
    let constant = |id: NodeId| matches!(module.node(canon_of(id)).kind, NodeKind::Const(_));
    let mut subject = None;
    let mut labels = Vec::new();
    // The tests left to read, the next one last.
    let mut pending = vec![select];
    while let Some(test) = pending.pop() {
        match module.node(canon_of(test)).kind {
            NodeKind::Binary(BinaryOp::Eq, left, right) => {
                let (value, label) = match (constant(left), constant(right)) {
                    (false, true) => (canon_of(left), right),
                    (true, false) => (canon_of(right), left),
                    _ => return None,
                };
                if literals[value.0 as usize].is_some() || *subject.get_or_insert(value) != value {
                    return None;
                }
                labels.push(label);
            }
            NodeKind::Binary(BinaryOp::Or, left, right) => pending.extend([right, left]),
            _ => return None,
        }
    }
    subject.map(|subject| (subject, labels))
}

/// Whether the values of `labels` differ from each other and from `seen`,
/// which gains them.
fn distinct<'m>(
    module: &'m Module,
    canon: &[NodeId],
    labels: &[NodeId],
    seen: &mut HashSet<&'m Bits>,
) -> bool {
    labels.iter().all(|label| {
        let NodeKind::Const(constant) = module.node(canon[label.0 as usize]).kind else {
            unreachable!("a label is a constant");
        };
        seen.insert(module.constant(constant))
    })
}

/// Which nodes and memories are emitted: what an output, an instance input
/// or an assertion reads, as printed, and what an emitted node or memory
/// reads in turn. An emitted register also reads its next value, an
/// emitted sync read its address, and an emitted memory its write ports'
/// operands. A memory is emitted when an emitted read reads it.
fn live(
    module: &Module,
    canon: &[NodeId],
    cases: &HashMap<NodeId, Case>,
    products: &[Option<Product>],
) -> (Vec<bool>, Vec<bool>) {
    let mut live = vec![false; module.nodes.len()];
    let mut memories = vec![false; module.memories.len()];
    let outputs = module.outputs.iter().map(|output| output.node());
    let inputs = module
        .instances
        .iter()
        .flat_map(|instance| &instance.inputs);
    let mut stack: Vec<NodeId> = edge_operands(module, |_| false, |_| false)
        .into_iter()
        .chain(outputs)
        .chain(inputs.copied())
        .chain(attributed(module))
        .map(|operand| canon[operand.0 as usize])
        .collect();
    // A memory with attributes is emitted whatever reads it.
    for (index, memory) in module.memories.iter().enumerate() {
        if !memory.attributes.is_empty() && declared(memory) {
            memories[index] = true;
            stack.extend(write_operands(memory).map(|operand| canon[operand.0 as usize]));
        }
    }
    while let Some(id) = stack.pop() {
        if std::mem::replace(&mut live[id.0 as usize], true) {
            continue;
        }
        let node = module.node(id);
        let operands = operands(module, cases, products, id);
        let operands = operands.into_iter().chain(edge_operand(module, node));
        stack.extend(operands.map(|operand| canon[operand.0 as usize]));
        if let NodeKind::MemRead { memory, .. } = node.kind
            && declared(module.memory(memory))
            && !std::mem::replace(&mut memories[memory.0 as usize], true)
        {
            let operands = write_operands(module.memory(memory));
            stack.extend(operands.map(|operand| canon[operand.0 as usize]));
        }
    }
    (live, memories)
}

/// The nodes with Verilog attributes, which are emitted outside the
/// region whatever reads them.
fn attributed(module: &Module) -> impl Iterator<Item = NodeId> + '_ {
    let nodes = module.nodes.iter().enumerate();
    nodes
        .filter(|(_, node)| !node.attributes.is_empty())
        .map(|(index, _)| NodeId(index as u32))
}

/// What the Verilog declares inside `` `ifndef SYNTHESIS ``, besides the
/// assertions: the emitted nodes, memories and instances that no output
/// reads, directly or through hardware outside the region.
struct Region {
    nodes: Vec<bool>,
    memories: Vec<bool>,
    instances: Vec<bool>,
}

/// The region of `module`. An instance reads its inputs and an instance
/// output its instance. An instance of a module that `externs` marks, which
/// may do more than drive its outputs, and an instance with a `reset`
/// output stay outside.
fn region(design: &Design, module: &Module, printing: &Printing, externs: &[bool]) -> Region {
    let canon = |id: NodeId| printing.canon[id.0 as usize];
    let mut outside_instances: Vec<bool> = module
        .instances
        .iter()
        .map(|instance| {
            let submodule = design.module(instance.module);
            externs[instance.module.0 as usize]
                || submodule.outputs.iter().any(|port| port.reset)
                || !instance.attributes.is_empty()
        })
        .collect();
    let mut outside = vec![false; module.nodes.len()];
    let mut memories = vec![false; module.memories.len()];

    let mut stack: Vec<NodeId> = module
        .outputs
        .iter()
        .map(|output| output.node())
        .chain(
            module
                .instances
                .iter()
                .zip(&outside_instances)
                .filter(|(_, outside)| **outside)
                .flat_map(|(instance, _)| instance.inputs.iter().copied()),
        )
        .chain(attributed(module))
        .map(canon)
        .collect();
    for (index, memory) in module.memories.iter().enumerate() {
        if printing.memories[index] && !memory.attributes.is_empty() {
            memories[index] = true;
            stack.extend(write_operands(memory).map(canon));
        }
    }
    while let Some(id) = stack.pop() {
        if std::mem::replace(&mut outside[id.0 as usize], true) {
            continue;
        }
        let node = module.node(id);
        let operands = printing.operands(module, id).into_iter();
        stack.extend(operands.chain(edge_operand(module, node)).map(canon));
        match node.kind {
            NodeKind::MemRead { memory, .. }
                if declared(module.memory(memory))
                    && !std::mem::replace(&mut memories[memory.0 as usize], true) =>
            {
                stack.extend(write_operands(module.memory(memory)).map(canon));
            }
            NodeKind::InstanceOutput { instance, .. }
                if !std::mem::replace(&mut outside_instances[instance.0 as usize], true) =>
            {
                let inputs = &module.instances[instance.0 as usize].inputs;
                stack.extend(inputs.iter().copied().map(canon));
            }
            _ => {}
        }
    }

    // An instance's outputs are declared where it is, which they are wired to.
    for (instance, &stays) in module.instances.iter().zip(&outside_instances) {
        if stays {
            for &output in &instance.outputs {
                outside[output.0 as usize] = true;
            }
        }
    }

    Region {
        nodes: (0..module.nodes.len())
            .map(|index| printing.emitted(NodeId(index as u32)) && !outside[index])
            .collect(),
        memories: (0..module.memories.len())
            .map(|index| printing.memories[index] && !memories[index])
            .collect(),
        instances: outside_instances.iter().map(|&outside| !outside).collect(),
    }
}

/// Calls `each` with every operand the Verilog reads, and the node that
/// reads it where a node does. With `region`, only readers outside it
/// count, so assertions don't.
fn each_read(
    module: &Module,
    printing: &Printing,
    region: Option<&Region>,
    mut each: impl FnMut(Option<NodeId>, NodeId),
) {
    let outside = |inside: &[bool], index: usize| region.is_none() || !inside[index];
    let nodes = region.map_or(&[][..], |region| &region.nodes);
    let memories = region.map_or(&[][..], |region| &region.memories);
    let instances = region.map_or(&[][..], |region| &region.instances);

    for (index, node) in module.nodes.iter().enumerate() {
        let id = NodeId(index as u32);
        if !outside(nodes, index) {
            continue;
        }
        if printing.reads_operands(module, id) {
            for operand in printing.operands(module, id) {
                each(Some(id), operand);
            }
        }
        if printing.live[index]
            && let Some(operand) = edge_operand(module, node)
        {
            each(None, operand);
        }
    }
    if region.is_none() {
        for assertion in &module.assertions {
            each(None, assertion.condition);
            for &(node, _) in &assertion.path {
                each(None, node);
            }
        }
    }
    for (index, memory) in module.memories.iter().enumerate() {
        if printing.memories[index] && outside(memories, index) {
            for operand in write_operands(memory) {
                each(None, operand);
            }
        }
    }
    for output in &module.outputs {
        each(None, output.node());
    }
    for (index, instance) in module.instances.iter().enumerate() {
        if outside(instances, index) {
            for &input in &instance.inputs {
                each(None, input);
            }
        }
    }
}

/// What makes two nodes print as one: the value of a constant, the
/// variant of an enum a labelled constant holds the tag of, poison, or an
/// operator over what its operands print as.
#[derive(PartialEq, Eq, Hash)]
enum Shared {
    Const(Bits),
    Variant(EnumId, u32),
    Poison,
    Operator(NodeKind),
}

/// For each enum of `design`, the first enum that shares its `localparam`s:
/// the same item with the same variants and tags.
fn enum_groups(design: &Design) -> Vec<EnumId> {
    let mut groups: Vec<EnumId> = Vec::with_capacity(design.enums.len());
    for (index, enumeration) in design.enums.iter().enumerate() {
        let first = (0..index).find(|&other| {
            let other = &design.enums[other];
            other.item == enumeration.item && other.variants == enumeration.variants
        });
        groups.push(EnumId(first.unwrap_or(index) as u32));
    }
    groups
}

/// The key under which `id` prints as the first node with the same key and
/// width, or `None` for a node that prints as itself: one with a source
/// name, and every node but a temporary and a literal. A sync read stays
/// apart, since each has its own address register.
fn shared(
    groups: &[EnumId],
    module: &Module,
    literals: &[Option<String>],
    id: NodeId,
    canon: &[NodeId],
) -> Option<Shared> {
    let node = module.node(id);
    if node.name.is_some() {
        return None;
    }
    match node.kind {
        NodeKind::Const(_)
            if let Some(Label::Variant {
                enumeration,
                variant,
            }) = node.label =>
        {
            Some(Shared::Variant(groups[enumeration.0 as usize], variant))
        }
        NodeKind::Const(constant) => Some(Shared::Const(module.constant(constant).clone())),
        _ if literals[id.0 as usize].is_some() => Some(Shared::Poison),
        NodeKind::MemRead {
            kind: ReadKind::Sync(_),
            ..
        } => None,
        kind if temporary_kind(module, literals, id) => {
            let operand = |operand: NodeId| canon[operand.0 as usize];
            let key = match with_operands(kind, operand) {
                // The order of a commutative operator's operands changes nothing.
                NodeKind::Binary(op, left, right) if commutative(op) && right.0 < left.0 => {
                    NodeKind::Binary(op, right, left)
                }
                key => key,
            };
            Some(Shared::Operator(key))
        }
        _ => None,
    }
}

/// Whether `a op b` equals `b op a`.
fn commutative(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Xor
            | BinaryOp::Add
            | BinaryOp::Mul
            | BinaryOp::Eq
            | BinaryOp::Ne
    )
}

/// `kind` with each combinational operand replaced by `f` of it.
fn with_operands(kind: NodeKind, f: impl Fn(NodeId) -> NodeId) -> NodeKind {
    match kind {
        NodeKind::Not(operand) => NodeKind::Not(f(operand)),
        NodeKind::Reduce(op, operand) => NodeKind::Reduce(op, f(operand)),
        NodeKind::Binary(op, left, right) => NodeKind::Binary(op, f(left), f(right)),
        NodeKind::Extend { value, signed } => NodeKind::Extend {
            value: f(value),
            signed,
        },
        NodeKind::Slice { value, lo } => NodeKind::Slice {
            value: f(value),
            lo,
        },
        NodeKind::Shift {
            kind,
            value,
            amount,
        } => NodeKind::Shift {
            kind,
            value: f(value),
            amount: f(amount),
        },
        NodeKind::Concat { high, low } => NodeKind::Concat {
            high: f(high),
            low: f(low),
        },
        NodeKind::Repeat(operand) => NodeKind::Repeat(f(operand)),
        NodeKind::Reverse(operand) => NodeKind::Reverse(f(operand)),
        NodeKind::Mux {
            select,
            then,
            otherwise,
        } => NodeKind::Mux {
            select: f(select),
            then: f(then),
            otherwise: f(otherwise),
        },
        NodeKind::Wire { driver } => NodeKind::Wire { driver: f(driver) },
        NodeKind::MemRead {
            memory,
            address,
            kind: ReadKind::Async,
        } => NodeKind::MemRead {
            memory,
            address: f(address),
            kind: ReadKind::Async,
        },
        NodeKind::Reg {
            domain,
            init,
            next,
            reset,
        } => NodeKind::Reg {
            domain,
            init,
            next,
            reset: reset.map(&f),
        },
        NodeKind::Input(_)
        | NodeKind::Const(_)
        | NodeKind::Poison
        | NodeKind::Reset(_)
        | NodeKind::InstanceOutput { .. }
        | NodeKind::MemRead { .. } => kind,
    }
}

/// Whether `id` is a temporary: a node without a source name that is
/// declared with an operator. A sync read is not one, since it holds a
/// register.
fn temporary_kind(module: &Module, literals: &[Option<String>], id: NodeId) -> bool {
    let node = module.node(id);
    node.name.is_none()
        && literals[id.0 as usize].is_none()
        && match node.kind {
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Reset(_)
            | NodeKind::Wire { .. }
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. }
            | NodeKind::MemRead {
                kind: ReadKind::Sync(_),
                ..
            } => false,
            NodeKind::MemRead {
                kind: ReadKind::Async,
                ..
            }
            | NodeKind::Not(_)
            | NodeKind::Reduce(..)
            | NodeKind::Binary(..)
            | NodeKind::Extend { .. }
            | NodeKind::Slice { .. }
            | NodeKind::Shift { .. }
            | NodeKind::Concat { .. }
            | NodeKind::Repeat(_)
            | NodeKind::Reverse(_)
            | NodeKind::Mux { .. } => true,
        }
}

/// The literal each node prints as where it is read: a constant, poison, or
/// a read from a memory that is not declared. `None` for every other node.
fn literals(module: &Module) -> Vec<Option<String>> {
    let poison = |width: u32| format!("{{{width}{{1'bx}}}}");
    module
        .nodes
        .iter()
        .map(|node| match node.kind {
            NodeKind::Const(constant) => Some(constant_literal(module.constant(constant))),
            NodeKind::Poison => Some(poison(node.width)),
            NodeKind::MemRead { memory, .. } if !declared(module.memory(memory)) => {
                Some(poison(node.width))
            }
            _ => None,
        })
        .collect()
}

/// The operand `node` prints a select of: a slice's value, the operand of a
/// reversal wider than one bit, or a sign-extended value wider than one bit.
fn selected(module: &Module, node: &Node) -> Option<NodeId> {
    match node.kind {
        NodeKind::Slice { value, .. } => Some(value),
        NodeKind::Reverse(value) if node.width > 1 => Some(value),
        NodeKind::Extend {
            value,
            signed: true,
        } if module.node(value).width > 1 => Some(value),
        _ => None,
    }
}

/// Which literal nodes are declared as a `wire`, because a select reads them.
/// Verilog selects bits only from a name.
fn select_bases(module: &Module, literals: &[Option<String>], printing: &Printing) -> Vec<bool> {
    let mut bases = vec![false; module.nodes.len()];
    for (index, node) in module.nodes.iter().enumerate() {
        if printing.reads_operands(module, NodeId(index as u32))
            && let Some(value) = selected(module, node)
        {
            let canon = printing.canon[value.0 as usize].0 as usize;
            if literals[canon].is_some() {
                bases[canon] = true;
            }
        }
    }
    bases
}

/// The most copies of a constant Verilator takes in one replication
/// without a report.
const REPLICATION_LIMIT: u32 = 8192;

/// The copies in the replication `node` prints as, if it prints as one.
fn replicated(module: &Module, node: &Node) -> Option<u32> {
    match node.kind {
        NodeKind::Poison => Some(node.width),
        NodeKind::Repeat(value) => Some(node.width / module.node(value).width),
        NodeKind::Extend {
            value,
            signed: true,
        } => {
            let source = module.node(value).width;
            Some(match source {
                1 => node.width,
                _ => node.width - source,
            })
        }
        _ => None,
    }
}

/// Marks, in an expression's text, an ordering comparison that Verilator
/// reports as `CMPCONST`. `waive_orderings` replaces it with the pragmas.
const LIMITED: char = '\u{1}';

/// The same for `UNSIGNED`.
const UNSIGNED: char = '\u{2}';

/// Marks an ordering comparison that Verilator may report as `CMPCONST`.
const MAYBE_LIMITED: char = '\u{3}';

/// The same for `UNSIGNED`.
const MAYBE_UNSIGNED: char = '\u{4}';

/// Every mark.
const MARKS: [char; 4] = [LIMITED, UNSIGNED, MAYBE_LIMITED, MAYBE_UNSIGNED];

/// What follows each pragma of a waiver for a report Verilator may make.
const MAYBE: &str = " // may be constant";

/// The columns `text` takes once its marks are gone.
fn columns(text: &str) -> usize {
    text.len() - text.matches(MARKS).count()
}

/// Puts each line that holds a marked comparison between the pragmas of
/// its kinds, indented as the line is, and removes the marks. A kind that
/// the line only may be reported for has `MAYBE` after its pragmas.
fn waive_orderings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if !line.contains(MARKS) {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let kinds = [
            (LIMITED, MAYBE_LIMITED, "CMPCONST"),
            (UNSIGNED, MAYBE_UNSIGNED, "UNSIGNED"),
        ];
        let kinds = kinds.map(|(sure, maybe, kind)| match line.contains(sure) {
            true => Some((kind, "")),
            false => line.contains(maybe).then_some((kind, MAYBE)),
        });
        let indent = &line[..line.len() - line.trim_start().len()];
        for (kind, note) in kinds.iter().flatten() {
            writeln!(out, "{indent}/* verilator lint_off {kind} */{note}").unwrap();
        }
        writeln!(out, "{}", line.replace(MARKS, "")).unwrap();
        for (kind, note) in kinds.iter().rev().flatten() {
            writeln!(out, "{indent}/* verilator lint_on {kind} */{note}").unwrap();
        }
    }
    out
}

/// How sure a report of Verilator's is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    /// Verilator makes it.
    Sure,
    /// Verilator makes it if it folds an operand that could fold.
    Maybe,
}

/// What Verilator reports an unsigned ordering comparison as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Proved {
    /// An operand is all ones: `CMPCONST`.
    limited: Option<Report>,
    /// An operand is zero and Verilator does not fold the other one: `UNSIGNED`.
    unsigned: Option<Report>,
}

/// The bits of a value that are the same whatever the module's ports,
/// registers, memories and instances hold.
#[derive(Clone)]
struct Known {
    /// Which bits are known.
    mask: Bits,
    /// Their values, with 0 for every other bit.
    value: Bits,
}

impl Known {
    /// What is known of a mux from its select and its arms.
    fn selected(select: &Known, then: &Known, otherwise: &Known) -> Known {
        match select.full() {
            true if select.value.is_zero() => otherwise.clone(),
            true => then.clone(),
            false => {
                let agree = then.value.xor(&otherwise.value).not();
                let mask = then.mask.and(&otherwise.mask).and(&agree);
                Known::masked(mask, &then.value)
            }
        }
    }

    fn none(width: u32) -> Self {
        Self {
            mask: Bits::zero(width),
            value: Bits::zero(width),
        }
    }

    fn all(value: Bits) -> Self {
        Self {
            mask: Bits::zero(value.width()).not(),
            value,
        }
    }

    fn bool(value: bool) -> Self {
        Self::all(Bits::from_bool(value))
    }

    fn width(&self) -> u32 {
        self.mask.width()
    }

    /// Whether every bit is known.
    fn full(&self) -> bool {
        self.mask.count_ones() == self.width()
    }

    fn zero(&self) -> bool {
        self.full() && self.value.is_zero()
    }

    fn ones(&self) -> bool {
        self.full() && self.value.count_ones() == self.width()
    }

    /// The bits of `mask`, with the values `value` has there.
    fn masked(mask: Bits, value: &Bits) -> Self {
        Self {
            value: value.and(&mask),
            mask,
        }
    }
}

/// How many bits of `known`, from bit 0 up, are known without a gap.
fn prefix(known: &Known) -> u32 {
    (0..known.width())
        .take_while(|&bit| known.mask.bit(bit))
        .count() as u32
}

/// The unsigned ordering comparisons of `module` that Verilator proves
/// constant, by node, and why. It folds inside one expression, which this
/// does as far as the operators below go, and through a declared value that
/// folds to a constant. Any other declared value it takes as unknown, so
/// `inside` says which values print inside their reader.
fn proved_orderings(
    module: &Module,
    printing: &Printing,
    inside: &dyn Fn(NodeId) -> bool,
) -> HashMap<NodeId, Proved> {
    let mut proved = HashMap::new();
    let orders = |node: &Node| {
        matches!(
            node.kind,
            NodeKind::Binary(BinaryOp::LtU | BinaryOp::LeU, ..)
        )
    };
    if !module.nodes.iter().any(orders) {
        return proved;
    }

    let count = module.nodes.len();
    let mut known: Vec<Option<Known>> = vec![None; count];
    // Whether Verilator folds each node to a constant. It folds an operator
    // over constants and the operators one operand decides, but it follows
    // no single bit, so this holds for fewer nodes than have every bit known.
    let mut folded = vec![false; count];
    // The node each node always equals: what it prints as, a wire's value,
    // or the other operand of an operator that leaves it unchanged.
    let mut same: Vec<NodeId> = printing.canon.clone();
    // The complement of a node, by the nodes they always equal.
    let mut inverse: HashMap<NodeId, NodeId> = HashMap::new();
    // The declared values that are no constant, which Verilator looks no
    // further into.
    let mut unknown = vec![false; count];
    // Whether Verilator could fold each node to a constant: its expression,
    // down to the declared values it reads, holds a constant, a declared
    // value that could fold, or the same declared value twice.
    let mut could = vec![false; count];
    let repeats = |root: NodeId| {
        let mut leaves: Vec<NodeId> = Vec::new();
        let mut pending: Vec<NodeId> = verilog_operands(module, module.node(root).kind).collect();
        while let Some(operand) = pending.pop() {
            let canon = printing.canon[operand.0 as usize];
            let kind = module.node(canon).kind;
            if matches!(kind, NodeKind::Const(_)) {
                continue;
            }
            if inside(canon) {
                pending.extend(verilog_operands(module, kind));
            } else if leaves.contains(&canon) {
                return true;
            } else {
                leaves.push(canon);
            }
        }
        false
    };
    for &id in &module.order {
        // What it prints as may equal another node by now.
        let shown = same[id.0 as usize];
        same[id.0 as usize] = same[shown.0 as usize];
        let node = module.node(id);
        let width = node.width;
        let of = |operand: NodeId| {
            let found = known[operand.0 as usize].clone();
            found.unwrap_or_else(|| Known::none(module.node(operand).width))
        };
        let equal = |a: NodeId, b: NodeId| same[a.0 as usize] == same[b.0 as usize];
        let ones = || Bits::zero(width).not();
        // The low `count` bits as zeros, and no other bit.
        let low_zeros = |count: u32| match count {
            0 => Known::none(width),
            count if count >= width => Known::all(Bits::zero(width)),
            count => Known::masked(ones().shl(count).not(), &Bits::zero(width)),
        };
        // What the node a node always equals is computed with, where
        // Verilator sees that.
        let kind = |operand: NodeId| {
            let shown = same[operand.0 as usize];
            (!unknown[shown.0 as usize]).then(|| module.node(shown).kind)
        };
        // An operator that leaves a mux unchanged has Verilator visit the
        // mux again. Only then does an arm that selects on the same value
        // again take the same side again.
        let again = |operand: NodeId| {
            let Some(NodeKind::Mux {
                select,
                mut then,
                mut otherwise,
            }) = kind(operand)
            else {
                return of(operand);
            };
            if let Some(NodeKind::Mux {
                select: inner,
                then: taken,
                ..
            }) = kind(then)
                && equal(inner, select)
            {
                then = taken;
            }
            if let Some(NodeKind::Mux {
                select: inner,
                otherwise: taken,
                ..
            }) = kind(otherwise)
                && equal(inner, select)
            {
                otherwise = taken;
            }
            Known::selected(&of(select), &of(then), &of(otherwise))
        };
        let mut alias = None;
        let mut inverts = None;
        let value = match node.kind {
            NodeKind::Const(constant) => Known::all(module.constant(constant).clone()),
            NodeKind::Wire { driver } => {
                alias = Some(driver);
                of(driver)
            }
            NodeKind::Not(operand) => {
                inverts = Some(operand);
                let operand = of(operand);
                Known::masked(operand.mask.clone(), &operand.value.not())
            }
            NodeKind::Reduce(op, operand) => {
                let operand = of(operand);
                let result = match op {
                    ReduceOp::And if !operand.mask.and(&operand.value.not()).is_zero() => {
                        Some(false)
                    }
                    ReduceOp::Or if !operand.value.is_zero() => Some(true),
                    _ if !operand.full() => None,
                    ReduceOp::And => Some(operand.ones()),
                    ReduceOp::Or => Some(false),
                    ReduceOp::Xor => Some(operand.value.count_ones() % 2 == 1),
                };
                result.map_or_else(|| Known::none(1), Known::bool)
            }
            NodeKind::Extend {
                value: operand,
                signed,
            } => {
                let operand = of(operand);
                let mut mask = operand.mask.extend(width, signed);
                if !signed {
                    mask = mask.or(&Bits::zero(operand.width()).not().extend(width, false).not());
                }
                Known {
                    mask,
                    value: operand.value.extend(width, signed),
                }
            }
            NodeKind::Slice { value: operand, lo } => {
                if module.node(operand).width == width {
                    alias = Some(operand);
                }
                let operand = of(operand);
                Known {
                    mask: operand.mask.slice(lo, width),
                    value: operand.value.slice(lo, width),
                }
            }
            NodeKind::Concat { high, low } => {
                // The two halves of one value, put together again.
                if let Some(NodeKind::Slice { value: upper, lo }) = kind(high)
                    && let Some(NodeKind::Slice {
                        value: lower,
                        lo: 0,
                    }) = kind(low)
                    && equal(upper, lower)
                    && lo == module.node(low).width
                    && module.node(upper).width == width
                {
                    alias = Some(upper);
                }
                let (high, low) = (of(high), of(low));
                Known {
                    mask: Bits::concat(&high.mask, &low.mask),
                    value: Bits::concat(&high.value, &low.value),
                }
            }
            NodeKind::Repeat(operand) => {
                let operand = of(operand);
                let copies = width / operand.width();
                Known {
                    mask: operand.mask.repeat(copies),
                    value: operand.value.repeat(copies),
                }
            }
            NodeKind::Reverse(operand) => {
                let operand = of(operand);
                Known {
                    mask: operand.mask.reverse(),
                    value: operand.value.reverse(),
                }
            }
            NodeKind::Shift {
                kind,
                value: operand,
                amount,
            } => {
                let shifted = operand;
                let (operand, amount) = (of(operand), of(amount));
                let arithmetic = kind == ShiftKind::RightArithmetic;
                let amount = amount.full().then(|| amount.value.to_u32());
                match amount {
                    _ if operand.zero() => operand,
                    None => Known::none(width),
                    Some(Some(0)) => {
                        alias = Some(shifted);
                        operand
                    }
                    Some(Some(amount)) if amount < width => match kind {
                        ShiftKind::Left => Known {
                            mask: operand.mask.shl(amount).or(&ones().shl(amount).not()),
                            value: operand.value.shl(amount),
                        },
                        ShiftKind::RightLogical => Known {
                            mask: operand.mask.lshr(amount).or(&ones().lshr(amount).not()),
                            value: operand.value.lshr(amount),
                        },
                        ShiftKind::RightArithmetic => Known {
                            mask: operand.mask.ashr(amount),
                            value: operand.value.ashr(amount),
                        },
                    },
                    // Every bit is shifted out.
                    Some(_) if !arithmetic => Known::all(Bits::zero(width)),
                    Some(_) if operand.mask.bit(width - 1) => {
                        Known::all(Bits::from_bool(operand.value.bit(width - 1)).repeat(width))
                    }
                    Some(_) => Known::none(width),
                }
            }
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => {
                if of(select).full() {
                    alias = Some(match of(select).value.is_zero() {
                        true => otherwise,
                        false => then,
                    });
                } else if equal(then, otherwise) {
                    alias = Some(then);
                }
                Known::selected(&of(select), &of(then), &of(otherwise))
            }
            NodeKind::Binary(op, left, right) => {
                let (a, b) = (of(left), of(right));
                let both = a.full() && b.full();
                let sized = a.width() == width && b.width() == width;
                let bool = |value: Option<bool>| value.map_or_else(|| Known::none(1), Known::bool);
                match op {
                    BinaryOp::And => {
                        let (a, b) = match (a.ones(), b.ones()) {
                            (true, _) => {
                                alias = Some(right);
                                (a, again(right))
                            }
                            (_, true) => {
                                alias = Some(left);
                                (again(left), b)
                            }
                            _ => {
                                if equal(left, right) {
                                    alias = Some(left);
                                }
                                (a, b)
                            }
                        };
                        let zeros = |x: &Known| x.mask.and(&x.value.not());
                        let mask = a.mask.and(&b.mask).or(&zeros(&a)).or(&zeros(&b));
                        Known::masked(mask, &a.value.and(&b.value))
                    }
                    BinaryOp::Or | BinaryOp::Xor | BinaryOp::Add | BinaryOp::Sub
                        if a.zero() && op != BinaryOp::Sub =>
                    {
                        alias = Some(right);
                        again(right)
                    }
                    BinaryOp::Or | BinaryOp::Xor | BinaryOp::Add | BinaryOp::Sub if b.zero() => {
                        alias = Some(left);
                        again(left)
                    }
                    BinaryOp::Or => {
                        if equal(left, right) {
                            alias = Some(left);
                        }
                        let mask = a.mask.and(&b.mask).or(&a.value).or(&b.value);
                        Known::masked(mask, &a.value.or(&b.value))
                    }
                    BinaryOp::Xor | BinaryOp::Sub if equal(left, right) => {
                        Known::all(Bits::zero(width))
                    }
                    BinaryOp::Xor => {
                        if a.ones() {
                            inverts = Some(right);
                        } else if b.ones() {
                            inverts = Some(left);
                        }
                        Known::masked(a.mask.and(&b.mask), &a.value.xor(&b.value))
                    }
                    BinaryOp::Add if equal(left, right) && !both => low_zeros(1),
                    BinaryOp::Add | BinaryOp::Sub => {
                        // No carry reaches the low bits that both have.
                        let low = prefix(&a).min(prefix(&b));
                        let result = match op {
                            BinaryOp::Add => a.value.add(&b.value),
                            _ => a.value.sub(&b.value),
                        };
                        match low {
                            0 => Known::none(width),
                            low if low >= width => Known::all(result),
                            low => Known::masked(ones().shl(low).not(), &result),
                        }
                    }
                    BinaryOp::Mul if both && sized => Known::all(a.value.mul(&b.value)),
                    // A product ends in the zeros its operands end in.
                    // A constant factor has Verilator visit the other again.
                    BinaryOp::Mul => {
                        let (a, b) = match (a.full(), b.full()) {
                            (true, _) => (a, again(right)),
                            (_, true) => (again(left), b),
                            _ => (a, b),
                        };
                        let zeros = |x: &Known| x.mask.and(&x.value.not());
                        let ends = |x: &Known| prefix(&Known::masked(zeros(x), &ones()));
                        low_zeros(ends(&a).saturating_add(ends(&b)))
                    }
                    BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS
                        if a.zero() =>
                    {
                        a
                    }
                    BinaryOp::RemU if b.full() && b.value.to_u32() == Some(1) => {
                        Known::all(Bits::zero(width))
                    }
                    BinaryOp::DivU | BinaryOp::DivS if both && !b.value.is_zero() => {
                        Known::all(a.value.div(&b.value, op == BinaryOp::DivS))
                    }
                    BinaryOp::RemU | BinaryOp::RemS if both && !b.value.is_zero() => {
                        Known::all(a.value.rem(&b.value, op == BinaryOp::RemS))
                    }
                    BinaryOp::Eq | BinaryOp::Ne => {
                        let differ = !a.mask.and(&b.mask).and(&a.value.xor(&b.value)).is_zero();
                        let equal = match differ {
                            true => Some(false),
                            false => (both || equal(left, right)).then_some(true),
                        };
                        bool(equal.map(|equal| equal == (op == BinaryOp::Eq)))
                    }
                    BinaryOp::LtU | BinaryOp::LeU => {
                        // `a < b` is false and `a <= b` is true where an
                        // operand is at the end of its range.
                        let strict = op == BinaryOp::LtU;
                        let (limited, unsigned, other) = match strict {
                            true => (a.ones(), b.zero(), left),
                            false => (b.ones(), a.zero(), right),
                        };
                        // The operand that is zero for `UNSIGNED`. The other
                        // one is all ones for `CMPCONST`.
                        let low = match strict {
                            true => right,
                            false => left,
                        };
                        // Whether Verilator may find an operand constant
                        // where this does not, or the other way around.
                        let plain = |operand: NodeId| {
                            let shown = module.node(same[operand.0 as usize]);
                            matches!(shown.kind, NodeKind::Const(_))
                        };
                        let may_fold = |operand: NodeId, ones: bool| {
                            let found = of(operand);
                            // A constant it is not, whatever Verilator folds.
                            let other = found.full() && found.ones() != ones;
                            let canon = printing.canon[operand.0 as usize];
                            !plain(operand)
                                && !other
                                && (could[operand.0 as usize] || (inside(canon) && repeats(canon)))
                        };
                        let report = Proved {
                            limited: match limited {
                                true => Some(Report::Sure),
                                false => may_fold(other, true).then_some(Report::Maybe),
                            },
                            unsigned: match unsigned {
                                true if !limited && !folded[other.0 as usize] => Some(Report::Sure),
                                true => (!plain(other)).then_some(Report::Maybe),
                                false => may_fold(low, false).then_some(Report::Maybe),
                            },
                        };
                        if report.limited.is_some() || report.unsigned.is_some() {
                            proved.insert(id, report);
                        }
                        bool(if limited || unsigned || equal(left, right) {
                            Some(!strict)
                        } else if both {
                            let less = a.value.lt_unsigned(&b.value);
                            Some(less || (!strict && a.value == b.value))
                        } else {
                            None
                        })
                    }
                    BinaryOp::LtS | BinaryOp::LeS => {
                        let strict = op == BinaryOp::LtS;
                        bool(if equal(left, right) {
                            Some(!strict)
                        } else if both {
                            let less = a.value.lt_signed(&b.value);
                            Some(less || (!strict && a.value == b.value))
                        } else {
                            None
                        })
                    }
                    _ => Known::none(width),
                }
            }
            NodeKind::Input(_)
            | NodeKind::Poison
            | NodeKind::Reset(_)
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. }
            | NodeKind::MemRead { .. } => Known::none(width),
        };
        let is = |operand: NodeId| folded[operand.0 as usize];
        let zero = |operand: NodeId| is(operand) && of(operand).zero();
        let ones = |operand: NodeId| is(operand) && of(operand).ones();
        let masks = |mask: NodeId, operand: NodeId| {
            let shown = same[operand.0 as usize];
            is(mask)
                && !unknown[shown.0 as usize]
                && matches!(
                    module.node(shown).kind,
                    NodeKind::Mux { then, otherwise, .. } if is(then) && is(otherwise)
                )
        };
        // Whether one operand, or two equal ones, decide the value.
        let decided = match node.kind {
            NodeKind::Const(_) => true,
            NodeKind::Binary(op, left, right) => match op {
                // Verilator moves a constant mask into a mux of constants.
                BinaryOp::And if masks(left, right) || masks(right, left) => true,
                BinaryOp::And | BinaryOp::Mul => zero(left) || zero(right),
                BinaryOp::Or => ones(left) || ones(right),
                BinaryOp::Add => false,
                BinaryOp::Xor
                | BinaryOp::Sub
                | BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::LtS
                | BinaryOp::LeS => equal(left, right),
                BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemS => zero(left),
                BinaryOp::RemU => zero(left) || (is(right) && of(right).value.to_u32() == Some(1)),
                BinaryOp::LtU => equal(left, right) || ones(left) || zero(right),
                BinaryOp::LeU => equal(left, right) || zero(left) || ones(right),
            },
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => match is(select) {
                true if of(select).value.is_zero() => is(otherwise),
                true => is(then),
                false => is(then) && is(otherwise) && of(then).value == of(otherwise).value,
            },
            NodeKind::Shift {
                kind,
                value: operand,
                amount,
            } => {
                let out = is(amount)
                    && of(amount)
                        .value
                        .to_u32()
                        .is_none_or(|amount| amount >= width);
                zero(operand) || (out && kind != ShiftKind::RightArithmetic)
            }
            _ => false,
        };
        let mut operands = verilog_operands(module, node.kind).peekable();
        let constant = operands.peek().is_some() && operands.all(is);
        let folds = value.full() && (decided || constant);

        // A declared value that is no constant is all Verilator sees of it.
        let canon = printing.canon[id.0 as usize];
        let declared = !inside(canon) && !matches!(node.kind, NodeKind::Const(_));
        could[id.0 as usize] = matches!(node.kind, NodeKind::Const(_))
            || value.full()
            || verilog_operands(module, node.kind).any(|operand| could[operand.0 as usize])
            || (declared && repeats(canon));
        if declared && !value.full() {
            same[id.0 as usize] = canon;
            unknown[id.0 as usize] = true;
            unknown[canon.0 as usize] = true;
            known[id.0 as usize] = Some(Known::none(width));
            continue;
        }

        if same[id.0 as usize] == id {
            if let Some(operand) = inverts {
                let operand = same[operand.0 as usize];
                match inverse.get(&operand) {
                    Some(&complement) => alias = Some(complement),
                    None => {
                        inverse.insert(operand, id);
                        inverse.insert(id, operand);
                    }
                }
            }
            if let Some(alias) = alias {
                same[id.0 as usize] = same[alias.0 as usize];
            }
        }
        known[id.0 as usize] = Some(value);
        folded[id.0 as usize] = folds;
    }
    proved
}

/// The most columns a line holds while a nested temporary in it can go on a
/// wire of its own.
const LINE_LIMIT: usize = 100;

/// Which temporaries print inside their reader.
struct Nesting {
    /// Whether each temporary prints inside the one place that reads it.
    nested: Vec<bool>,
    /// Whether each nested `ShrU` prints as a bit select of its value inside
    /// the one-bit `Slice` of its bit 0 that reads it: `x[i]`.
    bit_select: Vec<bool>,
}

/// Which emitted temporaries nest: those that exactly one place reads,
/// that no named wire or output takes, and whose reader doesn't need a
/// name. A select needs its base to be a name, a sensitivity list a
/// register's own reset, and an instance connection its value.
fn nesting(
    design: &Design,
    module: &Module,
    literals: &[Option<String>],
    printing: &Printing,
) -> Nesting {
    let count = module.nodes.len();
    let canon = |id: NodeId| printing.canon[id.0 as usize].0 as usize;
    let mut nested: Vec<bool> = (0..count)
        .map(|index| {
            let id = NodeId(index as u32);
            printing.emitted(id)
                && temporary_kind(module, literals, id)
                && !printing.cases.contains_key(&id)
                && printing.products[index].is_none()
                && printing.readers[index] == 1
                && printing.taker[index].is_none()
                && printing.assigned[index].is_none()
        })
        .collect();

    // A shift whose only reader is a one-bit slice of its bit 0 prints as
    // `x[i]` when the values of `i` are exactly the bits of `x`. A narrower
    // `x` would read as `x` where the shift gives 0, and a wider one needs a
    // wider index.
    let mut bit_select = vec![false; count];
    for (index, node) in module.nodes.iter().enumerate() {
        if let NodeKind::Slice { value, lo: 0 } = node.kind
            && node.width == 1
            && printing.reads_operands(module, NodeId(index as u32))
            && let shift = canon(value)
            && nested[shift]
            && let NodeKind::Shift {
                kind: ShiftKind::RightLogical,
                value: x,
                amount,
            } = module.nodes[shift].kind
            && literals[canon(x)].is_none()
            && spans(module.node(amount).width, module.node(x).width)
        {
            bit_select[shift] = true;
        }
    }

    for (index, node) in module.nodes.iter().enumerate() {
        if !printing.reads_operands(module, NodeId(index as u32)) {
            continue;
        }
        if let Some(value) = selected(module, node) {
            let value = canon(value);
            match module.nodes[value].kind {
                NodeKind::Shift { value: x, .. } if bit_select[value] => nested[canon(x)] = false,
                _ => nested[value] = false,
            }
        }
        if let NodeKind::Reg { reset, .. } = node.kind
            && let OwnReset::Node(reset) = own_reset(module, reset)
        {
            nested[canon(reset)] = false;
        }
    }

    // An async memory read inside a `case` block would make Icarus's `@*`
    // sensitive to every word of the memory, which `-Wall` reports.
    for case in printing.cases.values() {
        let mut pending: Vec<usize> = case.operands().map(canon).collect();
        while let Some(index) = pending.pop() {
            if !nested[index] {
                continue;
            }
            let kind = module.nodes[index].kind;
            if let NodeKind::MemRead {
                kind: ReadKind::Async,
                ..
            } = kind
            {
                nested[index] = false;
            } else {
                pending.extend(verilog_operands(module, kind).map(canon));
            }
        }
    }

    // The conversion at a signed input is a wire, which takes an expression.
    for instance in &module.instances {
        let ports = &design.module(instance.module).inputs;
        for (port, &value) in ports.iter().zip(&instance.inputs) {
            if !port.signed {
                nested[canon(value)] = false;
            }
        }
    }

    Nesting { nested, bit_select }
}

/// Whether the values of an index of `index` bits are exactly the bits of a
/// value of `width` bits.
fn spans(index: u32, width: u32) -> bool {
    index < 32 && 1u64 << index == u64::from(width)
}

/// An operator that prints between its operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Infix {
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Shl,
    Shr,
    Lt,
    Le,
    Eq,
    Ne,
    And,
    Xor,
    Or,
}

impl Infix {
    fn of(op: BinaryOp) -> Self {
        match op {
            BinaryOp::And => Self::And,
            BinaryOp::Or => Self::Or,
            BinaryOp::Xor => Self::Xor,
            BinaryOp::Add => Self::Add,
            BinaryOp::Sub => Self::Sub,
            BinaryOp::Mul => Self::Mul,
            BinaryOp::DivU | BinaryOp::DivS => Self::Div,
            BinaryOp::RemU | BinaryOp::RemS => Self::Rem,
            BinaryOp::Eq => Self::Eq,
            BinaryOp::Ne => Self::Ne,
            BinaryOp::LtU | BinaryOp::LtS => Self::Lt,
            BinaryOp::LeU | BinaryOp::LeS => Self::Le,
        }
    }

    fn token(self) -> &'static str {
        match self {
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::And => "&",
            Self::Xor => "^",
            Self::Or => "|",
        }
    }

    /// Verilog's precedence: a higher one binds tighter.
    fn precedence(self) -> u8 {
        match self {
            Self::Mul | Self::Div | Self::Rem => 7,
            Self::Add | Self::Sub => 6,
            Self::Shl | Self::Shr => 5,
            Self::Lt | Self::Le => 4,
            Self::Eq | Self::Ne => 3,
            Self::And => 2,
            Self::Xor => 1,
            Self::Or => 0,
        }
    }

    fn bitwise(self) -> bool {
        matches!(self, Self::And | Self::Xor | Self::Or)
    }

    fn comparison(self) -> bool {
        matches!(self, Self::Lt | Self::Le | Self::Eq | Self::Ne)
    }

    fn arithmetic(self) -> bool {
        matches!(
            self,
            Self::Mul | Self::Div | Self::Rem | Self::Add | Self::Sub
        )
    }

    /// Whether `a op (b op c)` is `a op b op c`.
    fn associative(self) -> bool {
        matches!(self, Self::Add | Self::Mul) || self.bitwise()
    }

    /// Whether `child` needs parentheses as an operand of `self`, on the
    /// right if `right`: where precedence needs them, where `&`, `|`, `^`
    /// and comparisons mix, and around arithmetic in a shift, `&`, `|` or
    /// `^`.
    fn parenthesizes(self, child: Self, right: bool) -> bool {
        let same = child == self && child.associative();
        let logic = |op: Self| op.bitwise() || op.comparison();
        child.precedence() < self.precedence()
            || (right && child.precedence() == self.precedence() && !same)
            || (logic(self) && logic(child) && !(child == self && child.bitwise()))
            || ((matches!(self, Self::Shl | Self::Shr) || self.bitwise()) && child.arithmetic())
    }
}

/// The operator at the top of a printed expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Top {
    /// A name, a literal, a select, a concatenation or a system function call.
    Primary,
    /// `~` or a reduction.
    Unary,
    Infix(Infix),
    /// `?:`.
    Choice,
}

/// An expression's text and the operator at its top.
#[derive(Clone)]
struct Printed {
    text: String,
    top: Top,
}

impl Printed {
    fn primary(text: String) -> Self {
        Self {
            text,
            top: Top::Primary,
        }
    }

    /// The text, in parentheses if `parenthesized`.
    fn wrapped(self, parenthesized: bool) -> String {
        match parenthesized {
            true => format!("({})", self.text),
            false => self.text,
        }
    }

    /// The text as an operand of `parent`, on its right if `right`.
    fn operand(self, parent: Infix, right: bool) -> String {
        let parenthesized = match self.top {
            Top::Primary | Top::Unary => false,
            Top::Choice => true,
            Top::Infix(child) => parent.parenthesizes(child, right),
        };
        self.wrapped(parenthesized)
    }

    /// The text as the operand of a unary operator. `~&a` and `^~a` would be
    /// other operators.
    fn unary(self) -> String {
        let parenthesized = self.top != Top::Primary;
        self.wrapped(parenthesized)
    }

    /// The text as an operand of an unsigned product, which Verilog widens
    /// to the product's width: an operator inside `$unsigned( )`, whose
    /// argument keeps its own width.
    fn own_width(self) -> String {
        match self.top {
            Top::Primary => self.text,
            _ => format!("$unsigned({})", self.text),
        }
    }

    /// The text as the condition or the `then` arm of a `?:`.
    fn choice(self) -> String {
        let parenthesized = self.top == Top::Choice;
        self.wrapped(parenthesized)
    }

    /// The text as a term joined by `&&`.
    fn term(self) -> String {
        let parenthesized = match self.top {
            Top::Choice => true,
            Top::Infix(op) => op.bitwise(),
            Top::Primary | Top::Unary => false,
        };
        self.wrapped(parenthesized)
    }
}

/// Prints the nodes of a module where they are read, nested temporaries
/// inside their readers.
struct Printer<'p> {
    module: &'p Module,
    names: &'p [String],
    memory_names: &'p [String],
    literals: &'p [Option<String>],
    printing: &'p Printing,
    registered: &'p HashMap<NodeId, String>,
    nesting: &'p Nesting,
    /// The ordering comparisons Verilator proves constant.
    proved: &'p HashMap<NodeId, Proved>,
    /// The nested temporaries that a line too long put on a wire of their own.
    split: RefCell<HashSet<NodeId>>,
    /// The nested temporaries wider than the line limit, all of them split.
    wide: RefCell<HashSet<NodeId>>,
    /// Whether the expression being printed reads a temporary in `wide`.
    reads_wide: Cell<bool>,
    /// The expression of each nested temporary, by node.
    printed: RefCell<HashMap<NodeId, Printed>>,
    /// The outermost temporaries nested in the line being printed, with
    /// their printed lengths, from left to right.
    line: RefCell<Vec<(NodeId, usize)>>,
    /// The widest nested temporary of each line that is too long.
    long: RefCell<Vec<NodeId>>,
    /// Whether a node without a name was printed by name, which `prepare`
    /// does when it splits a temporary that later ones read.
    unnamed: Cell<bool>,
}

impl<'p> Printer<'p> {
    fn name(&self, id: NodeId) -> &'p str {
        let name = self.names[id.0 as usize].as_str();
        if name.is_empty() {
            self.unnamed.set(true);
        }
        name
    }

    /// What a select prints as its base: the name of what `id` prints as.
    fn base(&self, id: NodeId) -> &'p str {
        self.name(self.printing.shown(id))
    }

    /// What `id` prints as where its reader needs a name or a literal.
    fn text(&self, id: NodeId) -> &'p str {
        match &self.literals[self.printing.canon[id.0 as usize].0 as usize] {
            Some(literal) => literal.as_str(),
            None => self.base(id),
        }
    }

    /// Whether `id`, an emitted node, prints inside its reader.
    fn inside(&self, id: NodeId) -> bool {
        self.nesting.nested[id.0 as usize] && !self.split.borrow().contains(&id)
    }

    /// Prints every nested temporary, operands first. One wider than the
    /// line limit, or reading one that is, goes on a wire of its own: every
    /// line it is nested in is too long, and it is the widest temporary there
    /// until it is split.
    fn prepare(&self) {
        self.printed.borrow_mut().clear();
        for &id in &self.module.order {
            if !self.inside(id) || self.nesting.bit_select[id.0 as usize] {
                continue;
            }
            self.reads_wide.set(false);
            let printed = self.expression(id);
            self.line.borrow_mut().clear();
            if self.reads_wide.get() || columns(&printed.text) > LINE_LIMIT {
                self.wide.borrow_mut().insert(id);
                self.split.borrow_mut().insert(id);
            } else {
                self.printed.borrow_mut().insert(id, printed);
            }
        }
    }

    /// What `id` prints as where it is read: a literal, a name, or the
    /// expression of a nested temporary.
    fn value(&self, id: NodeId) -> Printed {
        let canon = self.printing.canon[id.0 as usize];
        if let Some(literal) = &self.literals[canon.0 as usize] {
            return Printed::primary(literal.clone());
        }
        if !self.inside(canon) {
            if self.wide.borrow().contains(&canon) {
                self.reads_wide.set(true);
            }
            return Printed::primary(self.base(id).to_string());
        }
        let known = self.printed.borrow().get(&canon).cloned();
        let printed = known.unwrap_or_else(|| self.expression(canon));
        self.line.borrow_mut().push((canon, columns(&printed.text)));
        printed
    }

    /// Whether `id` prints without a name: as a literal, or as an operator
    /// inside its reader over operands that do.
    fn literal(&self, id: NodeId) -> bool {
        let canon = self.printing.canon[id.0 as usize];
        if self.literals[canon.0 as usize].is_some() {
            return true;
        }
        let operands = self.printing.operands(self.module, canon);
        self.inside(canon)
            && !operands.is_empty()
            && operands.into_iter().all(|operand| self.literal(operand))
    }

    /// A shift amount. A constant that fits a Verilog integer is a plain
    /// number.
    fn amount(&self, id: NodeId) -> Printed {
        if let NodeKind::Const(constant) = self.module.node(self.printing.canon[id.0 as usize]).kind
        {
            let value = self.module.constant(constant).to_biguint();
            if value < BigUint::from(1u32 << 31) {
                return Printed::primary(value.to_string());
            }
        }
        self.value(id)
    }

    /// The expression of `id`, a node declared with an operator, over what
    /// its operands print as.
    fn expression(&self, id: NodeId) -> Printed {
        let module = self.module;
        let node = module.node(id);
        let infix = |op: Infix, left: Printed, right: Printed| {
            let left = left.operand(op, false);
            let right = right.operand(op, true);
            Printed {
                text: format!("{} {} {right}", left.trim_end(), op.token()),
                top: Top::Infix(op),
            }
        };
        let unary = |op: &str, operand: Printed| Printed {
            text: format!("{op}{}", operand.unary()),
            top: Top::Unary,
        };
        match node.kind {
            NodeKind::MemRead {
                memory, address, ..
            } => {
                let address = match self.registered.get(&id) {
                    Some(registered) => registered.clone(),
                    None => self.value(address).text,
                };
                // An escaped name keeps its terminating space before `[`.
                let memory = &self.memory_names[memory.0 as usize];
                Printed::primary(format!("{memory}[{address}]"))
            }
            NodeKind::Not(operand) => unary("~", self.value(operand)),
            NodeKind::Reduce(op, value) => {
                let op = match op {
                    ReduceOp::And => "&",
                    ReduceOp::Or => "|",
                    ReduceOp::Xor => "^",
                };
                unary(op, self.value(value))
            }
            NodeKind::Extend { value, signed } => {
                let source = module.node(value).width;
                let pad = node.width - source;
                Printed::primary(match signed {
                    true if source == 1 => {
                        format!("{{{}{{{}}}}}", node.width, self.value(value).text)
                    }
                    true => {
                        let base = self.base(value);
                        format!("{{{{{pad}{{{base}[{}]}}}}, {base}}}", source - 1)
                    }
                    false => {
                        let zero = constant_literal(&Bits::zero(pad));
                        format!("{{{zero}, {}}}", self.value(value).text)
                    }
                })
            }
            NodeKind::Slice { value, lo } => {
                let shift = self.printing.canon[value.0 as usize];
                Printed::primary(match module.node(shift).kind {
                    NodeKind::Shift {
                        value: x, amount, ..
                    } if self.nesting.bit_select[shift.0 as usize] => {
                        format!("{}[{}]", self.base(x), self.amount(amount).text)
                    }
                    _ if node.width == 1 => format!("{}[{lo}]", self.base(value)),
                    _ => format!("{}[{}:{lo}]", self.base(value), lo + node.width - 1),
                })
            }
            NodeKind::Shift {
                kind: ShiftKind::RightArithmetic,
                value,
                amount,
            } => {
                // An escaped name keeps its terminating space before `)`.
                let value = self.value(value).text;
                let amount = self.amount(amount).operand(Infix::Shr, true);
                Printed::primary(format!("$unsigned($signed({value}) >>> {amount})"))
            }
            NodeKind::Shift {
                kind,
                value,
                amount,
            } => {
                let op = match kind {
                    ShiftKind::Left => Infix::Shl,
                    _ => Infix::Shr,
                };
                infix(op, self.value(value), self.amount(amount))
            }
            NodeKind::Concat { high, low } => {
                let (high, low) = (self.value(high).text, self.value(low).text);
                Printed::primary(format!("{{{high}, {low}}}"))
            }
            NodeKind::Repeat(value) => {
                let count = node.width / module.node(value).width;
                let value = self.value(value).text;
                Printed::primary(format!("{{{count}{{{value}}}}}"))
            }
            NodeKind::Reverse(value) if node.width == 1 => self.value(value),
            NodeKind::Reverse(value) => {
                let base = self.base(value);
                let bits: Vec<String> = (0..node.width)
                    .map(|index| format!("{base}[{index}]"))
                    .collect();
                Printed::primary(format!("{{{}}}", bits.join(", ")))
            }
            NodeKind::Binary(op @ (BinaryOp::LtS | BinaryOp::LeS), left, right) => {
                let (left, right) = (self.value(left).text, self.value(right).text);
                let op = Infix::of(op);
                Printed {
                    text: format!("$signed({left}) {} $signed({right})", op.token()),
                    top: Top::Infix(op),
                }
            }
            NodeKind::Binary(BinaryOp::Mul, ..)
                if let Some(product) = self.printing.products[id.0 as usize] =>
            {
                let (left, right) = (self.value(product.left), self.value(product.right));
                let text = match product.signed {
                    true => format!("$signed({}) * $signed({})", left.text, right.text),
                    false => format!("{} * {}", left.own_width(), right.own_width()),
                };
                Printed {
                    text,
                    top: Top::Infix(Infix::Mul),
                }
            }
            NodeKind::Binary(op @ (BinaryOp::DivS | BinaryOp::RemS), left, right) => {
                let (left, right) = (self.value(left).text, self.value(right).text);
                let op = Infix::of(op).token();
                Printed::primary(format!("$unsigned($signed({left}) {op} $signed({right}))"))
            }
            NodeKind::Binary(op, left, right) => {
                let mut printed = infix(Infix::of(op), self.value(left), self.value(right));
                // Verilator folds a comparison of two literals before it reports.
                if let Some(proved) = self.proved.get(&id)
                    && !(self.literal(left) && self.literal(right))
                {
                    let marks = [
                        (proved.limited, LIMITED, MAYBE_LIMITED),
                        (proved.unsigned, UNSIGNED, MAYBE_UNSIGNED),
                    ];
                    for (report, sure, maybe) in marks {
                        match report {
                            Some(Report::Sure) => printed.text.insert(0, sure),
                            Some(Report::Maybe) => printed.text.insert(0, maybe),
                            None => {}
                        }
                    }
                }
                printed
            }
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => {
                let select = self.value(select).choice();
                let then = self.value(then).choice();
                let otherwise = self.value(otherwise).text;
                Printed {
                    text: format!("{} ? {} : {otherwise}", select.trim_end(), then.trim_end()),
                    top: Top::Choice,
                }
            }
            NodeKind::Input(_)
            | NodeKind::Const(_)
            | NodeKind::Poison
            | NodeKind::Reset(_)
            | NodeKind::Wire { .. }
            | NodeKind::Reg { .. }
            | NodeKind::InstanceOutput { .. } => unreachable!("not an operator"),
        }
    }

    /// `line`, a statement printed at `indent` columns. When it is longer
    /// than the limit, its widest nested temporary, the leftmost of equally
    /// wide ones, goes on a wire of its own when the body prints again.
    fn fit(&self, indent: usize, line: String) -> String {
        let nested = std::mem::take(&mut *self.line.borrow_mut());
        if indent + columns(&line) > LINE_LIMIT {
            let mut widest: Option<(NodeId, usize)> = None;
            for (id, length) in nested {
                if widest.is_none_or(|(_, longest)| length > longest) {
                    widest = Some((id, length));
                }
            }
            if let Some((mut id, _)) = widest {
                // A one-bit reverse prints as its operand, which goes in its place.
                while let NodeKind::Reverse(value) = self.module.node(id).kind {
                    let value = self.printing.canon[value.0 as usize];
                    if !self.inside(value) || self.literals[value.0 as usize].is_some() {
                        break;
                    }
                    id = value;
                }
                self.long.borrow_mut().push(id);
            }
        }
        line
    }
}

/// The `always @*` block of a chain's `case` statement, which assigns `target`.
fn print_case(out: &mut String, printer: &Printer, case: &Case, target: &str) {
    writeln!(out, "    always @* begin").unwrap();
    let subject = format!("case ({})", printer.value(case.subject).text);
    writeln!(out, "        {}", printer.fit(8, subject)).unwrap();
    for (labels, value) in &case.arms {
        let labels: Vec<&str> = labels.iter().map(|&label| printer.text(label)).collect();
        let line = format!(
            "{}: {target} = {};",
            labels.join(", "),
            printer.value(*value).text
        );
        writeln!(out, "            {}", printer.fit(12, line)).unwrap();
    }
    let line = format!("default: {target} = {};", printer.value(case.default).text);
    writeln!(out, "            {}", printer.fit(12, line)).unwrap();
    writeln!(out, "        endcase").unwrap();
    writeln!(out, "    end").unwrap();
}

/// A line of the wires (Body item 3), with the node whose name it
/// declares and the instance outputs it reads.
struct Line {
    text: String,
    declares: NodeId,
    reads: Vec<NodeId>,
}

/// An instance as it prints: its line or lines, with their pragmas, the
/// conversion wires of its signed inputs, the nodes its connections and
/// conversions name, and the instance outputs among them.
struct PrintedInstance {
    text: String,
    conversions: String,
    names: HashSet<NodeId>,
    reads: Vec<NodeId>,
}

/// The instances of `part` in the order they print after each line of
/// `lines`, the first entry before them all. Each follows the last line that
/// declares a value it names, and each instance whose output it reads,
/// unless that instance reads its outputs too, directly or through others.
/// Otherwise they keep instance order.
fn instance_slots(
    module: &Module,
    instances: &[PrintedInstance],
    part: &[bool],
    lines: &[Line],
) -> Vec<Vec<usize>> {
    let count = instances.len();
    // The instances of the part whose outputs each one reads.
    let sources: Vec<Vec<usize>> = instances
        .iter()
        .enumerate()
        .map(|(index, instance)| {
            let mut sources: Vec<usize> = instance
                .reads
                .iter()
                .filter_map(|&id| match module.node(id).kind {
                    NodeKind::InstanceOutput { instance, .. } => Some(instance.0 as usize),
                    _ => None,
                })
                .filter(|&source| source != index && part[source] && part[index])
                .collect();
            sources.sort_unstable();
            sources.dedup();
            sources
        })
        .collect();
    // Whether each instance reads, through the outputs it reads, each other.
    let reaches: Vec<Vec<bool>> = (0..count)
        .map(|start| {
            let mut seen = vec![false; count];
            let mut stack = sources[start].clone();
            while let Some(index) = stack.pop() {
                if !std::mem::replace(&mut seen[index], true) {
                    stack.extend(&sources[index]);
                }
            }
            seen
        })
        .collect();
    // The instances each one waits for: those it reads outside a loop.
    let waits: Vec<Vec<usize>> = (0..count)
        .map(|index| {
            let sources = sources[index].iter().copied();
            sources.filter(|&source| !reaches[source][index]).collect()
        })
        .collect();

    let mut slot: Vec<usize> = instances
        .iter()
        .map(|instance| {
            let last = lines
                .iter()
                .rposition(|line| instance.names.contains(&line.declares));
            last.map_or(0, |at| at + 1)
        })
        .collect();
    // What waits for an instance is at its place or later. The waits have
    // no loop, so this settles.
    let mut changed = true;
    while changed {
        changed = false;
        for index in 0..count {
            for &source in &waits[index] {
                if slot[index] < slot[source] {
                    slot[index] = slot[source];
                    changed = true;
                }
            }
        }
    }

    // At each place, the first instance in instance order whose waits are
    // written goes next.
    let mut slots: Vec<Vec<usize>> = vec![Vec::new(); lines.len() + 1];
    for index in (0..count).filter(|&index| part[index]) {
        slots[slot[index]].push(index);
    }
    let mut written = vec![false; count];
    for slot_instances in &mut slots {
        let mut here = std::mem::take(slot_instances);
        while !here.is_empty() {
            let next = here
                .iter()
                .position(|&index| waits[index].iter().all(|&source| written[source]))
                .expect("the waits have no loop");
            let index = here.remove(next);
            written[index] = true;
            slot_instances.push(index);
        }
    }
    slots
}

/// Writes the declaration of instance output `id` if it is still pending.
fn flush(out: &mut String, pending: &mut HashMap<NodeId, String>, id: NodeId) {
    if let Some(text) = pending.remove(&id) {
        out.push_str(&text);
    }
}

/// Collects the nodes whose names `operand` prints, through the temporaries
/// nested in it.
fn names_read(
    module: &Module,
    literals: &[Option<String>],
    printing: &Printing,
    printer: &Printer,
    operand: NodeId,
    names: &mut Vec<NodeId>,
) {
    let canon = printing.canon[operand.0 as usize];
    if literals[canon.0 as usize].is_some() {
        return;
    }
    if printer.inside(canon) {
        for operand in printing.operands(module, canon) {
            names_read(module, literals, printing, printer, operand, names);
        }
        return;
    }
    names.push(printing.shown(operand));
}

/// Keeps the instance outputs of `names`.
fn instance_outputs(module: &Module, names: &[NodeId]) -> Vec<NodeId> {
    let output = |id: &&NodeId| matches!(module.node(**id).kind, NodeKind::InstanceOutput { .. });
    names.iter().filter(output).copied().collect()
}

/// Joins runs of lines under the same waiver: drops each `lint_on` that the
/// same `lint_off` follows directly.
fn merge_waivers(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let reopens = line
            .trim()
            .strip_prefix("/* verilator lint_off ")
            .zip(
                lines
                    .last()
                    .and_then(|last| last.trim().strip_prefix("/* verilator lint_on ")),
            )
            .is_some_and(|(off, on)| off == on);
        match reopens {
            true => {
                lines.pop();
            }
            false => lines.push(line),
        }
    }
    let mut merged = lines.join("\n");
    merged.push('\n');
    merged
}

/// Writes `declaration`, between SYNCASYNCNET waivers if `flopped` and
/// between UNUSEDSIGNAL waivers if `unread`.
fn declare_flopped(out: &mut String, flopped: bool, unread: bool, declaration: &str) {
    if flopped {
        writeln!(out, "    /* verilator lint_off SYNCASYNCNET */").unwrap();
    }
    if unread {
        writeln!(out, "    /* verilator lint_off UNUSEDSIGNAL */").unwrap();
    }
    writeln!(out, "    {declaration}").unwrap();
    if unread {
        writeln!(out, "    /* verilator lint_on UNUSEDSIGNAL */").unwrap();
    }
    if flopped {
        writeln!(out, "    /* verilator lint_on SYNCASYNCNET */").unwrap();
    }
}

/// The active edge of a domain's clock.
fn clock_event(domain: &Domain) -> String {
    let edge = match domain.edge {
        Edge::Rising => "posedge",
        Edge::Falling => "negedge",
    };
    format!("{edge} {}", ident(&domain.clock))
}

/// The sensitivity list of the `always` block a domain's reset loads: its
/// clock's active edge, and an async reset's asserting edge.
fn events(domain: &Domain) -> String {
    let mut events = clock_event(domain);
    if let Some(reset) = &domain.reset
        && reset.kind == ResetKind::Async
    {
        let edge = match reset.polarity {
            ResetPolarity::High => "posedge",
            ResetPolarity::Low => "negedge",
        };
        events = format!("{} or {edge} {}", events.trim_end(), ident(&reset.name));
    }
    events
}

/// A condition that holds while `reset` is asserted.
fn asserted(reset: &Reset) -> String {
    match reset.polarity {
        ResetPolarity::High => ident(&reset.name).into_owned(),
        ResetPolarity::Low => format!("!{}", ident(&reset.name)),
    }
}

/// `fresh`, also skipping the names in `avoid`.
fn fresh_avoiding(taken: &mut HashSet<String>, base: String, avoid: &HashSet<String>) -> String {
    let mut name = base.clone();
    let mut suffix = 1;
    while taken.contains(&name) || avoid.contains(&name) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    taken.insert(name.clone());
    name
}

/// A name as `ident` wrote it, without the escape: `\bit ` is `bit`.
pub(crate) fn unescaped(name: &str) -> &str {
    name.strip_prefix('\\').map_or(name, str::trim_end)
}

/// `base`, or `base_1`, `base_2`, ... if that name is taken. Marks the result taken.
fn fresh(taken: &mut HashSet<String>, base: String) -> String {
    fresh_avoiding(taken, base, &HashSet::new())
}

/// `fresh(taken, base)` as an identifier.
fn generated(taken: &mut HashSet<String>, base: String) -> String {
    ident(&Symbol::from(fresh(taken, base).as_str())).into_owned()
}

/// Whether `name` is a Verilog identifier: `[A-Za-z_][A-Za-z0-9_$]*`.
pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Whether `name` is a Verilog-2005 or SystemVerilog-2017 keyword.
pub fn is_keyword(name: &str) -> bool {
    KEYWORDS.binary_search(&name).is_ok()
}

/// Escapes names that are reserved in Verilog or SystemVerilog, and
/// `randomize`, which Verilator lexes as a keyword: `bit` becomes `\bit `.
/// The trailing space ends the escaped identifier.
pub fn ident(name: &Symbol) -> Cow<'_, str> {
    let name = name.as_str();
    if is_keyword(name) || name == "randomize" {
        Cow::Owned(format!("\\{name} "))
    } else {
        Cow::Borrowed(name)
    }
}

/// Sorted list of the C++ and SystemC words Verilator reports as `SYMRSVDWORD`
/// when a top module's port has one as its name.
#[rustfmt::skip]
const VERILATOR_RESERVED: &[&str] = &[
    "alignas", "alignof", "and", "and_eq", "asm", "atomic_cancel", "atomic_commit",
    "atomic_noexcept", "auto", "bit_vector", "bitand", "bitor", "bool", "break", "case", "catch",
    "cdecl", "char", "char16_t", "char32_t", "class", "compl", "complex", "concept", "const",
    "const_cast", "const_iterator", "constexpr", "continue", "decltype", "default", "delete", "do",
    "double", "dynamic_cast", "else", "enum", "explicit", "export", "extern", "false", "far",
    "float", "for", "friend", "goto", "huge", "if", "import", "inline", "int", "interrupt", "long",
    "module", "mutable", "namespace", "near", "new", "noexcept", "not", "not_eq", "nullptr",
    "operator", "or", "or_eq", "override", "pascal", "private", "protected", "public", "queue",
    "reference", "register", "requires", "restrict", "return", "sc_clock", "sc_in", "sc_inout",
    "sc_out", "sc_signal", "sensitive", "sensitive_neg", "sensitive_pos", "short", "signed",
    "sizeof", "stack", "static", "static_assert", "static_cast", "struct", "switch", "synchronized",
    "template", "thread_local", "throw", "transaction_safe", "transaction_safe_dynamic", "true",
    "try", "type_info", "typedef", "typeid", "typename", "uint8_t", "union", "unsigned", "using",
    "virtual", "void", "volatile", "wchar_t", "while", "xor", "xor_eq",
];

/// Sorted list of reserved keywords (IEEE 1800-2017, a superset of IEEE 1364-2005).
#[rustfmt::skip]
pub(crate) const KEYWORDS: &[&str] = &[
    "accept_on", "alias", "always", "always_comb", "always_ff", "always_latch", "and", "assert",
    "assign", "assume", "automatic", "before", "begin", "bind", "bins", "binsof", "bit", "break",
    "buf", "bufif0", "bufif1", "byte", "case", "casex", "casez", "cell", "chandle", "checker",
    "class", "clocking", "cmos", "config", "const", "constraint", "context", "continue", "cover",
    "covergroup", "coverpoint", "cross", "deassign", "default", "defparam", "design", "disable",
    "dist", "do", "edge", "else", "end", "endcase", "endchecker", "endclass", "endclocking",
    "endconfig", "endfunction", "endgenerate", "endgroup", "endinterface", "endmodule",
    "endpackage", "endprimitive", "endprogram", "endproperty", "endsequence", "endspecify",
    "endtable", "endtask", "enum", "event", "eventually", "expect", "export", "extends", "extern",
    "final", "first_match", "for", "force", "foreach", "forever", "fork", "forkjoin", "function",
    "generate", "genvar", "global", "highz0", "highz1", "if", "iff", "ifnone", "ignore_bins",
    "illegal_bins", "implements", "implies", "import", "incdir", "include", "initial", "inout",
    "input", "inside", "instance", "int", "integer", "interconnect", "interface", "intersect",
    "join", "join_any", "join_none", "large", "let", "liblist", "library", "local", "localparam",
    "logic", "longint", "macromodule", "matches", "medium", "modport", "module", "nand", "negedge",
    "nettype", "new", "nexttime", "nmos", "nor", "noshowcancelled", "not", "notif0", "notif1",
    "null", "or", "output", "package", "packed", "parameter", "pmos", "posedge", "primitive",
    "priority", "program", "property", "protected", "pull0", "pull1", "pulldown", "pullup",
    "pulsestyle_ondetect", "pulsestyle_onevent", "pure", "rand", "randc", "randcase",
    "randsequence", "rcmos", "real", "realtime", "ref", "reg", "reject_on", "release", "repeat",
    "restrict", "return", "rnmos", "rpmos", "rtran", "rtranif0", "rtranif1", "s_always",
    "s_eventually", "s_nexttime", "s_until", "s_until_with", "scalared", "sequence", "shortint",
    "shortreal", "showcancelled", "signed", "small", "soft", "solve", "specify", "specparam",
    "static", "string", "strong", "strong0", "strong1", "struct", "super", "supply0", "supply1",
    "sync_accept_on", "sync_reject_on", "table", "tagged", "task", "this", "throughout", "time",
    "timeprecision", "timeunit", "tran", "tranif0", "tranif1", "tri", "tri0", "tri1", "triand",
    "trior", "trireg", "type", "typedef", "union", "unique", "unique0", "unsigned", "until",
    "until_with", "untyped", "use", "uwire", "var", "vectored", "virtual", "void", "wait",
    "wait_order", "wand", "weak", "weak0", "weak1", "while", "wildcard", "wire", "with", "within",
    "wor", "xnor", "xor",
];

pub fn range(width: u32) -> String {
    if width == 1 {
        String::new()
    } else {
        format!("[{}:0] ", width - 1)
    }
}

fn signedness(signed: bool) -> &'static str {
    if signed { "signed " } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile;
    use crate::source::SourceId;

    fn verilog(source: &str) -> String {
        emit_verilog(&compile(SourceId::new(0), source).unwrap())
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    }

    #[test]
    fn every_module_starts_with_its_header_and_the_timescale() {
        let design = compile(
            SourceId::new(0),
            "module Counter(en: bool) -> (count: u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
                assert c != 15, \"wraps\";
            }
            #[top]
            module Top(go: bool) -> (leds: u<4>) { leds = Counter(en: go); }",
        )
        .unwrap();
        let modules = emit_verilog(&design);
        assert_eq!(modules.len(), 2);
        for (name, text) in &modules {
            let mut lines = text.lines();
            assert_eq!(lines.next(), Some(format!("// {name}").as_str()), "{text}");
            assert_eq!(lines.next(), Some("`timescale 1ns / 1ns"), "{text}");
            assert_eq!(
                lines.next(),
                Some(format!("module {name} (").as_str()),
                "{text}"
            );
            assert_eq!(text.matches("`timescale").count(), 1, "{text}");
        }
    }

    #[test]
    fn a_line_with_a_constant_ordering_is_waived() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: bool, z: bool, w: bool, v: u<4>) {
                y = a <= 15;
                z = b < 0;
                w = a < b;
                v = a ^ b;
            }",
        );
        assert!(
            out.ends_with(
                "    /* verilator lint_off CMPCONST */
    assign y = a <= 4'hf;
    /* verilator lint_on CMPCONST */
    /* verilator lint_off UNSIGNED */
    assign z = b < 4'd0;
    /* verilator lint_on UNSIGNED */
    assign w = a < b;
    assign v = a ^ b;
endmodule
"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_constant_ordering_is_found_through_what_verilator_folds() {
        let waived = |body: &str| {
            let out = verilog(&format!(
                "module M(a: u<4>, b: u<4>, s: bool, c: s<4>) -> (y: bool) {{ {body} }}"
            ));
            // A `?` follows a kind that the line only may be reported for.
            let kinds = ["CMPCONST", "UNSIGNED"];
            let kinds: Vec<String> = kinds
                .into_iter()
                .filter_map(|kind| {
                    let sure = out.contains(&format!("lint_off {kind} */\n"));
                    let maybe = out.contains(&format!("lint_off {kind} */{MAYBE}\n"));
                    match (sure, maybe) {
                        (true, _) => Some(kind.to_string()),
                        (false, true) => Some(format!("{kind}?")),
                        (false, false) => None,
                    }
                })
                .collect();
            kinds.join(" ")
        };
        for (body, kinds) in [
            ("y = a > 15;", "CMPCONST"),
            ("y = a >= 0;", "UNSIGNED"),
            ("let k: u<4> = 15; y = a <= k;", "CMPCONST"),
            ("y = a <= (b | 15);", "CMPCONST"),
            ("y = (b & 0) <= a;", "UNSIGNED"),
            ("y = a < b -% b;", "UNSIGNED"),
            ("y = a < (b ^ b);", "UNSIGNED"),
            ("y = a <= !(b ^ b);", "CMPCONST"),
            ("y = a < b *% 0;", "UNSIGNED"),
            ("y = (b & b) ^ b <= a;", "UNSIGNED"),
            ("y = a < (b | b) -% b;", "UNSIGNED"),
            ("y = a < 8 *% (b << 1);", "UNSIGNED"),
            ("y = a < (if s { b } else { b }) ^ b;", "UNSIGNED"),
            // Two copies of a value that equals another one.
            ("let z: u<4> = 0; y = a < (z ^ b) -% (z ^ b);", "UNSIGNED"),
            // A declared value that is no constant is unknown.
            ("let w = b ^ 0; y = a < (w ^ b);", "UNSIGNED?"),
            ("let w = b & 0; y = a < w;", "UNSIGNED"),
            ("let k: u<4> = 15; y = a <= k +% k +% 1;", "CMPCONST"),
            ("y = b -% !(b ^ 15) <= a;", "UNSIGNED"),
            // A mux on the same condition again, alone and behind `*`.
            (
                "y = a < (if s { if s { 0 } else { b } } else { 0 });",
                "UNSIGNED?",
            ),
            (
                "y = (if s { if s { 0 } else { b } } else { 0 }) *% 7 <= a;",
                "UNSIGNED",
            ),
            // A constant mask on a mux of constants makes both sides constant.
            (
                "let z: u<4> = 0; y = z <= (if s { z } else { 8 }) & 7;",
                "UNSIGNED?",
            ),
            ("y = a < (if s { 0 } else { 8 }) & 7;", "UNSIGNED"),
            (
                "let k: u<4> = 15; y = a > (if s { k } else { if s { b } else { k } }) & k;",
                "CMPCONST",
            ),
            ("y = a < [b[1:0], b[3:2]].bits() ^ b;", "UNSIGNED"),
            ("y = a <= (if s { 15 } else { 15 });", "CMPCONST"),
            ("y = a < (if s { b & 0 } else { 0 });", "UNSIGNED"),
            ("let k: u<4> = 14; y = a <= k +% 1;", "CMPCONST"),
            ("y = (a as u<5>) <= 31;", "CMPCONST"),
            ("y = (a <= 15) == (b < 0);", "CMPCONST UNSIGNED"),
            // Both hold, or both operands are constant.
            ("y = (a & 0) <= (b | 15);", "CMPCONST UNSIGNED?"),
            ("y = (a & 0) < (b & 0);", "UNSIGNED?"),
            // An operand that could fold, and operands that cannot.
            ("y = a +% 1 < b;", "CMPCONST?"),
            ("y = a < b -% b;", "UNSIGNED"),
            ("y = a < (b ^ a) -% b;", "UNSIGNED?"),
            ("y = a < (b ^ a);", ""),
            ("y = a < b;", ""),
            ("y = a < 9;", ""),
            ("let z: u<4> = 0; let k: u<4> = 3; y = z <= k;", ""),
            // Not at the end of the range, and signed.
            ("y = a < 15;", ""),
            ("y = a <= 0;", ""),
            ("y = (a as u<8>) < 16;", ""),
            ("y = c >= -8;", ""),
            ("y = c < 0;", ""),
            ("y = match a { 3..=7 => true, _ => false };", ""),
        ] {
            assert_eq!(waived(body), kinds, "{body}");
        }
    }

    #[test]
    fn a_constant_ordering_inside_a_block_is_waived_at_its_indent() {
        let out = verilog(
            "module M(a: u<4>) -> (y: bool) {
                reg r: bool = false;
                r.next = a <= 15;
                y = r;
            }",
        );
        assert!(
            out.contains(
                "            /* verilator lint_off CMPCONST */
            r <= a <= 4'hf;
            /* verilator lint_on CMPCONST */
"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_one_bit_reverse_is_its_operand() {
        let mut design = compile(
            SourceId::new(0),
            "module M(a: bool) -> (y: bool) { y = a; }",
        )
        .unwrap();
        let module = design.modules.last_mut().unwrap();
        let driver = module.outputs[0].driver.unwrap();
        let mut node = module.nodes[driver.0 as usize].clone();
        node.kind = NodeKind::Reverse(driver);
        node.name = None;
        module.nodes.push(node);
        module.outputs[0].driver = Some(NodeId(module.nodes.len() as u32 - 1));
        let out: String = emit_verilog(&design)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        assert!(!out.contains("[0]"), "{out}");
    }

    /// Whether a line starting with `declaration` sits between UNUSEDSIGNAL
    /// waivers.
    /// `out` without the header line of its first module.
    fn without_header(out: &str) -> &str {
        out.split_once('\n').expect("a header line").1
    }

    fn waived(out: &str, declaration: &str) -> bool {
        let mut open = false;
        for line in out.lines().map(str::trim) {
            match line {
                "/* verilator lint_off UNUSEDSIGNAL */" => open = true,
                "/* verilator lint_on UNUSEDSIGNAL */" => open = false,
                _ if open && line.starts_with(declaration) => return true,
                _ => {}
            }
        }
        false
    }

    #[test]
    fn unread_signals_are_waived_where_they_are_declared() {
        let out = verilog(
            "module Spare(a: u<8>, b: u<8>) -> (y: u<8>, z: u<4>) {
                reg r: u<8> = 0;
                r.next = a;
                let spare = a +% 1;
                y = a;
                z = r[3:0];
            }",
        );
        assert!(waived(&out, "input wire [7:0] b,"), "{out}");
        assert!(waived(&out, "reg [7:0] r;"), "{out}");
        assert!(!out.contains("spare"), "{out}");
        assert!(!waived(&out, "input wire [7:0] a,"), "{out}");
        assert!(!waived(&out, "input wire clk,"), "{out}");
        assert_eq!(out.matches("lint_off UNUSEDSIGNAL").count(), 2, "{out}");
    }

    #[test]
    fn a_signal_read_through_slices_is_waived_unless_they_cover_it() {
        let out = verilog("module Low(x: u<8>) -> (low: u<4>) { low = x[3:0]; }");
        assert!(waived(&out, "input wire [7:0] x,"), "{out}");

        let out = verilog(
            "module Halves(x: u<8>) -> (low: u<4>, high: u<4>) {
                low = x[3:0];
                high = x[7:4];
            }",
        );
        assert!(!out.contains("UNUSEDSIGNAL"), "{out}");
    }

    #[test]
    fn sign_extension_replicates_the_top_bit() {
        let out = verilog(
            "module M(a: s<4>, b: s<1>, c: u<4>)
                -> (x: s<8>, y: s<4>, z: u<8>) {
                x = a as s<8>;
                y = b as s<4>;
                z = c as u<8>;
            }",
        );
        // Signed inputs are read through unsigned copies. Inputs come first.
        assert!(out.contains("wire [3:0] a_u = $unsigned(a);"), "{out}");
        assert!(out.contains("wire b_u = $unsigned(b);"), "{out}");
        assert!(
            out.contains("assign x = $signed({{4{a_u[3]}}, a_u});"),
            "{out}"
        );
        assert!(out.contains("assign y = $signed({4{b_u}});"), "{out}");
        assert!(out.contains("assign z = {4'd0, c};"), "{out}");
    }

    #[test]
    fn only_signed_comparisons_use_signed() {
        let out = verilog(
            "module M(a: s<4>, b: s<4>, c: u<4>, d: u<4>)
                -> (signed_less: bool, unsigned_less: bool, greater: bool) {
                signed_less = a < b;
                unsigned_less = c < d;
                greater = a > b;
            }",
        );
        assert!(out.contains("= $signed(a_u) < $signed(b_u);"), "{out}");
        assert!(out.contains("= c < d;"), "{out}");
        assert!(out.contains("= $signed(b_u) < $signed(a_u);"), "{out}");
    }

    #[test]
    fn a_product_multiplies_the_values_its_operands_extend() {
        let out = verilog(
            "module M(a: s<18>, b: s<18>, c: u<16>, d: u<16>, e: s<25>)
                -> (p: s<36>, q: u<32>, m: s<43>, r: s<35>, k: s<23>) {
                p = a * b;
                q = c * d;
                m = e * a;
                r = a * (c as s<17>);
                k = a * (-5 as s<5>);
            }",
        );
        assert!(
            out.contains("assign p = $signed(a_u) * $signed(b_u);"),
            "{out}"
        );
        assert!(out.contains("assign q = c * d;"), "{out}");
        assert!(
            out.contains("assign m = $signed(e_u) * $signed(a_u);"),
            "{out}"
        );
        assert!(
            out.contains("assign r = $signed(a_u) * $signed({1'b0, c});"),
            "{out}"
        );
        // A constant under a sign extension needs no wire for a select.
        assert!(
            out.contains("assign k = $signed(a_u) * $signed(5'h1b);"),
            "{out}"
        );
        assert!(!out.contains("a_u[17]"), "{out}");
        assert!(!out.contains("5'h1b;"), "{out}");
    }

    #[test]
    fn a_product_never_prints_inside_another_expression() {
        let out = verilog(
            "module M(a: s<16>, b: s<16>, c: u<8>, d: u<8>, en: bool)
                -> (y: u<17>, z: s<32>) {
                y = (c * d) + 1;
                reg acc: s<32> = 0;
                acc.next = if en { a * b } else { acc };
                z = acc;
            }",
        );
        assert!(out.contains("wire [15:0] y_t0 = c * d;"), "{out}");
        assert!(
            out.contains("assign y = {1'b0, y_t0} + {1'b0, 16'd1};"),
            "{out}"
        );
        let line = out
            .lines()
            .find(|line| line.ends_with(" = $signed(a_u) * $signed(b_u);"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire [31:0] ").unwrap();
        let wire = wire
            .strip_suffix(" = $signed(a_u) * $signed(b_u);")
            .unwrap();
        assert!(out.contains(&format!("acc <= en ? {wire} : acc;")), "{out}");
    }

    #[test]
    fn an_operator_under_an_unsigned_product_keeps_its_width() {
        let out = verilog(
            "module M(c: u<8>, d: u<8>) -> (y: u<16>, z: u<16>) {
                y = (c +% d) * d;
                z = !c * d;
            }",
        );
        assert!(out.contains("assign y = $unsigned(c + d) * d;"), "{out}");
        assert!(out.contains("assign z = $unsigned(~c) * d;"), "{out}");
    }

    #[test]
    fn a_signed_output_takes_a_product_only_it_reads() {
        let out = verilog(
            "module M(a: s<8>, b: s<8>) -> (p: s<16>, s: s<16>, lt: bool) {
                p = a * b;
                s = a * a;
                lt = (a * b).bits() < (a * a).bits();
            }",
        );
        assert!(
            out.contains("wire [15:0] p_t0 = $signed(a_u) * $signed(b_u);"),
            "{out}"
        );
        assert!(out.contains("assign p = $signed(p_t0);"), "{out}");
        assert!(out.contains("assign lt = p_t0 < s_t0;"), "{out}");

        let out = verilog("module M(a: s<8>, b: s<8>) -> (p: s<16>) { p = a * b; }");
        assert!(
            out.contains("assign p = $signed(a_u) * $signed(b_u);"),
            "{out}"
        );
    }

    #[test]
    fn a_multiply_of_mixed_extensions_is_not_a_product() {
        let out = verilog(
            "module M(a: s<8>, c: u<8>) -> (y: s<16>) {
                y = (a as s<16>) *% (c as s<16>);
            }",
        );
        assert!(
            out.contains("assign y = $signed({{8{a_u[7]}}, a_u} * {8'd0, c});"),
            "{out}"
        );
    }

    #[test]
    fn division_and_reductions() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>, c: s<8>, d: s<8>)
                -> (q: u<8>, sq: s<9>, x: bool, y: bool, z: bool) {
                q = a / b;
                sq = c / d;
                x = a.any();
                y = a.all();
                z = a.parity();
            }",
        );
        assert!(out.contains(" = a / b;"), "{out}");
        // The sign extensions nest inside `$signed( )`.
        let quotient = "$unsigned($signed({{1{c_u[7]}}, c_u}) / $signed({{1{d_u[7]}}, d_u}))";
        assert!(
            out.contains(&format!("assign sq = $signed({quotient});")),
            "{out}"
        );
        assert!(out.contains(" = |a;"), "{out}");
        assert!(out.contains(" = &a;"), "{out}");
        assert!(out.contains(" = ^a;"), "{out}");
    }

    #[test]
    fn reverse_concatenates_bit_0_first() {
        let out = verilog("module M(a: u<4>) -> (y: u<4>) { y = a.reverse(); }");
        assert!(out.contains(" = {a[0], a[1], a[2], a[3]};"), "{out}");

        let out = verilog("module M(a: u<1>) -> (y: u<1>) { y = a.reverse(); }");
        assert!(!out.contains("{a[0]}"), "{out}");
    }

    #[test]
    fn signed_ports_convert_explicitly_at_the_boundary() {
        let out = verilog(
            "module M(a: s<4>, b: u<4>) -> (y: s<5>, z: u<4>) {
                y = a as s<5>;
                z = b;
            }",
        );

        assert!(out.contains("input wire signed [3:0] a,"));
        assert!(out.contains("input wire [3:0] b,"));
        assert!(out.contains("output wire signed [4:0] y,"));
        assert!(out.contains("output wire [3:0] z\n"));

        assert!(out.contains("wire [3:0] a_u = $unsigned(a);"));
        assert!(out.contains("assign y = $signed({{1{a_u[3]}}, a_u});"));
        assert!(out.contains("assign z = b;"));
    }

    #[test]
    fn shifts_and_concatenation() {
        let out = verilog(
            "module M(a: u<4>, b: s<4>, n: u<2>)
                -> (left: u<4>, right: u<4>, arithmetic: s<4>, both: u<8>) {
                left = a << n;
                right = a >> n;
                arithmetic = b >> n;
                both = a ++ a;
            }",
        );
        assert!(out.contains("= a << n;"), "{out}");
        assert!(out.contains("= a >> n;"), "{out}");
        assert!(
            out.contains("= $signed($unsigned($signed(b_u) >>> n));"),
            "{out}"
        );
        assert!(out.contains("= {a, a};"), "{out}");
    }

    #[test]
    fn index_ports_are_plain_vectors() {
        let out = verilog(
            "module M(at: Index<10>) -> (ahead: Index<10>) {
                ahead = at +% 1;
            }",
        );
        assert!(out.contains("input wire [3:0] at,"), "{out}");
        assert!(out.contains("output wire [3:0] ahead\n"), "{out}");
        assert!(out.contains("= 4'ha - 4'd1;"), "{out}");
    }

    #[test]
    fn an_escaped_name_keeps_its_space_in_an_arithmetic_shift() {
        let out = verilog(
            "module Top(a: s<8>, b: u<3>) -> (y: s<8>) {
                let new = a +% 1;
                y = new >> b;
            }",
        );
        assert!(out.contains("$signed(\\new ) >>> b"), "{out}");
    }

    #[test]
    fn escaped_memory_addresses_keep_their_space() {
        let out = verilog(
            "module Top(a: u<2>, d: u<8>) -> (y: u<8>, z: u<8>) {
                let new = a;
                mem m: [u<8>; 4];
                #[read(async)] mem n: [u<8>; 4];
                m.write(new, d);
                n.write(new, d);
                y = m.read(new);
                z = n.read(new);
            }",
        );
        assert!(out.contains("= n[\\new ];"), "{out}");
        assert!(out.contains("m[\\new ] <= d;"), "{out}");
        assert!(out.contains("<= m[\\new ];"), "{out}");
        assert!(!out.contains("\\new]"), "{out}");
    }

    #[test]
    fn keyword_names_are_escaped() {
        let out = verilog(
            "module M(wire: u<4>, logic: s<4>) -> (bit: bool, ok: s<4>) {
                bit = wire[0];
                ok = logic;
            }",
        );
        assert!(out.contains("input wire [3:0] \\wire ,"), "{out}");
        assert!(out.contains("= $unsigned(\\logic );"), "{out}");
        assert!(out.contains("output wire \\bit ,"), "{out}");
        assert!(out.contains("= \\wire [0];"), "{out}");
        assert!(out.contains("assign \\bit = "), "{out}");
        assert!(out.contains("assign ok = "), "{out}");
    }

    #[test]
    fn escaped_names_have_one_terminating_space() {
        let out = verilog(
            "module logic(bit: bool, byte: u<4>, int: u<2>, begin: bool)
                -> (wire: u<4>, end: bool) {
                wire = if bit { byte } else { byte << int };
                end = bit & begin;
            }",
        );
        assert!(
            without_header(&out).starts_with(&format!("{TIMESCALE}\nmodule \\logic (\n")),
            "{out}"
        );
        assert!(out.contains("output wire \\end\n);"), "{out}");
        assert!(out.contains("= \\bit ? \\byte : "), "{out}");
        assert!(out.contains(": \\byte << \\int ;"), "{out}");
        assert!(out.contains("= \\bit & \\begin ;"), "{out}");
        assert!(out.contains("assign \\wire = "), "{out}");
        for line in out.lines() {
            assert!(!line.ends_with(' '), "trailing space in {line:?}");
            assert!(
                !line.trim_start().contains("  "),
                "double space in {line:?}"
            );
        }
    }

    #[test]
    fn verilator_reserved_list_is_sorted() {
        assert!(VERILATOR_RESERVED.is_sorted());
    }

    #[test]
    fn keyword_list_is_sorted() {
        assert!(KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn internal_names_avoid_port_names() {
        // The sum the register loads, which the output reads too, is the
        // output's first temporary. It would be `y_t0`, like the input.
        let out = verilog(
            "module M(y_t0: u<4>, b: u<4>) -> (y: u<4>) {
                reg r: u<4> = 0;
                r.next = y_t0 +% b;
                y = r ^ (y_t0 +% b);
            }",
        );
        assert!(out.contains("input wire [3:0] y_t0,"), "{out}");
        assert!(out.contains("wire [3:0] y_t0_1 = y_t0 + b;"), "{out}");
        assert!(out.contains("r <= y_t0_1;"), "{out}");
    }

    #[test]
    fn registers_and_lets_keep_their_names() {
        let out = verilog(
            "module M(a: u<4>) -> (y: u<4>) {
                reg count: u<4> = 0;
                let sum: u<4> = count +% a;
                let wire = sum;
                count.next = wire;
                y = count;
            }",
        );
        assert!(
            out.contains("    reg [3:0] count;\n    initial count = 4'd0;\n"),
            "{out}"
        );
        assert!(out.contains("wire [3:0] sum = count + a;"), "{out}");
        assert!(out.contains("wire [3:0] \\wire = sum;"), "{out}");
        assert!(out.contains("            count <= \\wire ;"), "{out}");
        assert!(out.contains("assign y = count;"), "{out}");

        let out = verilog(
            "module M(a: bool) -> (y: bool) {
                reg logic: bool = false;
                let wire = logic ^ a;
                logic.next = wire;
                y = wire;
            }",
        );
        assert!(
            out.contains("    reg \\logic ;\n    initial \\logic = 1'b0;\n"),
            "{out}"
        );
        assert!(out.contains("wire \\wire = "), "{out}");
        assert!(
            out.contains("        if (rst) begin\n            \\logic <= 1'b0;\n"),
            "{out}"
        );
        assert!(
            out.contains("        end else begin\n            \\logic <= \\wire ;\n"),
            "{out}"
        );
        for line in out.lines() {
            assert!(
                !line.trim_start().contains("  "),
                "double space in {line:?}"
            );
        }
    }

    #[test]
    fn stage_registers_yield_written_names() {
        let out = verilog(
            "pipeline p(a: u<8>) -> u<8> latency 1 { stage; let a_s1 = a +% 1; a_s1 }
            module M(a: u<8>) -> (y: u<8>) { y = p(a); }",
        );
        assert!(out.contains("reg [7:0] a_s1_1;"), "{out}");
        assert!(out.contains("wire [7:0] a_s1 = "), "{out}");
    }

    #[test]
    fn source_names_avoid_clock_and_reset_ports() {
        // `_t3` is reserved before temporaries, which then avoid it.
        let out = verilog(
            "module M(a: u<4>) -> (y: u<4>) {
                reg clk: u<4> = 0;
                let rst = clk +% a;
                let _t3 = rst;
                clk.next = _t3;
                y = clk;
            }",
        );
        assert!(out.contains("    reg [3:0] clk_1;\n"), "{out}");
        assert!(out.contains("wire [3:0] rst_1 = "), "{out}");
        assert!(out.contains("wire [3:0] _t3 = rst_1;"), "{out}");
        assert!(
            out.contains("    always @(posedge clk) begin\n        if (rst) begin\n            clk_1 <= 4'd0;\n"),
            "{out}"
        );
    }

    #[test]
    fn wide_constants_are_written_in_full() {
        let out = verilog("module M() -> (y: u<100>) { y = 0x8000000000000000000000001; }");
        assert!(
            out.contains("assign y = 100'h8000000000000000000000001;"),
            "{out}"
        );
    }

    #[test]
    fn array_ports_are_flat_vectors() {
        let out = verilog(
            "module M(words: [u<8>; 4], at: Index<4>) -> (picked: u<8>) {
                picked = words[at];
            }",
        );
        assert!(out.contains("input wire [31:0] words,"), "{out}");
        // A power-of-two element width scales the index by appending zeros.
        assert!(
            out.contains("wire [31:0] picked_t0 = words >> {at, 3'd0};"),
            "{out}"
        );
        assert!(out.contains("assign picked = picked_t0[7:0];"), "{out}");
    }

    #[test]
    fn struct_ports_are_flat_vectors() {
        let out = verilog(
            "struct P { x: u<4>, y: bool }
            module M(p: P) -> (y: u<4>) { y = p.x; }",
        );
        assert!(out.contains("input wire [4:0] p"), "{out}");
    }

    #[test]
    fn other_element_widths_scale_the_index_by_multiplying() {
        let out = verilog(
            "module M(words: [u<3>; 5], at: Index<5>) -> (picked: u<3>) {
                picked = words[at];
            }",
        );
        assert!(out.contains("input wire [14:0] words,"), "{out}");
        let shift = "wire [14:0] picked_t0 = words >> ({2'd0, at} * 5'd3);";
        assert!(out.contains(shift), "{out}");
        assert!(out.contains("assign picked = picked_t0[2:0];"), "{out}");
    }

    /// The Verilog of the program whose root package is `root`, in
    /// `src/root.wire`, and whose package `a` is `a`, in `src/a.wire`.
    fn spool_verilog(root: &str, a: &str) -> Vec<(Symbol, String)> {
        let source = |index: u32, package: &str, text, file: &str| crate::compile::Source {
            package: package
                .split("::")
                .filter(|s| !s.is_empty())
                .map(Symbol::from)
                .collect(),
            id: SourceId::new(index),
            text,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(file),
        };
        let sources = [
            source(0, "", root, "src/root.wire"),
            source(1, "a", a, "src/a.wire"),
        ];
        let design = crate::compile::compile_sources(&sources, None, None).unwrap();
        emit_verilog(&design)
    }

    #[test]
    fn the_header_names_the_module_as_written_and_its_file() {
        let root = "use a::Delay;
            #[top]
            module Top(x: u<8>) -> (y: u<8>, z: u<4>) {
                y = Delay::<8>(x: x);
                z = Delay::<4>(x: x[3:0]);
            }";
        let a = "pub module Delay<const N: uint>(x: u<N>) -> (y: u<N>) {
                reg r: u<N> = 0;
                r.next = x;
                y = r;
            }";
        let heads: Vec<&str> = spool_verilog(root, a)
            .iter()
            .map(|(_, text)| text.lines().next().unwrap())
            .map(|line| &*line.to_string().leak())
            .collect();
        assert_eq!(
            heads,
            [
                "// Delay::<8>  (src/a.wire)",
                "// Delay::<4>  (src/a.wire)",
                "// Top  (src/root.wire)"
            ]
        );
    }

    #[test]
    fn a_module_of_std_names_its_file_as_diagnostics_do() {
        let out = verilog(
            "use std::cdc::Sync2;
            domain Fast { clock: fast_clk }
            #[top]
            #[crossing]
            module Top(x: bool @Fast) -> (y: bool) { y = Sync2::<Fast, Sys>(x: x); }",
        );
        assert!(
            out.contains("// Sync2::<Fast, Sys>  (<std>/cdc.wire)\n"),
            "{out}"
        );
    }

    #[test]
    fn the_header_path_is_relative_to_the_spool() {
        use crate::spool::Spool;
        let spool = |directory: Option<&str>| Spool {
            manifest: None,
            directory: directory.map(std::path::PathBuf::from),
            files: Vec::new(),
        };
        let name = |spool: &Spool, path| crate::compile::header_name(spool, path);
        assert_eq!(
            name(
                &spool(Some("../designs/uart")),
                "../designs/uart/src/tx/fifo.wire"
            )
            .as_str(),
            "src/tx/fifo.wire"
        );
        assert_eq!(
            name(&spool(None), "../designs/top.wire").as_str(),
            "top.wire"
        );
        assert_eq!(name(&spool(None), "top.wire").as_str(), "top.wire");
    }

    #[test]
    fn an_edit_to_one_module_leaves_the_others_as_they_were() {
        let root = "use a::Count;
            module Gate(x: u<4>) -> (y: bool) { y = x == 9; }
            #[top]
            module Top(en: bool) -> (y: bool) { y = Gate(x: Count(en: en)); }";
        let count = |step: u32| {
            format!(
                "\n\n// counts by {step}\npub module Count(en: bool) -> (y: u<4>) {{
                    reg c: u<4> = 0;
                    c.next = if en {{ c +% {step} }} else {{ c }};
                    y = c;
                }}"
            )
        };
        let before = spool_verilog(root, &count(1));
        let after = spool_verilog(root, &count(3)[2..]);
        assert_eq!(before.len(), 3);
        for ((name, old), (_, new)) in before.iter().zip(&after) {
            match name.as_str() {
                "Count" => assert_ne!(old, new),
                _ => assert_eq!(old, new, "{name}"),
            }
        }
    }

    #[test]
    fn a_wide_instance_has_one_connection_per_line() {
        let out = verilog(
            "module Wide(first_long_input_name: u<8>, second_long_input_name: u<8>)
                -> (first_long_output_name: u<8>) {
                first_long_output_name = first_long_input_name ^ second_long_input_name;
            }
            #[top]
            module Top(a: u<8>, b: u<8>) -> (y: u<8>) {
                y = Wide(first_long_input_name: a, second_long_input_name: b);
            }",
        );
        assert!(
            out.contains(
                "    Wide Wide_0 (
        .first_long_input_name(a),
        .second_long_input_name(b),
        .first_long_output_name(Wide_0_first_long_output_name)
    );
"
            ),
            "{out}"
        );
    }

    #[test]
    fn consecutive_waived_declarations_share_one_pair_of_pragmas() {
        let out = verilog(
            "#[top]
            module Top(a: u<8>, b: u<8>) -> (y: u<4>) {
                y = a[1:0] ++ b[1:0];
            }",
        );
        assert!(
            out.contains(
                "    /* verilator lint_off UNUSEDSIGNAL */
    input wire [7:0] a,
    input wire [7:0] b,
    /* verilator lint_on UNUSEDSIGNAL */
"
            ),
            "{out}"
        );
        assert_eq!(out.matches("lint_off UNUSEDSIGNAL").count(), 1, "{out}");
    }

    #[test]
    fn a_reserved_port_name_is_waived_in_the_top_module_only() {
        let out = verilog(
            "module Sub(a: bool) -> (near: bool) { near = !a; }
            #[top]
            module Top(a: bool) -> (near: bool) { near = Sub(a); }",
        );
        let top = out.split("module Top").nth(1).expect("the top module");
        assert!(
            top.contains(
                "    /* verilator lint_off SYMRSVDWORD */
    output wire near
    /* verilator lint_on SYMRSVDWORD */
"
            ),
            "{out}"
        );
        assert_eq!(out.matches("lint_off SYMRSVDWORD").count(), 1, "{out}");
    }

    #[test]
    fn a_signal_with_several_waivers_nests_them() {
        let out = verilog(
            "module M(d: u<8>, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(d[0])]
                reg own: u<4> = 5;
                own.next = a;
                reg q: bool = false;
                q.next = d[0];
                y = own;
                z = q;
            }",
        );
        assert!(
            out.contains(
                "    /* verilator lint_off SYNCASYNCNET */
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [7:0] d,
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_on SYNCASYNCNET */
"
            ),
            "{out}"
        );
    }

    #[test]
    fn merging_waivers_keeps_nested_pairs_balanced() {
        let text = "a
    /* verilator lint_off SYMRSVDWORD */
    /* verilator lint_off UNUSEDSIGNAL */
    input wire new,
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_on SYMRSVDWORD */
    /* verilator lint_off SYMRSVDWORD */
    /* verilator lint_off UNUSEDSIGNAL */
    input wire class
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_on SYMRSVDWORD */
    /* verilator lint_off PINCONNECTEMPTY */
b
";
        assert_eq!(
            merge_waivers(text),
            "a
    /* verilator lint_off SYMRSVDWORD */
    /* verilator lint_off UNUSEDSIGNAL */
    input wire new,
    input wire class
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_on SYMRSVDWORD */
    /* verilator lint_off PINCONNECTEMPTY */
b
"
        );
    }

    #[test]
    fn an_instance_follows_its_last_input_with_its_outputs_above_it() {
        let out = verilog(
            "module Add(a: u<8>, b: u<8>) -> (y: u<8>) { y = a +% b; }
            #[top]
            module Top(p: u<8>, q: u<8>) -> (y: u<8>) {
                reg r: u<8> = 0;
                r.next = p;
                let early = p ^ q;
                let late = r +% q;
                let sum = Add(a: early, b: late);
                y = sum ^ late;
            }",
        );
        let body = out.split("module Top").nth(1).unwrap();
        assert!(
            body.contains(
                "    wire [7:0] late = r + q;
    wire [7:0] sum_y;
    Add sum (.a(early), .b(late), .y(sum_y));
"
            ),
            "{out}"
        );
    }

    #[test]
    fn an_instance_follows_the_instances_it_reads() {
        let out = verilog(
            "module Inv(x: bool) -> (y: bool) { y = !x; }
            module Hold(x: bool) -> (y: bool) {
                reg r: bool = false;
                r.next = x;
                y = r;
            }
            #[top]
            module Top(go: bool) -> (y: bool, z: bool) {
                y = Inv(x: Inv(x: go));
                let a = Hold(x: b);
                let b = Hold(x: a);
                z = a;
            }",
        );
        let body = out.split("module Top").nth(1).unwrap();
        let at = |text: &str| body.find(text).unwrap_or_else(|| panic!("{text}: {out}"));
        // The inner call feeds the outer one, so it comes first.
        assert!(at("    Inv Inv_1 (") < at("    Inv Inv_0 ("), "{out}");
        // Two instances in a loop keep instance order.
        assert!(at("    Hold a (") < at("    Hold b ("), "{out}");
    }

    #[test]
    fn a_registered_output_read_before_the_inputs_is_declared_above_its_reader() {
        let out = verilog(
            "module Hold(x: u<8>) -> (y: u<8>) {
                reg r: u<8> = 0;
                r.next = x;
                y = r;
            }
            #[top]
            module Top(p: u<8>) -> (y: u<8>) {
                let back = Hold(x: next);
                let next = back +% p;
                y = next;
            }",
        );
        let body = out.split("module Top").nth(1).unwrap();
        let declared = body.find("wire [7:0] back_y;").unwrap();
        let read = body.find("wire [7:0] next = back_y + p;").unwrap();
        let instance = body.find("    Hold back (").unwrap();
        assert!(declared < read && read < instance, "{out}");
    }

    #[test]
    fn instances_become_verilog_instances() {
        let out = verilog(
            "module Counter(en: bool) -> (count: u<4>, wrap: bool) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
                wrap = c == 15;
            }
            #[top]
            module Top(go: bool) -> (leds: u<4>) {
                let ctr = Counter(en: go);
                leds = ctr.count;
            }",
        );
        assert!(out.find("module Counter").unwrap() < out.find("module Top").unwrap());
        assert!(
            out.contains("module Top (\n    input wire clk,\n    input wire rst,"),
            "{out}"
        );
        assert!(
            out.contains("    Counter ctr (.clk(clk), .rst(rst), .en(go), .count(ctr_count), "),
            "{out}"
        );
        assert!(out.contains("    wire [3:0] ctr_count;\n"), "{out}");
        assert!(
            out.contains(", .wrap());"),
            "`ctr.wrap` is never read: {out}"
        );
        assert!(out.contains("lint_off PINCONNECTEMPTY"), "{out}");
        assert!(!out.contains("UNUSEDSIGNAL"), "{out}");
    }

    #[test]
    fn instance_names_avoid_clock_and_reset_ports() {
        let out = verilog(
            "module Counter(en: bool) -> (count: u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }
            #[top]
            module Top(en: bool) -> (y: u<4>) {
                let clk = Counter(en);
                y = clk;
            }",
        );
        assert!(
            out.contains("    Counter clk_1 (.clk(clk), .rst(rst), "),
            "{out}"
        );
    }

    #[test]
    fn instance_names_avoid_names_inside_their_module() {
        let out = verilog(
            "module Counter(en: bool) -> (count: u<4>) {
                reg c: u<4> = 0;
                let c_1 = c +% 1;
                c.next = if en { c_1 } else { c };
                count = c;
            }
            #[top]
            module Top(en: bool) -> (y: u<4>, z: u<4>) {
                let count = Counter(en);
                let c = Counter(en);
                y = count;
                z = c;
            }",
        );
        assert!(out.contains("    Counter count_1 ("), "{out}");
        assert!(out.contains("    Counter c_2 ("), "{out}");
    }

    #[test]
    fn signed_instance_ports_convert_at_the_boundary() {
        let out = verilog(
            "module Neg(a: s<4>) -> (y: s<5>) { y = -a; }
            #[top]
            module Top(a: s<4>) -> (y: s<5>) { y = Neg(a); }",
        );
        assert!(
            out.contains(
                "    wire signed [4:0] Neg_0_y;\n    \
                 wire [4:0] Neg_0_y_u = $unsigned(Neg_0_y);\n"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "    wire signed [3:0] Neg_0_a = $signed(a_u);\n    \
                 wire signed [4:0] Neg_0_y;\n    \
                 wire [4:0] Neg_0_y_u = $unsigned(Neg_0_y);\n    \
                 Neg Neg_0 (.a(Neg_0_a), .y(Neg_0_y));\n"
            ),
            "{out}"
        );
        assert!(!out.contains("($signed("), "{out}");
    }

    #[test]
    fn signed_conversion_wires_take_suffixes_and_escapes() {
        let out = verilog(
            "module Neg(a: s<4>, ff: s<4>) -> (y: s<5>) { y = -a +% (ff as s<5>); }
            #[top]
            module Top(a: s<4>) -> (y: s<5>, z: s<5>, w: u<4>) {
                let always = Neg(a, a);
                let n_a = 3 as u<4>;
                let n = Neg(a, a);
                y = always;
                z = n;
                w = n_a;
            }",
        );
        assert!(out.contains("    wire signed [4:0] always_y;\n"), "{out}");
        assert!(
            out.contains(
                "    wire signed [3:0] always_a = $signed(a_u);\n    \
                 wire signed [3:0] \\always_ff = $signed(a_u);\n    \
                 wire signed [4:0] always_y;\n    \
                 wire [4:0] always_y_u = $unsigned(always_y);\n    \
                 Neg \\always (.a(always_a), .ff(\\always_ff ), .y(always_y));\n"
            ),
            "{out}"
        );
        assert!(out.contains("    wire [3:0] n_a = "), "{out}");
        assert!(
            out.contains("    Neg n (.a(n_a_1), .ff(n_ff), .y(n_y));\n"),
            "{out}"
        );
    }

    #[test]
    fn signed_extern_ports_convert_under_their_external_names() {
        let out = verilog(
            "#[name(\"MAC\")]
            extern module Mac(#[name(\"A\")] a: s<8>) -> (#[name(\"P\")] p: s<16>);
            #[top]
            module Top(a: s<8>) -> (p: s<16>) { let m = Mac(a); p = m; }",
        );
        assert!(out.contains("    wire signed [15:0] m_P;\n"), "{out}");
        assert!(out.contains("    MAC m (.A(m_A), .P(m_P));\n"), "{out}");
        assert!(
            out.contains("    wire signed [7:0] m_A = $signed(a_u);\n"),
            "{out}"
        );
    }

    #[test]
    fn domain_settings_in_verilog() {
        let out = verilog(
            "domain Fast { clock: fclk, reset: fast_n async low, edge: falling }
            module M(a: u<4>) -> (y: u<4>) @Fast {
                reg r: u<4> = 3;
                r.next = a;
                y = r;
            }",
        );
        assert!(
            out.contains(
                "module M (\n    input wire fclk,\n    input wire fast_n,\n    input wire [3:0] a,"
            ),
            "{out}"
        );
        assert!(out.contains("    initial r = 4'd3;"), "{out}");
        assert!(
            out.contains(
                "    always @(negedge fclk or negedge fast_n) begin\n        if (!fast_n) begin\n            r <= 4'd3;\n        end else begin\n            r <= a;\n        end\n    end"
            ),
            "{out}"
        );

        let out = verilog(
            "domain Free { clock: tick, reset: none }
            module M(a: bool) -> (y: bool) @Free { reg r: bool = false; r.next = a; y = r; }",
        );
        assert!(
            out.contains("module M (\n    input wire tick,\n    input wire a,"),
            "{out}"
        );
        assert!(
            out.contains("    always @(posedge tick) begin\n        r <= a;\n    end"),
            "{out}"
        );
    }

    #[test]
    fn one_always_block_per_domain() {
        let out = verilog(
            "domain Other { clock: clk2, reset: rst2 sync high }
            module M(a: bool, b: bool @Other)
                -> (x: bool, y: bool, z: bool @Other) {
                reg p: bool = false;
                reg q: bool = true;
                reg o: bool @Other = false;
                p.next = a;
                q.next = !a;
                o.next = b;
                x = p;
                y = q;
                z = o;
            }",
        );
        assert!(
            out.contains("module M (\n    input wire clk,\n    input wire rst,\n    input wire clk2,\n    input wire rst2,"),
            "{out}"
        );
        assert_eq!(out.matches("always @(posedge clk)").count(), 1, "{out}");
        assert!(
            out.contains("            p <= 1'b0;\n            q <= 1'b1;\n"),
            "{out}"
        );
        assert!(
            out.contains(
                "    always @(posedge clk2) begin\n        if (rst2) begin\n            o <= 1'b0;"
            ),
            "{out}"
        );
    }

    #[test]
    fn registers_without_a_reset_value_ignore_reset() {
        let out = verilog(
            "module M(d: u<8>) -> (q: u<8>, r: u<8>) {
                reg free: u<8>;
                free.next = d;
                reg kept: u<8> = 3;
                kept.next = d;
                q = free;
                r = kept;
            }",
        );
        assert!(!out.contains("initial free"), "{out}");
        assert!(out.contains("    initial kept = 8'd3;"), "{out}");
        let blocks = [
            "    always @(posedge clk) begin",
            "        if (rst) begin",
            "            kept <= 8'd3;",
            "        end else begin",
            "            kept <= d;",
            "        end",
            "    end",
            "    always @(posedge clk) begin",
            "        free <= d;",
            "    end",
        ];
        assert!(out.contains(&blocks.join("\n")), "{out}");

        let out =
            verilog("module M(d: u<8>) -> (q: u<8>) { reg free: u<8>; free.next = d; q = free; }");
        assert!(!out.contains("rst"), "{out}");
    }

    #[test]
    fn an_async_reset_leaves_registers_without_a_reset_value_alone() {
        let out = verilog(
            "domain A { clock: clk, reset: rst_n async low }
            module M(d: u<8>) -> (q: u<8>, r: u<8>) @A {
                reg free: u<8>;
                free.next = d;
                reg kept: u<8> = 3;
                kept.next = d;
                q = free;
                r = kept;
            }",
        );
        assert!(
            out.contains("    always @(posedge clk or negedge rst_n) begin"),
            "{out}"
        );
        assert!(
            out.contains("    always @(posedge clk) begin\n        free <= d;\n    end"),
            "{out}"
        );
    }

    #[test]
    fn init_unknown_writes_no_initial_values() {
        let out = verilog(
            "domain Cold { clock: clk, reset: rst sync high, init: unknown }
            module M(d: u<8>) -> (q: u<8>) @Cold { reg kept: u<8> = 3; kept.next = d; q = kept; }",
        );
        assert!(!out.contains("initial"), "{out}");
        assert!(out.contains("kept <= 8'd3;"), "{out}");
    }

    #[test]
    fn dontcare_is_x() {
        let out = verilog(
            "module M(s: bool, d: u<8>) -> (y: u<8>) { y = if s { d } else { dontcare }; }",
        );
        assert!(out.contains(" = s ? d : {8{1'bx}};"), "{out}");
    }

    /// The declarations and `initial` block of memory `ram` of `M`, whose
    /// write and async read of `ram` keep it emitted.
    fn contents(depth: u32, width: u32, init: &str) -> String {
        let address = crate::ir::address_width(depth);
        let out = verilog(&format!(
            "module M(we: bool, a: u<{address}>, d: u<{width}>) -> (q: u<{width}>) {{
                #[read(async)]
                mem ram: [u<{width}>; {depth}] = {init};
                comb {{ if we {{ ram.write(a, d); }} }}
                q = ram.read(a);
            }}"
        ));
        let start = out.find("    reg ").expect("a memory");
        let end = start + out[start..].find("\n    end\n").expect("an initial block");
        out[start..end + "\n    end\n".len()].to_string()
    }

    /// The steps that assign `contents`.
    fn steps(contents: &Contents) -> Vec<String> {
        let mut steps = Vec::new();
        fills(contents, &mut |fill| {
            steps.push(match fill {
                Fill::Word(address) => format!("word {address}"),
                Fill::Nest(nest) => format!("{} x{} from {}", nest.levels, nest.count, nest.start),
            })
        });
        steps
    }

    #[test]
    fn fifteen_equal_words_are_assigned_one_per_line() {
        let out = contents(16, 8, "[3; 15] ++ [0]");
        assert!(!out.contains("integer"), "{out}");
        assert!(!out.contains("for"), "{out}");
        assert!(
            out.contains("        ram[14] = 8'd3;\n        ram[15] = 8'd0;\n"),
            "{out}"
        );
    }

    #[test]
    fn sixteen_equal_words_are_one_loop() {
        assert_eq!(
            contents(16, 8, "[0x5a; 16]"),
            "    reg [7:0] ram [0:15];
    integer ram_i;
    initial begin
        for (ram_i = 0; ram_i < 16; ram_i = ram_i + 1) begin
            ram[ram_i] = 8'h5a;
        end
    end
"
        );
    }

    #[test]
    fn a_run_of_more_than_2048_words_is_a_nest_of_loops() {
        let out = contents(4096, 4, "[1; 2048] ++ [2; 2048]");
        assert!(!out.contains("ram_j"), "{out}");
        assert!(out.contains("ram_i < 2048;"), "{out}");
        assert!(
            out.contains("            ram[2048 + ram_i] = 4'd2;\n"),
            "{out}"
        );

        let out = contents(4096, 4, "[1; 2049] ++ [2; 2047]");
        assert!(
            out.contains(
                "    integer ram_i;
    integer ram_j;
    initial begin
        for (ram_i = 0; ram_i < 2; ram_i = ram_i + 1) begin
            for (ram_j = 0; ram_j < 1024; ram_j = ram_j + 1) begin
                ram[ram_i * 1024 + ram_j] = 4'd1;
            end
        end
        ram[2048] = 4'd1;
        for (ram_i = 0; ram_i < 2047; ram_i = ram_i + 1) begin
            ram[2049 + ram_i] = 4'd2;
        end
    end
"
            ),
            "{out}"
        );
    }

    #[test]
    fn words_left_after_the_blocks_are_a_run_of_their_own() {
        let out = contents(4096, 1, "[1; 4076] ++ [0; 20]");
        assert!(out.contains("ram_i < 3;"), "{out}");
        assert!(out.contains("for (ram_i = 0; ram_i < 1004; ram_i = ram_i + 1) begin\n            ram[3072 + ram_i] = 1'b1;"), "{out}");
    }

    #[test]
    fn a_run_past_2048_blocks_takes_a_third_loop() {
        let words = |count: u32| Contents::zeros(1, count);
        assert_eq!(steps(&words(2048 * 1024)), ["2 x2048 from 0"]);
        assert_eq!(
            steps(&words(2048 * 1024 + 1039)),
            ["3 x2 from 0", "1 x1039 from 2097152"]
        );
        let mut expected = vec!["3 x2 from 0".to_string(), "2 x3 from 2097152".to_string()];
        expected.extend((2100224..2100229).map(|address| format!("word {address}")));
        assert_eq!(steps(&words(2048 * 1024 + 3 * 1024 + 5)), expected);

        let out = contents(1 << 22, 1, "[0; 1 << 22]");
        assert!(
            out.contains(
                "    integer ram_i;
    integer ram_j;
    integer ram_k;
    initial begin
        for (ram_i = 0; ram_i < 4; ram_i = ram_i + 1) begin
            for (ram_j = 0; ram_j < 1024; ram_j = ram_j + 1) begin
                for (ram_k = 0; ram_k < 1024; ram_k = ram_k + 1) begin
                    ram[ram_i * 1048576 + ram_j * 1024 + ram_k] = 1'b0;
                end
            end
        end
    end
"
            ),
            "{out}"
        );
    }

    #[test]
    fn equal_words_around_other_words_are_loops() {
        let out = contents(128, 8, "[0; 50] ++ [1] ++ [0; 60] ++ [2, 3] ++ [0; 15]");
        assert!(
            out.contains(
                "        for (ram_i = 0; ram_i < 50; ram_i = ram_i + 1) begin
            ram[ram_i] = 8'd0;
        end
        ram[50] = 8'd1;
        for (ram_i = 0; ram_i < 60; ram_i = ram_i + 1) begin
            ram[51 + ram_i] = 8'd0;
        end
        ram[111] = 8'd2;
        ram[112] = 8'd3;
        ram[113] = 8'd0;
"
            ),
            "{out}"
        );
        assert!(out.contains("        ram[127] = 8'd0;\n    end\n"), "{out}");
    }

    /// The files of `M`, whose memory `ram` holds `words`.
    fn files(depth: u32, width: u32, words: &[u32]) -> Vec<(String, String)> {
        let address = crate::ir::address_width(depth);
        let init: Vec<String> = words.iter().map(u32::to_string).collect();
        let design = compile(
            SourceId::new(0),
            &format!(
                "module M(a: u<{address}>) -> (q: u<{width}>) {{
                    #[read(async)]
                    mem ram: [u<{width}>; {depth}] = [{}];
                    q = ram.read(a);
                }}",
                init.join(", ")
            ),
        )
        .unwrap();
        emit_files(&design)
    }

    #[test]
    fn many_single_words_go_to_a_memory_file() {
        // 256 words on their own lines stay in the module.
        let words: Vec<u32> = (0..512).map(|i| if i < 256 { i } else { 600 }).collect();
        let inline = files(512, 10, &words);
        assert_eq!(inline.len(), 1);
        assert!(inline[0].1.contains("        ram[255] = 10'hff;\n"));

        // With 257 the contents go to a file, the run included.
        let words: Vec<u32> = (0..512).map(|i| if i < 257 { i } else { 600 }).collect();
        let filed = files(512, 10, &words);
        let names: Vec<&str> = filed.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["M.v", "M.ram.mem"]);
        let module = &filed[0].1;
        assert!(
            module.contains(
                "    reg [9:0] ram [0:511];\n    initial $readmemh(\"M.ram.mem\", ram, 0, 511);\n"
            ),
            "{module}"
        );
        assert!(!module.contains("initial begin"), "{module}");
        assert!(!module.contains("integer"), "{module}");
        // Each word has the digits its width needs.
        assert!(filed[1].1.starts_with("000\n001\n"));
        assert_eq!(filed[1].1.lines().nth(256), Some("100"));
        assert_eq!(filed[1].1.lines().last(), Some("258"));
        assert_eq!(filed[1].1.lines().count(), 512);
    }

    #[test]
    fn memory_file_names_differ_in_more_than_case() {
        let names = |memories: &[&str]| {
            let memories: Vec<String> = memories.iter().map(|name| name.to_string()).collect();
            memory_file_names(&memories)
        };
        assert_eq!(names(&["rom", "Rom", "ROM"]), ["rom", "Rom__2", "ROM__3"]);
        // A memory really named as a suffixed one shares no file with it,
        // whichever comes first.
        assert_eq!(
            names(&["rom", "Rom", "Rom__2"]),
            ["rom", "Rom__2", "Rom__2__2"]
        );
        assert_eq!(
            names(&["rom", "rom__2", "Rom"]),
            ["rom", "rom__2", "Rom__3"]
        );
        assert_eq!(names(&["\\table ", "Table"]), ["table", "Table__2"]);
    }

    #[test]
    fn memories_named_alike_but_for_case_have_files_of_their_own() {
        // `Rom__2` is a real name, and it comes after the memory that takes
        // it as its file name.
        let words = |offset: u32| -> String {
            let words: Vec<String> = (0..512).map(|i| ((i + offset) % 512).to_string()).collect();
            words.join(", ")
        };
        let design = compile(
            SourceId::new(0),
            &format!(
                "module M(a: u<9>) -> (q: u<9>) {{
                    #[read(async)]
                    mem rom: [u<9>; 512] = [{}];
                    #[read(async)]
                    mem Rom: [u<9>; 512] = [{}];
                    #[read(async)]
                    mem Rom__2: [u<9>; 512] = [{}];
                    q = rom.read(a) ^ Rom.read(a) ^ Rom__2.read(a);
                }}",
                words(0),
                words(1),
                words(2)
            ),
        )
        .unwrap();
        let filed = emit_files(&design);
        let names: Vec<&str> = filed.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            ["M.v", "M.rom.mem", "M.Rom__2.mem", "M.Rom__2__2.mem"]
        );
        let module = &filed[0].1;
        for read in [
            "initial $readmemh(\"M.rom.mem\", rom, 0, 511);",
            "initial $readmemh(\"M.Rom__2.mem\", Rom, 0, 511);",
            "initial $readmemh(\"M.Rom__2__2.mem\", Rom__2, 0, 511);",
        ] {
            assert!(module.contains(read), "{module}");
        }
        // Each file holds its own memory's words.
        for (file, first) in filed[1..].iter().zip(["000", "001", "002"]) {
            assert!(file.1.starts_with(first), "{}", file.0);
        }
    }

    #[test]
    fn printed_modules_hold_every_memory() {
        let init: Vec<String> = (0..512).map(|i| i.to_string()).collect();
        let out = verilog(&format!(
            "module M(a: u<9>) -> (q: u<9>) {{
                #[read(async)]
                mem ram: [u<9>; 512] = [{}];
                q = ram.read(a);
            }}",
            init.join(", ")
        ));
        assert!(!out.contains("$readmemh"), "{out}");
        assert!(out.contains("        ram[511] = 9'h1ff;\n"), "{out}");
    }

    #[test]
    fn a_memory_file_keeps_the_names_of_the_printed_form() {
        // The file's run would need `ram_i`, which the wire named so avoids
        // in both forms.
        let words: Vec<String> = (0..512)
            .map(|i| {
                if i < 20 {
                    "7".to_string()
                } else {
                    i.to_string()
                }
            })
            .collect();
        let source = format!(
            "module M(a: u<9>, ram_i: u<9>) -> (q: u<9>) {{
                #[read(async)]
                mem ram: [u<9>; 512] = [{}];
                q = ram.read(a) ^ ram_i;
            }}",
            words.join(", ")
        );
        let design = compile(SourceId::new(0), &source).unwrap();
        let printed = verilog(&source);
        assert!(printed.contains("    integer ram_i_1;\n"), "{printed}");
        let filed = emit_files(&design);
        assert_eq!(filed.len(), 2);
        assert!(!filed[0].1.contains("ram_i_1"), "{}", filed[0].1);
    }

    #[test]
    fn a_memory_file_is_named_without_the_escape() {
        let init: Vec<String> = (0..257).map(|i| i.to_string()).collect();
        let design = compile(
            SourceId::new(0),
            &format!(
                "module M(a: u<9>) -> (q: u<9>) {{
                    #[read(async)]
                    mem table: [u<9>; 512] = [{}] ++ [0; 255];
                    q = table.read(a);
                }}",
                init.join(", ")
            ),
        )
        .unwrap();
        let filed = emit_files(&design);
        assert_eq!(filed[1].0, "M.table.mem");
        assert!(
            filed[0]
                .1
                .contains("    initial $readmemh(\"M.table.mem\", \\table , 0, 511);\n"),
            "{}",
            filed[0].1
        );
    }

    #[test]
    fn words_without_contents_are_not_assigned() {
        // As `#[init_file]` leaves them: contents for the first words only.
        let mut words = Contents::zeros(8, 64);
        words.truncate(20);
        assert_eq!(steps(&words), ["1 x20 from 0"]);
    }

    #[test]
    fn loop_variables_come_after_source_names() {
        let out = verilog(
            "module M(we: bool, a: u<5>, d: u<8>) -> (q: u<8>, r: u<8>) {
                #[read(async)]
                mem table: [u<8>; 32] = [7; 32];
                let table_i = d +% 1;
                comb { if we { table.write(a, table_i); } }
                q = table.read(a);
                r = table_i;
            }",
        );
        assert!(out.contains("    integer table_i_1;\n"), "{out}");
        assert!(
            out.contains("        \\table [table_i_1] = 8'd7;\n"),
            "{out}"
        );
        assert!(out.contains("    wire [7:0] table_i = d + 8'd1;"), "{out}");
    }

    #[test]
    fn a_masked_write_writes_each_element_with_a_part_select() {
        let out = verilog(
            "type Bytes = [u<8>; 2];
            type Strobes = [bool; 2];
            module M(a: u<2>, d: u<16>, s: u<2>, e: u<2>, t: u<2>)
                -> (q: u<16>, f: u<2>)
            {
                #[read(async)]
                mem ram: [Bytes; 4];
                #[read(async)]
                mem bits: [Strobes; 4];
                ram.write(a, Bytes::from_bits(d), Strobes::from_bits(s));
                bits.write(a, Strobes::from_bits(e), Strobes::from_bits(t));
                q = ram.read(a).bits();
                f = bits.read(a).bits();
            }",
        );
        assert!(out.contains("    reg [15:0] ram [0:3];\n"), "{out}");
        assert!(
            out.contains(
                "        if (s[0]) ram[a][7:0] <= d[7:0];\n        if (s[1]) ram[a][15:8] <= d[15:8];\n"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "        if (t[0]) bits[a][0] <= e[0];\n        if (t[1]) bits[a][1] <= e[1];\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn memories_use_the_inference_templates() {
        let out = verilog(
            "module M(we: bool, a: u<2>, d: u<4>) -> (old: u<4>, fresh: u<4>, now: u<4>, blank: u<4>) {
                mem table: [u<4>; 4] = [1, 2, 3, 4];
                #[read_during_write(new)]
                mem ram: [u<4>; 4];
                #[read(async)]
                mem sink: [u<4>; 2];
                #[read(async)]
                mem empty: [u<4>; 4];
                comb { if we { table.write(a, d); ram.write(a, d); } }
                sink.write(0, d);
                old = table.read(a);
                fresh = ram.read(a);
                now = table.read(a);
                blank = empty.read(a);
            }",
        );
        assert!(
            out.contains(
                "    reg [3:0] \\table  [0:3];\n    initial begin\n        \\table [0] = 4'd1;"
            ),
            "{out}"
        );
        assert!(out.contains("    reg [3:0] ram [0:3];\n"), "{out}");
        assert!(
            !out.contains("sink"),
            "a memory nothing reads is not emitted: {out}"
        );
        assert!(
            !out.contains("empty"),
            "a memory nothing writes holds only x: {out}"
        );
        assert!(out.contains(" = {4{1'bx}};"), "{out}");

        let table_block = out
            .split("    always @(posedge clk) begin\n")
            .find(|block| block.contains("\\table [a] <= d;"))
            .expect("table has an always block");
        // Generated names are built from the memory's name without its escape.
        assert!(
            table_block.starts_with("        if (table_t0) "),
            "{table_block}"
        );
        assert!(
            table_block.contains("table_rdata <= \\table [a];\n"),
            "{table_block}"
        );
        assert!(
            table_block.contains("table_rdata_1 <= \\table [a];\n"),
            "{table_block}"
        );

        assert!(out.contains("    reg [1:0] ram_raddr;\n"), "{out}");
        assert!(
            out.contains("    wire [3:0] ram_rdata = ram[ram_raddr];\n"),
            "{out}"
        );
        assert!(out.contains("ram_raddr <= a;"), "{out}");
    }

    #[test]
    fn assertions_are_checked_outside_reset_and_synthesis() {
        let out = verilog(
            "domain D { clock: c, reset: r_n async low }
            module M(a: u<4> @D) -> (y: u<4> @D) @D {
                y = a;
                assert a != 1, \"not one\";
                comb {
                    if a > 2 {
                        assume a != 7;
                        cover a == 9;
                    }
                }
            }",
        );
        let block = "`ifndef SYNTHESIS
    wire _t0 = 4'd2 < a;
    reg _cover0;
    initial _cover0 = 1'b0;
    always @(posedge c) begin
        if (!(!r_n)) begin
            if (!(a != 4'd1)) $error(\"not one\");
            if (_t0 && !(a != 4'd7)) $error(\"assume failed\");
            if (_t0 && a == 4'd9 && !_cover0) begin
                _cover0 <= 1'b1;
                $display(\"wire$cover %m 0\");
            end
        end
    end
`endif
";
        assert!(out.contains(block), "{out}");
        assert!(
            without_header(&out).starts_with(&format!(
                "{TIMESCALE}\nmodule M (\n    /* verilator lint_off UNUSEDSIGNAL */\n    input wire c,"
            )),
            "{out}"
        );
    }

    #[test]
    fn only_an_async_reset_waives_syncasyncnet() {
        let out = verilog(
            "domain D { clock: c, reset: r sync high }
            module M(a: bool @D) -> (y: bool @D) @D { y = a; assert a; }",
        );
        assert!(
            out.contains("    always @(posedge c) begin\n        if (!(r)) begin"),
            "{out}"
        );
        assert!(!out.contains("SYNCASYNCNET"), "{out}");

        // An async reset nothing is clocked by is in no sensitivity list.
        let unused = verilog(
            "domain D { clock: c, reset: r async high }
            module M(a: bool @D) -> (y: bool @D) @D { y = a; assert a; }",
        );
        assert!(!unused.contains("SYNCASYNCNET"), "{unused}");

        // An extern module that takes it may have it in one.
        let external = verilog(
            "domain D { clock: c, reset: r async high }
            extern module Ip(clk: clock @D, rst: reset @D) -> ();
            module M(a: bool @D) -> (y: bool @D) @D { let ip = Ip(); y = a; assert a; }",
        );
        assert!(external.contains("lint_off SYNCASYNCNET"), "{external}");
        let sync = verilog(
            "domain D { clock: c, reset: r sync high }
            extern module Ip(clk: clock @D, rst: reset @D) -> ();
            module M(a: bool @D) -> (y: bool @D) @D { let ip = Ip(); y = a; assert a; }",
        );
        assert!(!sync.contains("SYNCASYNCNET"), "{sync}");
    }

    #[test]
    fn a_register_that_asserts_an_async_reset_is_waived_where_it_is_declared() {
        let out = verilog(
            "module Src() -> (q: bool) { reg r: [bool; 2] = [false, false]; r.next = [!r[1], r[0]]; q = r[1]; }
            #[top]
            #[crossing]
            module T(d: bool) -> (y: bool) {
                let s = Src();
                #[reset(s)]
                reg x: bool = false;
                x.next = d;
                y = x;
            }",
        );
        // The register in `Src` that the reset is a bit of.
        assert!(
            out.contains(
                "    /* verilator lint_off SYNCASYNCNET */
    reg [1:0] r;
    /* verilator lint_on SYNCASYNCNET */
"
            ),
            "{out}"
        );
        assert_eq!(out.matches("lint_off SYNCASYNCNET").count(), 1, "{out}");
    }

    #[test]
    fn an_async_reset_alone_waives_nothing() {
        // Registers on an async reset, which nothing else reads.
        let out = verilog(
            "domain D { clock: c, reset: r_n async low }
            module M(a: u<4> @D) -> (y: u<4> @D) @D {
                reg q: u<4> = 0;
                q.next = q +% a;
                y = q;
            }",
        );
        assert!(out.contains("always @(posedge c or negedge r_n)"), "{out}");
        assert!(!out.contains("SYNCASYNCNET"), "{out}");

        // An own reset that only an output reads.
        let output = verilog(
            "module M(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
                z = raw;
            }",
        );
        assert!(output.contains("posedge raw"), "{output}");
        assert!(!output.contains("SYNCASYNCNET"), "{output}");

        // A register read as data whose bit is one term of an own reset:
        // Verilator follows no `||`.
        let term = verilog(
            "module M(raw: bool, a: u<4>) -> (y: u<4>) {
                reg c: u<4> = 0;
                c.next = c +% 1;
                #[reset(c[3] || raw)]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
            }",
        );
        assert!(term.contains("wire q_reset = c[3] | raw;"), "{term}");
        assert!(!term.contains("SYNCASYNCNET"), "{term}");

        // The other element of an array than the one such a register drives:
        // Verilator follows each bit to its own operand.
        let concatenated = verilog(
            "module M(a: u<4>, b: bool) -> (y: u<4>) {
                reg c: u<2> = 0;
                c.next = c +% 1;
                let w = [c[0], b];
                #[reset(w[1])]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
            }",
        );
        assert!(
            concatenated.contains("wire [1:0] w = {b, c[0]};"),
            "{concatenated}"
        );
        assert!(!concatenated.contains("SYNCASYNCNET"), "{concatenated}");
    }

    #[test]
    fn an_async_reset_is_followed_bit_by_bit() {
        // `raw` is read at an edge and `c` is not. Whether the waiver is there says whether
        // `reset`, a bit of what `declarations` build, is a bit of `raw`.
        let waived = |declarations: &str, reset: &str| {
            let out = verilog(&format!(
                "struct Pair {{ hi: bool, lo: bool }}
                module M(raw: bool, a: u<4>, c: u<2>) -> (y: u<4>, z: bool) {{
                    {declarations}
                    #[reset({reset})]
                    reg q: u<4> = 0;
                    q.next = a;
                    y = q;
                    reg seen: bool = false;
                    seen.next = raw;
                    z = seen;
                }}"
            ));
            out.contains("lint_off SYNCASYNCNET")
        };

        // An array repeat, and a repeat of an array.
        assert!(waived("let w = [raw; 3];", "w[2]"));
        assert!(waived("let w = [[c[0], raw]; 2];", "w[1][1]"));
        assert!(!waived("let w = [[c[0], raw]; 2];", "w[1][0]"));
        // An array, a struct and a concatenation.
        assert!(waived("let w = [c[0], raw];", "w[1]"));
        assert!(!waived("let w = [c[0], raw];", "w[0]"));
        assert!(waived("let w = Pair { hi: c[0], lo: raw };", "w.lo"));
        assert!(!waived("let w = Pair { hi: c[0], lo: raw };", "w.hi"));
        assert!(waived("let w = [raw; 2].bits() ++ c[0:0];", "w[2]"));
        assert!(!waived("let w = [raw; 2].bits() ++ c[0:0];", "w[0]"));
        // A slice of one, through a second wire.
        assert!(waived(
            "let w = [c[0], raw, c[1]]; let s = w.bits()[2:1];",
            "s[0]"
        ));
        assert!(!waived(
            "let w = [c[0], raw, c[1]]; let s = w.bits()[2:1];",
            "s[1]"
        ));
        // Extensions: the value, the zeros above it, and the copies of its top bit.
        assert!(waived("let w = raw as u<3>;", "w[0]"));
        assert!(!waived("let w = raw as u<3>;", "w[2]"));
        assert!(waived("let w: u<3> = (raw as u<1>).sign_extend();", "w[2]"));
        assert!(waived(
            "let w: u<5> = (raw as u<1> ++ c[0:0]).sign_extend();",
            "w[4]"
        ));
        assert!(!waived(
            "let w: u<5> = (c[0:0] ++ raw as u<1>).sign_extend();",
            "w[4]"
        ));
        // A reversal.
        assert!(waived("let w = (raw as u<1> ++ c).reverse();", "w[0]"));
        assert!(!waived("let w = (raw as u<1> ++ c).reverse();", "w[2]"));
        // No operator that computes is followed.
        assert!(!waived("let w = [!raw; 2];", "w[1]"));
    }

    #[test]
    fn a_reset_read_as_a_value_prints_as_its_port() {
        let out = verilog(
            "module M(we: bool) -> (y: u<8>, r: bool) {
                #[read(async)]
                mem m: [u<8>; 2] = [0, 0];
                comb { if we && !Sys.in_reset { m.write(0, m.read(0) +% 1); } }
                y = m.read(1);
                r = Sys.in_reset;
            }",
        );
        // The memory alone has no use for the reset. Reading it adds the port.
        assert!(
            out.contains(
                "module M (\n    input wire clk,\n    input wire rst,\n    input wire we,"
            ),
            "{out}"
        );
        assert!(out.contains("we & ~rst"), "{out}");
        assert!(out.contains("    assign r = rst;\n"), "{out}");
        assert!(!out.contains("lint_off"), "{out}");

        // An active-low reset reads as true while it is low.
        let low = verilog(
            "domain D { clock: c, reset: r_n sync low }
            module M() -> (y: bool @D) { y = D.in_reset; }",
        );
        assert!(
            low.contains("module M (\n    input wire r_n,\n    output wire y\n);"),
            "{low}"
        );
        assert!(low.contains("    assign y = ~r_n;\n"), "{low}");

        // A reset the module's instance drives is read from its wire.
        let driven = verilog(
            "module Watchdog(kick: bool) -> (expired: reset @Sys) {
                reg idle: u<3> = 0;
                idle.next = if kick { 0 } else { idle.sat_add(1) };
                expired = idle == 7;
            }
            #[top]
            module Top(kick: bool) -> (y: bool) {
                let w = Watchdog(kick);
                y = Sys.in_reset;
            }",
        );
        assert!(driven.contains("    wire rst;\n"), "{driven}");
        assert!(driven.contains(".expired(rst)"), "{driven}");
        assert!(driven.contains("    assign y = rst;\n"), "{driven}");
    }

    #[test]
    fn an_async_reset_read_as_a_value_at_an_edge_waives_syncasyncnet() {
        let source = "domain D { clock: c, reset: r async high }
            module M(we: bool @D) -> (y: u<8> @D, n: bool @D) @D {
                reg q: bool = false;
                q.next = !q;
                n = q;
                #[read(async)]
                mem m: [u<8>; 2] = [0, 0];
                comb { if we && !D.in_reset { m.write(0, m.read(0) +% 1); } }
                y = m.read(1);
            }";
        assert!(verilog(source).contains("SYNCASYNCNET"));
        // A sync reset asserts nothing asynchronously.
        assert!(!verilog(&source.replace("async high", "sync high")).contains("SYNCASYNCNET"));
    }

    #[test]
    fn an_async_reset_read_at_an_edge_waives_syncasyncnet() {
        let waived = |source: &str| {
            let out = verilog(source);
            assert!(out.contains("lint_off SYNCASYNCNET"), "{out}");
        };
        // An assertion checks its domain's reset in a clocked block.
        waived(
            "domain D { clock: c, reset: r_n async low }
            module M(a: u<4> @D) -> (y: u<4> @D) @D {
                reg q: u<4> = 0;
                q.next = a;
                y = q;
                assert q != 15;
            }",
        );
        // A bit of a register that reads itself.
        waived(
            "module M(a: u<4>) -> (y: u<4>) {
                reg phase: u<2> = 0;
                phase.next = phase +% 1;
                #[reset(phase[1])]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
            }",
        );
        // An own reset that is also a register's next value, both
        // printing as one wire.
        waived(
            "module M(a: u<4>) -> (y: u<4>) {
                reg c: bool = false;
                c.next = !c;
                #[reset(!c)]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
            }",
        );
        // A port written to a memory.
        waived(
            "module M(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
                #[read(async)]
                mem m: [bool; 4];
                m.write(a[1:0], raw);
                z = m.read(a[1:0]);
            }",
        );
        // A port that an extern module reads, whose blocks are not visible.
        waived(
            "extern module Ip(x: bool) -> ();
            module M(raw: bool, a: u<4>) -> (y: u<4>) {
                #[reset(raw)]
                reg q: u<4> = 0;
                q.next = a;
                y = q;
                let ip = Ip(raw);
            }",
        );
    }

    #[test]
    fn a_computed_reset_inside_a_wider_value_is_waived_where_it_is_alone() {
        // Verilator looks up no bit of `v`, so it reports the slice.
        let out = verilog(
            "module M(p: bool, n: bool, a: u<4>, s: bool) -> (y: u<4>, z: bool) {
                let v = [s, p || !n];
                #[reset(v[1])]
                reg r: u<4> = 0;
                r.next = a;
                y = r;
                reg q: bool = false;
                q.next = v[1];
                z = q;
            }",
        );
        assert!(
            out.contains(
                "    /* verilator lint_off SYNCASYNCNET */
    wire r_reset = v[1];
    /* verilator lint_on SYNCASYNCNET */
"
            ),
            "{out}"
        );
        assert_eq!(out.matches("lint_off SYNCASYNCNET").count(), 1, "{out}");
    }

    #[test]
    fn a_reset_read_at_an_edge_in_another_module_is_waived_at_the_top_port() {
        // The reset is a port of `Top`, and a register in `Sub` stores it.
        let out = verilog(
            "module Sub(x: bool) -> (y: bool) { reg q: bool = false; q.next = x; y = q; }
            #[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                #[reset(raw)]
                reg r: u<4> = 0;
                r.next = a;
                y = r;
                z = Sub(raw);
            }",
        );
        let port = "    /* verilator lint_off SYNCASYNCNET */
    input wire raw,
    /* verilator lint_on SYNCASYNCNET */
";
        assert!(out.contains(port), "{out}");
        assert_eq!(out.matches("lint_off SYNCASYNCNET").count(), 1, "{out}");

        // The reset is in `Sub`, and `Top` stores the port it comes from.
        let below = verilog(
            "module Sub(x: bool, a: u<4>) -> (y: u<4>) {
                #[reset(x)]
                reg r: u<4> = 0;
                r.next = a;
                y = r;
            }
            #[top]
            module Top(raw: bool, a: u<4>) -> (y: u<4>, z: bool) {
                y = Sub(raw, a);
                reg q: bool = false;
                q.next = raw;
                z = q;
            }",
        );
        assert!(below.contains(port), "{below}");
        assert_eq!(below.matches("lint_off SYNCASYNCNET").count(), 1, "{below}");

        // Two instances that each store only their own data.
        let apart = verilog(
            "module Sub(x: bool, a: u<4>) -> (y: u<4>) {
                #[reset(x)]
                reg r: u<4> = 0;
                r.next = a;
                y = r;
            }
            module Store(x: bool) -> (y: bool) { reg q: bool = false; q.next = x; y = q; }
            #[top]
            module Top(raw: bool, d: bool, a: u<4>) -> (y: u<4>, z: bool) {
                y = Sub(raw, a);
                z = Store(d);
            }",
        );
        assert!(!apart.contains("SYNCASYNCNET"), "{apart}");
    }

    #[test]
    fn a_port_as_own_reset_and_data_is_waived_where_it_is_declared() {
        let out = verilog(
            "module M(a: u<4>, d: u<8>) -> (y: u<8>, z: u<4>) {
                #[reset(d[0])]
                reg own: u<4> = 5;
                own.next = a;
                let next = d +% 1;
                reg q: u<8> = 0;
                q.next = next;
                y = q;
                z = own;
            }",
        );
        assert!(
            out.contains(
                "module M (
    input wire clk,
    input wire rst,
    input wire [3:0] a,
    /* verilator lint_off SYNCASYNCNET */
    input wire [7:0] d,
    /* verilator lint_on SYNCASYNCNET */"
            ),
            "{out}"
        );
        assert!(out.contains("    wire own_reset = d[0];\n"), "{out}");
        assert!(out.contains("    wire [7:0] next = d + 8'd1;\n"), "{out}");
        assert_eq!(out.matches("lint_off SYNCASYNCNET").count(), 1, "{out}");
    }

    #[test]
    fn an_own_reset_has_its_own_async_block() {
        let out = verilog(
            "module M(go: bool, d: u<4>) -> (y: u<4>, z: u<4>, w: u<4>) {
                #[reset(go)]
                reg a: u<4> = 3;
                a.next = d;
                #[reset(go)]
                reg b: u<4> = 5;
                b.next = d;
                reg c: u<4> = 1;
                c.next = d;
                y = a ^ b;
                z = c;
                #[reset(false)]
                reg e: u<4> = 9;
                e.next = d;
                w = e;
            }",
        );
        assert!(
            out.contains(
                "    always @(posedge clk or posedge go) begin
        if (go) begin
            a <= 4'd3;
            b <= 4'd5;
        end else begin
            a <= d;
            b <= d;
        end
    end"
            ),
            "{out}"
        );
        assert!(
            out.contains(
                "    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd1;
        end else begin
            c <= d;
        end
    end"
            ),
            "{out}"
        );
        // Never reset, and still starting at its reset value.
        assert!(out.contains("initial e = 4'd9;"), "{out}");
        assert!(
            out.contains("    always @(posedge clk) begin\n        e <= d;\n    end"),
            "{out}"
        );
    }

    #[test]
    fn an_escaped_own_reset_keeps_its_terminating_space() {
        let out = verilog(
            "module M(event: bool, d: u<4>) -> (y: u<4>) {
                #[reset(event)]
                reg a: u<4> = 3;
                a.next = d;
                y = a;
            }",
        );
        assert!(
            out.contains(
                "    always @(posedge clk or posedge \\event ) begin\n        if (\\event ) begin"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_register_always_in_reset_loads_its_reset_value() {
        let out = verilog(
            "module M(d: u<4>) -> (y: u<4>) {
                #[reset(true)]
                reg a: u<4> = 3;
                a.next = d;
                y = a;
            }",
        );
        assert!(out.contains("initial a = 4'd3;"), "{out}");
        assert!(
            out.contains("    always @(posedge clk) begin\n        a <= 4'd3;\n    end"),
            "{out}"
        );
        assert!(!out.contains("posedge 1"), "{out}");
        // Nothing reads its next value.
        assert!(waived(&out, "input wire [3:0] d,"), "{out}");
    }

    #[test]
    fn commutative_expressions_with_swapped_operands_print_as_one_wire() {
        let out = verilog(
            "enum Mode { Off, Slow, Fast }
            module M(m: Mode, a: u<8>, b: u<8>, c: bool) -> (
                x: bool, y: bool, s: u<8>, t: u<8>, d: u<8>, e: u<8>,
            ) {
                x = (Mode::Fast == m) ^ c;
                y = (m == Mode::Fast) & c;
                s = (a +% b) ^ a;
                t = (b +% a) | b;
                d = (a -% b) ^ a;
                e = (b -% a) | b;
            }",
        );
        assert!(out.contains("wire m_is_Fast = Mode_Fast == m;"), "{out}");
        assert!(!out.contains("m_is_Fast_1"), "{out}");
        assert!(out.contains("assign y = m_is_Fast & c;"), "{out}");
        assert_eq!(out.matches("a + b").count(), 1, "{out}");
        assert!(!out.contains("b + a"), "{out}");
        assert!(out.contains("a - b"), "{out}");
        assert!(out.contains("b - a"), "{out}");
    }

    #[test]
    fn a_register_always_in_reset_reads_no_variant() {
        let out = verilog(
            "enum S { A, B, C }
            module M(go: bool) -> (y: S) {
                #[reset(true)]
                reg s: S = S::A;
                s.next = if go { S::B } else { S::C };
                y = s;
            }",
        );
        assert!(!out.contains("localparam"), "{out}");
        assert!(waived(&out, "input wire go,"), "{out}");
    }

    #[test]
    fn a_reset_output_drives_the_reset_wire() {
        let out = verilog(
            "domain D { clock: dclk, reset: drst_n sync low }
            module Gen(go: bool @D) -> (r: reset @D) {
                reg seen: bool @D = true;
                seen.next = go;
                r = seen;
            }
            #[top]
            module T(go: bool @D) -> (y: u<4> @D) {
                let g = Gen(go);
                reg c: u<4> @D = 0;
                c.next = c +% 1;
                y = c;
            }",
        );
        // The output holds the level of the active-low reset.
        let driver = out
            .split_once("assign r = ")
            .and_then(|(_, rest)| rest.split_once(';'))
            .expect("`r` is assigned")
            .0;
        assert_eq!(driver, "~seen", "{out}");
        assert!(out.contains("    wire drst_n;\n"), "{out}");
        assert!(out.contains(".r(drst_n)"), "{out}");
        assert!(
            without_header(&out).starts_with(&format!(
                "{TIMESCALE}\nmodule Gen (\n    input wire dclk,\n    input wire drst_n,"
            )),
            "{out}"
        );
        let top = &out[out.find("module T (").expect("the top module")..];
        assert!(!top.contains("input wire drst_n"), "{top}");
    }

    #[test]
    fn a_domain_without_reset_checks_assertions_at_every_edge() {
        let out = verilog(
            "domain D { clock: c }
            module M(a: bool @D) -> (y: bool @D) @D { y = a; assert a; }",
        );
        assert!(
            out.contains(
                "    always @(posedge c) begin\n        if (!a) $error(\"assert failed\");\n    end"
            ),
            "{out}"
        );
    }

    #[test]
    fn messages_print_as_written() {
        assert_eq!(string_literal("50% \"done\""), r#""50%% \"done\"""#);
        assert_eq!(
            string_literal("`a`\\\n\u{e9}"),
            r#""\140a\140\\\n\303\251""#
        );
    }

    #[test]
    fn escaped_names_in_assertions_keep_their_terminating_space() {
        let out = verilog(
            "module M(a: u<4>) -> (y: u<4>) {
                let logic = a != 3;
                let bit = a != 4;
                y = a;
                comb {
                    if logic {
                        assert logic;
                        cover bit;
                    }
                }
            }",
        );
        assert!(
            out.contains("if (\\logic  && !\\logic ) $error(\"assert failed\");"),
            "{out}"
        );
        assert!(
            out.contains("if (\\logic  && \\bit  && !_cover0) begin"),
            "{out}"
        );
    }

    #[test]
    fn extern_instances_use_their_external_names_and_parameters() {
        let out = verilog(
            r#"domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }
            domain Fb { clock: clk_fb, period_ps: 10_000 }
            domain Spare { clock: clk_spare, period_ps: 5_000 }
            const OFF: s<4> = -3;

            #[name("PLLE2_BASE"), params(MULT = 10, BIG = 1 << 40, OFF = OFF, MODE = "x\"y")]
            extern module Pll(
                #[name("CLKIN1")] clk_in: clock @Sys,
                #[name("CLKFBIN")] fb_in: clock @Fb,
            ) -> (
                #[name("CLKOUT0")] clk_out: clock @Pix,
                #[name("CLKOUT1")] spare: clock @Spare,
                #[name("CLKFBOUT")] fb_out: clock @Fb,
                #[name("LOCKED")] locked: bool,
            );

            extern module Pad(i: bool, io: inout bool) -> ();

            #[top]
            module Top(a: bool, pad: inout bool) -> (count: u<4> @Pix) {
                let pll = Pll();
                Pad(a, pad);
                reg c: u<4> @Pix = 0;
                c.next = c +% 1;
                count = c;
            }"#,
        );
        // Only `Top` is emitted. Its ports are `Sys`'s clock for the PLL, the
        // reset of `Pix`, and `inout` ports after the outputs.
        assert_eq!(out.matches("endmodule").count(), 1, "{out}");
        assert!(
            out.contains(
                "module Top (\n    input wire clk,\n    input wire rst_pix,\n    input wire a,\n    output wire [3:0] count,\n    inout wire pad\n);"
            ),
            "{out}"
        );
        // The clocks it sources and needs are wires, and the spare output is unconnected.
        assert!(
            out.contains("    wire clk_pix;\n    wire clk_fb;\n"),
            "{out}"
        );
        assert!(
            out.contains(
                r#"    /* verilator lint_off PINCONNECTEMPTY */
    PLLE2_BASE #(.MULT(10), .BIG(41'd1099511627776), .OFF(-4'sd3), .MODE("x\"y")) pll (
        .CLKIN1(clk),
        .CLKFBIN(clk_fb),
        .CLKOUT0(clk_pix),
        .CLKOUT1(),
        .CLKFBOUT(clk_fb),
        .LOCKED()
    );
    /* verilator lint_on PINCONNECTEMPTY */"#
            ),
            "{out}"
        );
        assert!(out.contains(", .io(pad));"), "{out}");
    }

    #[test]
    fn parameters_print_as_verilog_literals() {
        let int = |value: i64| param_literal(&Param::Int(value.into()));
        assert_eq!(int(i64::from(i32::MAX)), "2147483647");
        assert_eq!(int(i64::from(i32::MIN)), "-2147483648");
        assert_eq!(int(1 << 31), "32'd2147483648");
        assert_eq!(int(-(1 << 31) - 1), "-33'sd2147483649");
        assert_eq!(param_literal(&Param::Bool(false)), "1'b0");
        assert_eq!(param_literal(&Param::Str("a\\%\n".into())), r#""a\\%\n""#);
        let constant = |value: u64, width: u32, signed: bool| {
            param_literal(&Param::Constant {
                bits: Bits::from_u64(value, width),
                signed,
            })
        };
        assert_eq!(constant(200, 8, false), "8'd200");
        assert_eq!(constant(5, 8, true), "8'sd5");
        assert_eq!(constant(0x80, 8, true), "-8'sd128");
    }

    #[test]
    fn escaped_names_in_clock_and_inout_connections_keep_their_terminating_space() {
        let out = verilog(
            "domain D { clock: int, period_ps: 10_000 }
            extern module Ip(c: clock @D, io: inout bool) -> ();
            extern module Osc() -> (o: clock @D);
            module Use() -> (y: bool @D) {
                reg r: bool @D = false;
                r.next = !r;
                y = r;
            }
            #[top]
            module Top(logic: inout bool) -> (y: bool @D) {
                let osc = Osc();
                Ip(logic);
                y = Use();
            }",
        );
        assert!(out.contains("wire \\int ;"), "{out}");
        assert!(out.contains("(.o(\\int ));"), "{out}");
        assert!(out.contains("(.c(\\int ), .io(\\logic ));"), "{out}");
        assert!(out.contains("(.\\int (\\int ), .y("), "{out}");
    }

    #[test]
    fn constants_print_where_they_are_read() {
        let out = verilog(
            "module M(en: bool) -> (count: u<8>) {
                reg c: u<8> = 0;
                c.next = if en { c +% 1 } else { c };
                count = c;
            }",
        );
        assert!(out.contains("c <= en ? c + 8'd1 : c;"), "{out}");
        assert!(!out.contains(" = 8'd1;"), "{out}");
    }

    #[test]
    fn a_selected_constant_keeps_its_wire() {
        let out = verilog(
            "struct Cfg { step: u<8>, limit: u<8> }
            const CFG: Cfg = Cfg { step: 3, limit: 12 };
            module M(x: u<8>) -> (y: u<8>) { y = x +% CFG.step; }",
        );
        let declaration = out
            .lines()
            .find(|line| line.ends_with(" = 16'h30c;"))
            .unwrap_or_else(|| panic!("{out}"));
        let base = declaration
            .trim()
            .strip_prefix("wire [15:0] ")
            .and_then(|rest| rest.strip_suffix(" = 16'h30c;"))
            .unwrap_or_else(|| panic!("{out}"));
        assert!(out.contains(&format!(" = x + {base}[15:8];")), "{out}");
        assert!(!out.contains("16'h30c["), "{out}");
    }

    #[test]
    fn aliases_are_not_declared() {
        let out = verilog(
            "module Pass(x: u<4>) -> (y: u<4>) { y = x; }
            #[top]
            module Top(a: u<4>) -> (y: u<4>) { y = Pass(a); }",
        );
        assert!(out.contains("    assign y = x;\n"), "{out}");
        assert!(out.contains(" (.x(a), .y(Pass_0_y));"), "{out}");
        assert!(!out.contains(" = a;"), "{out}");
        assert!(!out.contains(" = x;\n    assign"), "{out}");
    }

    #[test]
    fn named_wires_take_the_operator_of_their_temporary() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: u<4>) {
                reg r: u<4> = 0;
                let sum = a +% b;
                let held = r;
                r.next = sum;
                y = held;
            }",
        );
        assert!(out.contains("    wire [3:0] sum = a + b;\n"), "{out}");
        assert!(out.contains("    wire [3:0] held = r;\n"), "{out}");
        assert!(out.contains("r <= sum;"), "{out}");
        assert!(out.contains("assign y = held;"), "{out}");
    }

    #[test]
    fn an_output_takes_the_operator_of_a_temporary_others_read() {
        let out = verilog(
            "module Adder(a: u<8>, b: u<8>) -> (sum: u<9>, low: u<8>, carry: bool) {
                sum = a + b;
                low = sum.trunc::<8>();
                carry = sum != (low as u<9>);
            }",
        );
        assert!(
            holds_in_order(
                &out,
                &[
                    ");",
                    "assign sum = {1'b0, a} + {1'b0, b};",
                    "assign low = sum[7:0];",
                    "assign carry = sum != {1'b0, low};",
                    "endmodule",
                ]
            ),
            "{out}"
        );
        assert!(!out.contains("    wire "), "{out}");
    }

    #[test]
    fn the_first_of_two_outputs_with_one_temporary_takes_it() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>) -> (x: u<8>, y: u<8>) {
                x = a ^ b;
                y = a ^ b;
            }",
        );
        assert!(out.contains("    assign x = a ^ b;\n"), "{out}");
        assert!(out.contains("    assign y = x;\n"), "{out}");
        assert!(!out.contains("_t0"), "{out}");
    }

    #[test]
    fn outputs_that_take_no_temporary_keep_its_wire() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>, sel: u<2>, d: s<8>)
                -> (n: u<8>, w: u<9>, sd: s<9>, low: u<4>, m: u<8>) {
                let s = a & b;
                n = s;
                w = s + 1;
                sd = d + d;
                low = sd.bits().trunc::<4>();
                m = match sel { 0 => a, 1 => b, 2 => a | b, _ => a ^ 15 };
            }",
        );
        // A named wire takes the temporary first.
        assert!(out.contains("    wire [7:0] s = a & b;\n"), "{out}");
        assert!(out.contains("    assign n = s;\n"), "{out}");
        // A signed output keeps the unsigned wire, which others read.
        assert!(
            out.contains("    wire [8:0] sd_t1 = sd_t0 + sd_t0;\n"),
            "{out}"
        );
        assert!(out.contains("    assign sd = $signed(sd_t1);\n"), "{out}");
        assert!(out.contains("    assign low = sd_t1[3:0];\n"), "{out}");
        // A chain is a `reg`, which an `output wire` cannot be.
        assert!(out.contains("    reg [7:0] m_t0;\n"), "{out}");
        assert!(out.contains("    assign m = m_t0;\n"), "{out}");
    }

    #[test]
    fn an_output_that_takes_a_temporary_owns_those_under_it() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>) -> (x: u<8>, y: u<8>) {
                x = y ^ 1;
                y = (a * b).trunc::<8>();
            }",
        );
        assert!(out.contains("    wire [15:0] y_t0 = a * b;\n"), "{out}");
        assert!(out.contains("    assign x = y ^ 8'd1;\n"), "{out}");
        assert!(out.contains("    assign y = y_t0[7:0];\n"), "{out}");
    }

    #[test]
    fn an_output_read_by_an_instance_and_a_sensitivity_list_is_named() {
        let out = verilog(
            "module Inc(x: u<8>) -> (y: u<8>) { y = x +% 1; }
            #[top]
            module M(a: u<8>, b: u<8>, d: bool, e: bool)
                -> (s: u<8>, t: u<8>, r: bool, q: u<8>) {
                s = a ^ b;
                let inc = Inc(x: s);
                t = inc.y;
                reg p: bool = false;
                reg h: bool = false;
                p.next = d;
                h.next = e;
                r = p || h;
                #[reset(r)]
                reg c: u<8> = 0;
                c.next = c +% 1;
                q = c;
            }",
        );
        assert!(out.contains(".x(s)"), "{out}");
        assert!(
            out.contains("always @(posedge clk or posedge r) begin"),
            "{out}"
        );
        assert!(!out.contains("c_reset"), "{out}");
        assert!(out.contains("    assign s = a ^ b;\n"), "{out}");
        assert!(out.contains("    assign r = p | h;\n"), "{out}");
    }

    #[test]
    fn a_variant_test_of_a_tag_an_output_takes_is_named_after_it() {
        let out = verilog(
            "enum State { Idle, Run(u<4>), Done }
            module M(start: bool) -> (tag: u<2>, busy: bool) {
                reg state: State = State::Idle;
                comb {
                    match state {
                        State::Idle => { if start { state.next = State::Run(3); } }
                        State::Run(0) => { state.next = State::Done; }
                        State::Run(n) => { state.next = State::Run(n -% 1); }
                        State::Done => { state.next = State::Idle; }
                    }
                }
                tag = state.bits()[5:4];
                busy = match state { State::Run(_) => true, _ => false };
            }",
        );
        assert!(
            out.contains("    wire tag_is_Run = tag == State_Run;\n"),
            "{out}"
        );
        assert!(out.contains("    assign tag = state[5:4];\n"), "{out}");
        assert!(!out.contains("state_tag"), "{out}");
    }

    #[test]
    fn an_enum_value_an_output_takes_names_its_tag() {
        let out = verilog(
            "enum State { Idle, Run(u<4>), Done }
            module M(start: bool, n: u<4>) -> (o: State, busy: bool, left: u<4>) {
                o = if start { State::Run(n) } else { State::Idle };
                busy = match o { State::Run(_) => true, _ => false };
                left = match o { State::Run(k) => k, _ => 0 };
            }",
        );
        assert!(
            holds_in_order(
                &out,
                &[
                    "wire [1:0] o_tag = o[5:4];",
                    "wire o_is_Run = o_tag == State_Run;",
                    "assign o = start ? {State_Run, n} : {State_Idle, 4'd0};",
                    "assign left = o_is_Run ? o[3:0] : 4'd0;",
                ]
            ),
            "{out}"
        );
    }

    #[test]
    fn readers_name_an_escaped_output() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>) -> (tagged: u<8>, low: u<4>, z: bool) {
                tagged = a ^ b;
                low = tagged.trunc::<4>();
                z = tagged == 0;
            }",
        );
        assert!(out.contains("    assign \\tagged = a ^ b;\n"), "{out}");
        assert!(out.contains("    assign low = \\tagged [3:0];\n"), "{out}");
        assert!(out.contains("    assign z = \\tagged == 8'd0;\n"), "{out}");
    }

    #[test]
    fn an_output_takes_the_operator_of_a_temporary_only_it_reads() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>, s: s<4>) -> (y: u<4>, z: s<4>) {
                y = a +% b;
                z = s +% s;
            }",
        );
        assert!(out.contains("    assign y = a + b;\n"), "{out}");
        // A signed output reads the temporary inside its conversion.
        assert!(
            out.contains("    assign z = $signed(s_u + s_u);\n"),
            "{out}"
        );
    }

    #[test]
    fn identical_expressions_print_as_one_wire() {
        let out = verilog(
            "module M(a: u<4>) -> (y: u<4>, z: u<4>) {
                reg r: u<4> = 0;
                r.next = a +% 1;
                y = a +% 1;
                z = r;
            }",
        );
        assert_eq!(out.matches(" = a + 4'd1;").count(), 1, "{out}");
        // The output takes it, and the register names the output.
        assert!(out.contains("assign y = a + 4'd1;"), "{out}");
        assert!(out.contains("r <= y;"), "{out}");
    }

    #[test]
    fn a_later_equal_expression_names_the_wire_that_took_it() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: u<4>, z: u<4>) {
                reg r: u<4> = 0;
                let sum = a +% b;
                r.next = sum;
                y = a +% b;
                z = r;
            }",
        );
        assert!(out.contains("    wire [3:0] sum = a + b;\n"), "{out}");
        assert_eq!(out.matches("a + b").count(), 1, "{out}");
        assert!(out.contains("assign y = sum;"), "{out}");
    }

    #[test]
    fn unread_signals_are_not_emitted_whatever_their_name() {
        // The first assignment to `y` leaves `a + b` unread.
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: u<4>) {
                let debug = a ^ b;
                #[name(\"probe\")]
                let pinned = a & b;
                comb {
                    y = a +% b;
                    y = a -% b;
                }
            }",
        );
        assert!(!out.contains("a + b"), "{out}");
        assert!(!out.contains("debug"), "{out}");
        assert!(!out.contains("probe"), "{out}");
        assert!(!out.contains("lint_off"), "{out}");
        assert!(out.contains("assign y = a - b;"), "{out}");
    }

    #[test]
    fn an_unread_ordering_waives_nothing() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: bool) {
                comb {
                    y = a < b;
                    y = a == b;
                }
            }",
        );
        assert!(!out.contains("CMPCONST"), "{out}");
        assert!(!out.contains("UNSIGNED"), "{out}");
    }

    #[test]
    fn literals_are_bits_decimal_or_hex() {
        let out = verilog(
            "module M(a: u<8>, b: bool) -> (y: u<8>, z: u<8>, w: bool) {
                reg r: u<8> = 0x9e;
                r.next = a;
                y = a ^ 200;
                z = r +% 9;
                w = b == true;
            }",
        );
        assert!(out.contains("assign y = a ^ 8'hc8;"), "{out}");
        assert!(out.contains("assign z = r + 8'd9;"), "{out}");
        assert!(out.contains("assign w = b == 1'b1;"), "{out}");
        assert!(out.contains("initial r = 8'h9e;"), "{out}");
        assert!(out.contains("r <= 8'h9e;"), "{out}");
    }

    #[test]
    fn a_constant_shift_amount_is_a_plain_number() {
        let out = verilog(
            "fn shl(x: u<64>, n: u<64>) -> u<64> { x << n }
            module M(x: u<128>, s: s<8>, w: u<64>) -> (y: u<128>, z: s<8>, v: u<64>) {
                y = x << 23;
                z = s >> 1;
                v = shl(w, 0x80000000);
            }",
        );
        assert!(out.contains("assign y = x << 23;"), "{out}");
        let shift = "assign z = $signed($unsigned($signed(s_u) >>> 1));";
        assert!(out.contains(shift), "{out}");
        // An unsized number has 32 bits, so a larger amount stays sized.
        assert!(out.contains("assign v = w << 64'h80000000;"), "{out}");
    }

    #[test]
    fn an_unread_sync_read_is_not_emitted_with_its_address_register() {
        // The first assignment to `y` leaves the read unread.
        let out = verilog(
            "module M(we: bool, a: u<2>, d: u<4>) -> (y: u<4>) {
                #[read_during_write(new)]
                mem ram: [u<4>; 4];
                comb {
                    if we { ram.write(a, d); }
                    y = ram.read(a);
                    y = d;
                }
            }",
        );
        assert!(!out.contains("reg [1:0]"), "{out}");
        // Nothing else reads the memory, so it goes too, and so do its
        // write port and the clock.
        assert!(!out.contains("ram"), "{out}");
        assert!(waived(&out, "input wire we,"), "{out}");
        assert!(waived(&out, "input wire clk,"), "{out}");
        assert!(out.contains("assign y = d;"), "{out}");
    }

    #[test]
    fn an_unread_register_is_not_emitted_with_what_only_it_reads() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>) -> (y: u<8>, z: u<8>) {
                reg spare: u<8> = 0;
                spare.next = a +% b;
                reg kept: u<8> = 0;
                kept.next = a ^ b;
                y = a;
                z = kept;
            }",
        );
        assert!(!out.contains("a + b"), "{out}");
        assert!(!out.contains("spare"), "{out}");
        assert!(out.contains("    reg [7:0] kept;\n"), "{out}");
        assert!(out.contains("kept <= a ^ b;"), "{out}");
    }

    #[test]
    fn an_unread_named_wire_leaves_its_temporary_to_the_next() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: u<4>) {
                reg r: u<4> = 0;
                let first = a +% b;
                let second = a +% b;
                r.next = second;
                y = r;
            }",
        );
        assert!(!out.contains("first"), "{out}");
        assert!(out.contains("    wire [3:0] second = a + b;\n"), "{out}");
        assert!(out.contains("r <= second;"), "{out}");
    }

    #[test]
    fn a_clock_nothing_emitted_reads_is_waived() {
        let out = verilog(
            "module M(a: u<8>) -> (y: u<8>) {
                reg spare: u<8> = 0;
                spare.next = a;
                y = a;
            }",
        );
        assert!(!out.contains("always"), "{out}");
        assert!(waived(&out, "input wire clk,"), "{out}");
        assert!(waived(&out, "input wire rst,"), "{out}");
    }

    /// What `assign y = ` prints for `y = expression;` in a module whose
    /// inputs are `a`, `b` and `c` of `u<8>`, `n` of `u<3>`, and `s`, `t`
    /// and `u` of `bool`, with `y` of type `output`.
    fn printed(expression: &str, output: &str) -> String {
        let out = verilog(&format!(
            "module M(a: u<8>, b: u<8>, c: u<8>, n: u<3>, s: bool, t: bool, u: bool)
                -> (y: {output}) {{ y = {expression}; }}"
        ));
        let line = out
            .lines()
            .find_map(|line| line.strip_prefix("    assign y = "))
            .unwrap_or_else(|| panic!("{out}"));
        assert_eq!(
            out.matches(" = ").count(),
            1,
            "nothing but the output is declared: {out}"
        );
        line.strip_suffix(';').unwrap().to_string()
    }

    #[test]
    fn operands_print_by_precedence() {
        let cases = [
            // A lower precedence below a higher one.
            ("(a +% b) *% c", "(a + b) * c"),
            ("a *% b +% c", "a * b + c"),
            ("(a << n) +% b", "(a << n) + b"),
            ("a & (b | c)", "a & (b | c)"),
            ("(a ^ b) & c", "(a ^ b) & c"),
            // Every binary operator associates to the left.
            ("(a -% b) -% c", "a - b - c"),
            ("a -% (b -% c)", "a - (b - c)"),
            ("a -% (b +% c)", "a - (b + c)"),
            ("a +% (b -% c)", "a + (b - c)"),
            ("a / (b *% c)", "a / (b * c)"),
            ("a % (b / c)", "a % (b / c)"),
            ("a << (n >> 1)", "a << (n >> 1)"),
            // Except the same associative operator.
            ("a +% (b +% c)", "a + b + c"),
            ("a *% (b *% c)", "a * b * c"),
            ("a & (b & c)", "a & b & c"),
            ("a | (b | c)", "a | b | c"),
            ("a ^ (b ^ c)", "a ^ b ^ c"),
        ];
        for (source, expected) in cases {
            assert_eq!(printed(source, "u<8>"), expected, "{source}");
        }
    }

    #[test]
    fn bitwise_operators_and_comparisons_that_mix_are_parenthesized() {
        let cases = [
            ("a | (b & c)", "u<8>", "a | (b & c)"),
            ("(a & b) | c", "u<8>", "(a & b) | c"),
            ("(a ^ b) | c", "u<8>", "(a ^ b) | c"),
            ("a ^ (b & c)", "u<8>", "a ^ (b & c)"),
            ("(a == b) & s", "bool", "(a == b) & s"),
            ("s | (a != b)", "bool", "s | (a != b)"),
            ("(a < b) ^ s", "bool", "(a < b) ^ s"),
            ("(a < b) == s", "bool", "(a < b) == s"),
            ("(a == b) == s", "bool", "(a == b) == s"),
            ("s != (a <= b)", "bool", "s != (a <= b)"),
        ];
        for (source, output, expected) in cases {
            assert_eq!(printed(source, output), expected, "{source}");
        }
    }

    #[test]
    fn arithmetic_in_a_bitwise_operator_is_parenthesized() {
        assert_eq!(printed("(a +% b) & c", "u<8>"), "(a + b) & c");
        assert_eq!(printed("a | (b *% c)", "u<8>"), "a | (b * c)");
        assert_eq!(printed("(a -% b) ^ (a / c)", "u<8>"), "(a - b) ^ (a / c)");
        assert_eq!(printed("(a % b) | c", "u<8>"), "(a % b) | c");
    }

    #[test]
    fn arithmetic_in_a_shift_is_parenthesized() {
        assert_eq!(printed("(a +% b) >> n", "u<8>"), "(a + b) >> n");
        assert_eq!(printed("(a -% b) << n", "u<8>"), "(a - b) << n");
        assert_eq!(printed("(a *% b) << n", "u<8>"), "(a * b) << n");
        assert_eq!(printed("a << (n +% 1)", "u<8>"), "a << (n + 3'd1)");
        // A shift binds tighter than a bitwise operator.
        assert_eq!(printed("a | (b >> n)", "u<8>"), "a | b >> n");
    }

    #[test]
    fn a_unary_operand_is_a_name_or_parenthesized() {
        assert_eq!(printed("!(a & b)", "u<8>"), "~(a & b)");
        assert_eq!(printed("!(a +% b)", "u<8>"), "~(a + b)");
        assert_eq!(printed("!a & b", "u<8>"), "~a & b");
        // `^~a` and `~&a` would be other operators.
        assert_eq!(printed("(!a).parity()", "bool"), "^(~a)");
        assert_eq!(printed("!(a.all())", "bool"), "~(&a)");
        assert_eq!(printed("(a | b).any()", "bool"), "|(a | b)");
        assert_eq!(printed("!(a[2:0] ++ b[4:0])", "u<8>"), "~{a[2:0], b[4:0]}");
    }

    #[test]
    fn a_choice_is_parenthesized_except_as_the_last_arm() {
        let cases = [
            ("(if s { a } else { b }) +% c", "(s ? a : b) + c"),
            ("c & (if s { a } else { b })", "c & (s ? a : b)"),
            (
                "if s { if t { a } else { b } } else { c }",
                "s ? (t ? a : b) : c",
            ),
            ("if s { a } else if t { b } else { c }", "s ? a : t ? b : c"),
            (
                "if (if s { t } else { u }) { a } else { b }",
                "(s ? t : u) ? a : b",
            ),
            (
                "if a == b { a +% c } else { b | c }",
                "a == b ? a + c : b | c",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(printed(source, "u<8>"), expected, "{source}");
        }
    }

    #[test]
    fn signed_operators_nest_inside_their_conversions() {
        let out = verilog(
            "module M(c: s<8>, d: s<8>, n: u<3>) -> (y: bool, z: s<8>) {
                y = (c +% d) < (c -% d);
                z = (c ^ d) >> (n +% 1);
            }",
        );
        assert!(
            out.contains("assign y = $signed(c_u + d_u) < $signed(c_u - d_u);"),
            "{out}"
        );
        assert!(
            out.contains("$unsigned($signed(c_u ^ d_u) >>> (n + 3'd1))"),
            "{out}"
        );
    }

    #[test]
    fn a_temporary_read_twice_keeps_its_wire() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>) -> (y: u<8>, z: u<8>) {
                y = (a +% b) & (a +% b);
                z = (a -% b) ^ 1;
            }",
        );
        let line = out
            .lines()
            .find(|line| line.ends_with(" = a + b;"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire [7:0] ").unwrap();
        let wire = wire.strip_suffix(" = a + b;").unwrap();
        assert!(
            out.contains(&format!("assign y = {wire} & {wire};")),
            "{out}"
        );
        assert!(out.contains("assign z = (a - b) ^ 8'd1;"), "{out}");
    }

    #[test]
    fn a_selected_temporary_keeps_its_wire() {
        let out = verilog(
            "module M(a: u<8>, b: u<8>, c: s<4>, d: s<4>)
                -> (y: u<4>, z: u<8>, w: s<8>) {
                y = (a +% b)[5:2];
                z = (a -% b).reverse();
                w = (c +% d) as s<8>;
            }",
        );
        let named = |expression: &str| {
            let suffix = format!(" = {expression};");
            let line = out
                .lines()
                .find(|line| line.ends_with(&suffix))
                .unwrap_or_else(|| panic!("{out}"));
            let name = line.trim().split(' ').nth(2).unwrap();
            name.to_string()
        };
        let sum = named("a + b");
        assert!(out.contains(&format!("assign y = {sum}[5:2];")), "{out}");
        let difference = named("a - b");
        assert!(
            out.contains(&format!("{{{difference}[0], {difference}[1], ")),
            "{out}"
        );
        let signed = named("c_u + d_u");
        let extension = format!("{{{{4{{{signed}[3]}}}}, {signed}}}");
        assert!(
            out.contains(&format!("assign w = $signed({extension});")),
            "{out}"
        );
    }

    #[test]
    fn an_own_reset_keeps_its_wire() {
        let out = verilog(
            "module M(s: bool, t: bool, d: u<4>) -> (y: u<4>) {
                #[reset(s || t)]
                reg r: u<4> = 3;
                r.next = d +% 1;
                y = r;
            }",
        );
        let line = out
            .lines()
            .find(|line| line.ends_with(" = s | t;"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire ").unwrap();
        let wire = wire.strip_suffix(" = s | t;").unwrap();
        assert!(
            out.contains(&format!("always @(posedge clk or posedge {wire}) begin")),
            "{out}"
        );
        assert!(out.contains("r <= d + 4'd1;"), "{out}");
    }

    #[test]
    fn an_instance_connection_is_a_name_or_a_literal() {
        let out = verilog(
            "module Pass(x: u<4>, k: u<4>) -> (y: u<4>) { y = x ^ k; }
            module Neg(a: s<4>) -> (y: s<4>) { y = a +% 1; }
            #[top]
            module Top(a: u<4>, b: u<4>, c: s<4>) -> (y: u<4>, z: s<4>) {
                y = Pass(a +% b, 5);
                z = Neg(c +% c);
            }",
        );
        let line = out
            .lines()
            .find(|line| line.ends_with(" = a + b;"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire [3:0] ").unwrap();
        let wire = wire.strip_suffix(" = a + b;").unwrap();
        assert!(out.contains(&format!(".x({wire}), .k(4'd5)")), "{out}");
        // The conversion at a signed input is a wire, which takes an expression.
        assert!(
            out.contains(" = $signed(c_u + c_u);\n    wire signed [3:0] Neg_0_y;\n"),
            "{out}"
        );
    }

    #[test]
    fn edge_statements_and_assertions_nest() {
        let out = verilog(
            "module M(we: bool, a: u<2>, d: u<4>, e: u<4>) -> (y: u<4>) {
                mem m: [u<4>; 4];
                comb {
                    if we & (d != 0) { m.write(a +% 1, d ^ e); }
                }
                y = m.read(a -% 1);
                assert (d & e) != 15, \"never all ones\";
            }",
        );
        let write = "if (we & (d != 4'd0) ? 1'b1 : 1'b0) m[a + 2'd1] <= d ^ e;";
        assert!(out.contains(write), "{out}");
        assert!(out.contains("<= m[a - 2'd1];"), "{out}");
        assert!(out.contains("if (!((d & e) != 4'hf)) $error("), "{out}");
    }

    #[test]
    fn an_escaped_name_keeps_its_space_inside_parentheses() {
        let out = verilog(
            "module M(a: u<4>, begin: u<4>, c: u<4>) -> (y: u<4>) {
                y = (a +% begin) *% c;
            }",
        );
        assert!(out.contains("assign y = (a + \\begin ) * c;"), "{out}");
    }

    #[test]
    fn a_dynamic_bit_select_inside_its_value_is_a_select() {
        let out = verilog("module M(x: u<8>, i: u<3>) -> (y: bool) { y = x[i]; }");
        assert!(out.contains("assign y = x[i];"), "{out}");
        assert!(!out.contains(">>"), "{out}");

        // A 3-bit index can leave a 6-bit value, where `x[i]` is `x`.
        let out = verilog("module M(x: u<6>, i: Index<6>) -> (y: bool) { y = x[i]; }");
        let line = out
            .lines()
            .find(|line| line.ends_with(" = x >> i;"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire [5:0] ").unwrap();
        let wire = wire.strip_suffix(" = x >> i;").unwrap();
        assert!(out.contains(&format!("assign y = {wire}[0];")), "{out}");

        // A 16-bit value wants a 4-bit index.
        let out = verilog("module M(x: u<16>, i: u<3>) -> (y: bool) { y = x[i]; }");
        assert!(out.contains(" = x >> i;"), "{out}");
        assert!(!out.contains("x[i]"), "{out}");

        // The value of the select is a name.
        let out = verilog("module M(x: u<8>, w: u<8>, i: u<3>) -> (y: bool) { y = (x ^ w)[i]; }");
        let line = out
            .lines()
            .find(|line| line.ends_with(" = x ^ w;"))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().strip_prefix("wire [7:0] ").unwrap();
        let wire = wire.strip_suffix(" = x ^ w;").unwrap();
        assert!(out.contains(&format!("assign y = {wire}[i];")), "{out}");
    }

    #[test]
    fn a_line_too_long_puts_its_widest_nested_temporary_on_a_wire() {
        let out = verilog(
            "module M(first_operand_with_a_long_name: u<8>, second_operand_with_a_long_name: u<8>,
                third: u<8>) -> (y: u<8>) {
                y = (first_operand_with_a_long_name +% second_operand_with_a_long_name)
                    ^ (first_operand_with_a_long_name -% third) ^ third;
            }",
        );
        for line in out.lines() {
            assert!(line.len() <= LINE_LIMIT, "{line}");
        }
        let sum = "first_operand_with_a_long_name + second_operand_with_a_long_name";
        let line = out
            .lines()
            .find(|line| line.ends_with(&format!(" = {sum};")))
            .unwrap_or_else(|| panic!("{out}"));
        // The output's line is too long, so its left operand goes on a wire.
        // That line is too long too, so the sum does.
        let sum = line.trim().split(' ').nth(2).unwrap();
        let left = format!(" = {sum} ^ (first_operand_with_a_long_name - third);");
        let line = out
            .lines()
            .find(|line| line.ends_with(&left))
            .unwrap_or_else(|| panic!("{out}"));
        let left = line.trim().split(' ').nth(2).unwrap();
        assert!(
            out.contains(&format!("assign y = {left} ^ third;")),
            "{out}"
        );
    }

    #[test]
    fn of_equally_wide_nested_temporaries_the_leftmost_goes() {
        let out = verilog(
            "module M(an_operand_with_a_long_name: u<8>, another_with_a_long_name: u<8>)
                -> (y: u<8>) {
                y = (an_operand_with_a_long_name +% another_with_a_long_name)
                    ^ (an_operand_with_a_long_name -% another_with_a_long_name);
            }",
        );
        let sum = "an_operand_with_a_long_name + another_with_a_long_name";
        let difference = "an_operand_with_a_long_name - another_with_a_long_name";
        let line = out
            .lines()
            .find(|line| line.ends_with(&format!(" = {sum};")))
            .unwrap_or_else(|| panic!("{out}"));
        let wire = line.trim().split(' ').nth(2).unwrap();
        assert!(
            out.contains(&format!("assign y = {wire} ^ ({difference});")),
            "{out}"
        );
    }

    #[test]
    fn a_line_without_a_nested_temporary_may_be_longer() {
        let name = "an_operand_with_a_name_long_enough_to_fill_half_a_line";
        let out = verilog(&format!(
            "module M({name}: u<8>, {name}_too: u<8>) -> (y: u<8>) {{
                y = {name} +% {name}_too;
            }}"
        ));
        let line = format!("    assign y = {name} + {name}_too;");
        assert!(line.len() > LINE_LIMIT);
        assert!(out.contains(&line), "{out}");
    }

    #[test]
    fn an_array_repeat_is_a_replication() {
        let out = verilog(
            "module M(a: u<8>, b: bool) -> (
                extended: u<32>, words: [u<8>; 5], masked: u<8>,
                fives: [u<4>; 6], sums: [u<8>; 2], one: [u<8>; 1]
            ) {
                extended = [a[7]; 24].bits() ++ a;
                words = [a; 5];
                masked = a & [b; 8].bits();
                fives = [3; 6];
                sums = [a +% 1; 2];
                one = [a; 1];
            }",
        );
        for line in [
            "assign extended = {{24{a[7]}}, a};",
            "assign words = {5{a}};",
            "assign masked = a & {8{b}};",
            "assign fives = {6{4'd3}};",
            "assign sums = {2{a + 8'd1}};",
            "assign one = a;",
        ] {
            assert!(out.contains(line), "{line}\n{out}");
        }
    }

    #[test]
    fn a_module_with_a_replication_above_8192_copies_waives_widthconcat() {
        let waived = |body: &str| {
            let out = verilog(&format!(
                "module M(a: u<4>, b: s<1>, c: s<4>, d: u<4>) -> (
                    y: u<36000>, z: bool
                ) {{
                    y = {body};
                    z = a < d;
                }}"
            ));
            let lines: Vec<&str> = out.lines().map(str::trim).collect();
            let header = lines.iter().position(|line| *line == ");").unwrap();
            let end = lines.len() - 1;
            let opens = lines[header + 1] == "/* verilator lint_off WIDTHCONCAT */";
            let closes = lines[end - 1] == "/* verilator lint_on WIDTHCONCAT */";
            assert_eq!(opens, closes, "{out}");
            assert_eq!(out.matches("WIDTHCONCAT").count(), 2 * opens as usize);
            (opens, out)
        };

        let (repeated, out) = waived("[a; 9000].bits()");
        assert!(repeated, "{out}");
        assert!(out.contains("assign y = {9000{a}};"), "{out}");
        assert!(waived("[0 as u<4>; 9000].bits()").0);
        assert!(waived("dontcare").0);
        assert!(waived("(b as s<36000>).bits()").0);
        assert!(waived("(c as s<36000>).bits()").0);

        // At most 8192 copies need none.
        assert!(!waived("[a ++ a ++ a; 3000].bits()").0);
        assert!(!waived("[a; 8192].bits() ++ [a; 808].bits()").0);
        assert!(!waived("d as u<36000>").0);
    }

    #[test]
    fn a_one_bit_sign_extension_is_a_replication() {
        let out = verilog("module M(p: s<1>, q: s<1>) -> (y: s<4>) { y = (p ^ q) as s<4>; }");
        assert!(out.contains("assign y = $signed({4{p_u ^ q_u}});"), "{out}");
    }

    /// Whether `out` holds each of `lines`, trimmed, in this order.
    /// Emits `source` as written and with `added` after the first `{`, and
    /// requires every line of the first to appear in the second.
    fn renames_nothing(source: &str, output: &str, added: &str) -> String {
        let before = verilog(&source.replace("$OUTPUT", "").replace("$ADDED", ""));
        let after = verilog(&source.replace("$OUTPUT", output).replace("$ADDED", added));
        let lines: HashSet<&str> = after.lines().collect();
        for line in before.lines() {
            assert!(lines.contains(line), "`{line}` changed:\n{before}\n{after}");
        }
        before
    }

    #[test]
    fn an_unrelated_output_renames_nothing() {
        // The added output comes first, so the last port keeps its line.
        let before = renames_nothing(
            "module Stable(we: bool, wa: u<10>, wd: u<16>, ra: u<10>, x: u<8>)
                -> ($OUTPUTrd: u<16>, y: u<8>) {
                $ADDED
                mem ram: [u<16>; 1024];
                comb { if we { ram.write(wa, wd); } }
                rd = ram.read(ra);
                reg phase: u<2> = 0;
                phase.next = phase +% 1;
                #[reset(phase[1])]
                reg h: u<8> = 0;
                h.next = h +% x;
                y = h;
            }",
            "dbg: bool, ",
            "dbg = x == 3;",
        );
        assert!(before.contains("    reg [15:0] ram_rdata;\n"), "{before}");
        assert!(
            before.contains("    wire h_reset = phase[1];\n"),
            "{before}"
        );
        assert!(before.contains("posedge h_reset"), "{before}");

        let before = renames_nothing(
            "enum Op: u<2> { Add = 0, Sub = 1, And = 2, Or = 3 }
            module Sync2(d: bool) -> (q: bool) {
                reg first: bool = false;
                reg second: bool = false;
                first.next = d;
                second.next = first;
                q = second;
            }
            #[top]
            module Top(we: bool, wa: u<4>, wd: u<8>, ra: u<4>, a: u<8>,
                b: u<8>, code: u<2>, s: bool)
                -> ($OUTPUTrd: u<8>, alu: u<8>, flag: bool, sum: u<8>) {
                $ADDED
                #[read(sync), read_during_write(new)]
                mem ram: [u<8>; 16];
                comb { if we { ram.write(wa, wd); } }
                rd = ram.read(ra);
                alu = match Op::from_bits(code) {
                    Op::Add => a +% b,
                    Op::Sub => a -% b,
                    Op::And => a & b,
                    Op::Or => a | b,
                };
                flag = Sync2(d: s);
                sum = (a ^ b) +% ((a ^ b) >> 1);
            }",
            "dbg: bool, ",
            "dbg = a == 3 && extra; let extra = Sync2(d: s && we);",
        );
        for line in [
            "    reg [3:0] ram_raddr;",
            "    wire [7:0] ram_rdata = ram[ram_raddr];",
            "    reg [7:0] alu_t0;",
            "    wire Sync2_0_q;",
            "    wire [7:0] sum_t0 = a ^ b;",
            "    Sync2 Sync2_0 (.clk(clk), .rst(rst), .d(s), .q(Sync2_0_q));",
        ] {
            assert!(before.contains(&format!("{line}\n")), "{line}\n{before}");
        }
    }

    #[test]
    fn unnamed_instances_are_numbered_per_module() {
        let out = verilog(
            "module A(x: u<4>) -> (y: u<4>) { y = x; }
            module B<const K: uint>(x: u<4>) -> (y: u<4>) { y = x +% K; }
            #[top]
            module Top(x: u<4>) -> (p: u<4>, q: u<4>, r: u<4>, s: u<4>) {
                let A_1 = x;
                p = A(x);
                q = B::<1>(x);
                let named = A(x);
                r = B::<2>(named) ^ A_1;
                s = A(x);
            }",
        );
        assert!(out.contains("    A A_0 ("), "{out}");
        assert!(out.contains("    B__K_1 B_0 ("), "{out}");
        assert!(out.contains("    A named ("), "{out}");
        assert!(out.contains("    B__K_2 B_1 ("), "{out}");
        // A source name is claimed first.
        assert!(out.contains("    wire [3:0] A_1 = x;\n"), "{out}");
        assert!(out.contains("    A A_1_1 ("), "{out}");
    }

    #[test]
    fn generated_port_wires_avoid_source_names() {
        let out = verilog(
            "module S(x: s<4>) -> (y: s<4>) { y = x; }
            #[top]
            module Top(x: s<4>, a: u<4>) -> (p: u<4>) {
                let x_u = a;
                let S_0_x = a;
                let S_0_y = a;
                let S_0_y_u = a;
                p = (S(x).bits() ^ x_u) ^ (S_0_x ^ S_0_y ^ S_0_y_u);
            }",
        );
        assert!(
            out.contains("    wire [3:0] x_u_1 = $unsigned(x);\n"),
            "{out}"
        );
        assert!(out.contains("    wire signed [3:0] S_0_x_1 = "), "{out}");
        assert!(out.contains("    wire signed [3:0] S_0_y_1;\n"), "{out}");
        assert!(
            out.contains("    wire [3:0] S_0_y_u_1 = $unsigned(S_0_y_1);\n"),
            "{out}"
        );
    }

    #[test]
    fn sync_reads_are_numbered_among_their_memory_reads() {
        let out = verilog(
            "module M(we: bool, a: u<2>, d: u<4>) -> (x: u<4>, y: u<4>) {
                mem ram: [u<4>; 4];
                #[read_during_write(new)]
                mem fast: [u<4>; 4];
                comb { if we { ram.write(a, d); fast.write(a, d); } }
                reg dead: u<4> = 0;
                dead.next = ram.read(a);
                x = ram.read(a +% 1);
                y = fast.read(a) ^ fast.read(a +% 1);
            }",
        );
        assert!(!out.contains("ram_rdata;"), "{out}");
        assert!(out.contains("    reg [3:0] ram_rdata_1;\n"), "{out}");
        assert!(out.contains("    reg [1:0] fast_raddr;\n"), "{out}");
        assert!(out.contains("    reg [1:0] fast_raddr_1;\n"), "{out}");
        assert!(
            out.contains("    wire [3:0] fast_rdata_1 = fast[fast_raddr_1];\n"),
            "{out}"
        );
        assert!(
            out.contains("assign y = fast_rdata ^ fast_rdata_1;"),
            "{out}"
        );
    }

    #[test]
    fn temporaries_are_named_after_their_first_reader() {
        let out = verilog(
            "module Pass(x: u<4>) -> (y: u<4>) { y = x; }
            #[top]
            module Top(a: u<4>, b: u<4>, we: bool)
                -> (y: u<4>, z: u<4>, w: u<4>) {
                mem ram: [u<4>; 16];
                comb { if we { ram.write(a ^ b, (a & b) +% (a & b)); } }
                reg r: u<4> = 0;
                let shared = (a +% b) ^ (a +% b);
                r.next = ((a -% b) | (a -% b)) ^ (a +% 3);
                y = shared ^ ram.read(a | b) ^ (a +% 3) ^ (b +% 3);
                z = Pass((a ^ (b +% 1)) +% (b +% 3));
                w = r;
                assert ((a | (b +% 2)) & (a | (b +% 2))) != 15;
            }",
        );
        // Outputs come first, then nodes with a source name, then memories,
        // then instances. Only assertions read the last one.
        for line in [
            "    wire [3:0] shared_t0 = a + b;",
            "    wire [3:0] y_t0 = a + 4'd3;",
            "    wire [3:0] y_t1 = b + 4'd3;",
            "    wire [3:0] r_t0 = a - b;",
            "    wire [3:0] ram_t0 = a & b;",
            "    wire [3:0] Pass_0_t0 = (a ^ (b + 4'd1)) + y_t1;",
            "    wire [3:0] _t0 = a | (b + 4'd2);",
        ] {
            assert!(out.contains(&format!("{line}\n")), "{line}\n{out}");
        }
        assert!(out.contains("r <= (r_t0 | r_t0) ^ y_t0;"), "{out}");
        assert!(out.contains("ram[a ^ b] <= ram_t0 + ram_t0;"), "{out}");
    }

    #[test]
    fn a_temporary_under_a_named_wire_is_named_after_the_wire() {
        let out = verilog(
            "#[top]
            module Top(a: u<8>, b: u<8>, c: u<8>) -> (y: u<8>, z: u<8>) {
                y = ((a +% b) & ((a +% b) -% c)) ^ c;
                let w = (a +% b) & ((a +% b) -% c);
                z = w;
            }",
        );
        assert!(out.contains("    wire [7:0] w_t0 = a + b;\n"), "{out}");
        assert!(
            out.contains("    wire [7:0] w = w_t0 & (w_t0 - c);\n"),
            "{out}"
        );
        assert!(out.contains("    assign y = w ^ c;\n"), "{out}");
    }

    fn holds_in_order(out: &str, lines: &[&str]) -> bool {
        let mut rest = out.lines().map(str::trim);
        lines.iter().all(|line| rest.any(|other| other == *line))
    }

    #[test]
    fn enum_variants_print_by_name() {
        let out = verilog(
            "enum State { Idle, Run(u<4>), Done }
            module Top(start: bool) -> (busy: bool, left: u<4>) {
                reg state: State = State::Idle;
                comb {
                    match state {
                        State::Idle => { if start { state.next = State::Run(3); } }
                        State::Run(0) => { state.next = State::Done; }
                        State::Run(n) => { state.next = State::Run(n -% 1); }
                        State::Done => { state.next = State::Idle; }
                    }
                }
                busy = match state { State::Run(_) => true, _ => false };
                left = match state { State::Run(n) => n, _ => 0 };
            }",
        );
        assert!(
            holds_in_order(
                &out,
                &[
                    ");",
                    "localparam [1:0] State_Idle = 2'd0;",
                    "localparam [1:0] State_Run = 2'd1;",
                    "localparam [1:0] State_Done = 2'd2;",
                    "reg [5:0] state;",
                    "wire [1:0] state_tag = state[5:4];",
                    "wire state_is_Run = state_tag == State_Run;",
                ]
            ),
            "{out}"
        );
        // A test that one place reads prints inside it.
        assert!(
            out.contains("state_tag == State_Idle ? (start ? {State_Run, 4'd3} : state)"),
            "{out}"
        );
        assert!(out.contains("{State_Done, 4'd0}"), "{out}");
        // Reset and initial values are literals.
        assert!(out.contains("initial state = 6'd0;"), "{out}");
        assert!(out.contains("state <= 6'd0;"), "{out}");
    }

    #[test]
    fn an_enum_without_a_payload_compares_the_value_itself() {
        let out = verilog(
            "enum Mode { Off, Slow, Fast }
            module Top(m: Mode, a: u<8>) -> (y: u<8>, z: bool) {
                y = match m { Mode::Off => 0, Mode::Slow => a, Mode::Fast => a << 1 };
                z = match m { Mode::Fast => true, _ => false } & (a == 0)
                    | match m { Mode::Fast => a[0], _ => false };
            }",
        );
        assert!(!out.contains("m_tag"), "{out}");
        assert!(out.contains("wire m_is_Fast = m == Mode_Fast;"), "{out}");
        assert!(
            out.contains("assign y = m == Mode_Off ? 8'd0 : m == Mode_Slow ? a : a << 1;"),
            "{out}"
        );
    }

    #[test]
    fn a_variant_nothing_reads_has_no_localparam() {
        let out = verilog(
            "enum Tx { Idle, Busy }
            enum Rx { Idle, Busy, Done }
            module Top(a: bool, b: bool) -> (x: bool, y: bool) {
                reg t: Tx = Tx::Idle;
                reg r: Rx = Rx::Idle;
                t.next = if a { Tx::Busy } else { Tx::Idle };
                r.next = if b { Rx::Done } else { Rx::Idle };
                x = t == Tx::Busy;
                y = match r { Rx::Done => true, _ => false };
            }",
        );
        // Two enums with variants of the same name keep them apart by the enum's name.
        assert!(
            holds_in_order(
                &out,
                &[
                    "localparam Tx_Idle = 1'b0;",
                    "localparam Tx_Busy = 1'b1;",
                    "localparam [1:0] Rx_Idle = 2'd0;",
                    "localparam [1:0] Rx_Done = 2'd2;",
                ]
            ),
            "{out}"
        );
        assert!(!out.contains("Rx_Busy"), "{out}");
        assert!(out.contains("r <= b ? Rx_Done : Rx_Idle;"), "{out}");
    }

    #[test]
    fn a_one_hot_enum_names_its_bits() {
        let out = verilog(
            "#[encoding(one_hot)]
            enum S { A, B, C }
            module Top(go: bool) -> (y: S) {
                reg s: S = S::A;
                s.next = match s { S::A => if go { S::B } else { S::A }, S::B => S::C, S::C => S::A };
                y = s;
            }",
        );
        assert!(
            holds_in_order(
                &out,
                &[
                    "localparam [2:0] S_A = 3'd1;",
                    "localparam [2:0] S_B = 3'd2;",
                    "localparam [2:0] S_C = 3'd4;",
                ]
            ),
            "{out}"
        );
        assert!(
            out.contains("s <= s == S_A ? (go ? S_B : S_A) : s == S_B ? S_C : S_A;"),
            "{out}"
        );
    }

    #[test]
    fn a_generic_enum_is_named_without_its_arguments() {
        let out = verilog(
            "enum Slot<T> { Empty, Full(T) }
            module Top(a: u<8>, b: u<4>, v: bool) -> (y: u<8>, z: u<4>) {
                let s: Slot<u<8>> = if v { Slot::Full(a) } else { Slot::Empty };
                let t: Slot<u<4>> = if v { Slot::Full(b) } else { Slot::Empty };
                y = match s { Slot::Full(x) => x, Slot::Empty => 0 };
                z = match t { Slot::Full(x) => x, Slot::Empty => 0 };
            }",
        );
        assert!(out.contains("localparam Slot_Empty = 1'b0;"), "{out}");
        assert!(out.contains("localparam Slot_Full = 1'b1;"), "{out}");
        assert!(out.contains("wire s_tag = s[8];"), "{out}");
        assert!(out.contains("wire t_tag = t[4];"), "{out}");
        assert!(out.contains("s_tag == Slot_Full"), "{out}");
        assert!(out.contains("t_tag == Slot_Full"), "{out}");
    }

    #[test]
    fn one_enum_with_different_tags_names_its_arguments() {
        let out = verilog(
            "enum E<const N: uint> { A = N, B }
            module Top(a: bool) -> (x: bool, y: bool) {
                let p: E<1> = if a { E::A } else { E::B };
                let q: E<4> = if a { E::A } else { E::B };
                x = match p { E::A => true, _ => false };
                y = match q { E::A => true, _ => false };
            }",
        );
        assert!(
            holds_in_order(
                &out,
                &[
                    "localparam [1:0] E_1_A = 2'd1;",
                    "localparam [1:0] E_1_B = 2'd2;",
                    "localparam [2:0] E_4_A = 3'd4;",
                    "localparam [2:0] E_4_B = 3'd5;",
                ]
            ),
            "{out}"
        );
        assert!(
            out.contains("assign y = q == E_4_A ? 1'b1 : 1'b0;"),
            "{out}"
        );
    }

    #[test]
    fn enum_names_take_suffixes_and_escapes() {
        let out = verilog(
            "enum Slot<T> { Empty, Full(T) }
            module Top(a: u<8>, v: bool) -> (y: u<8>, z: bool) {
                let Slot_Full: bool = v;
                reg bit: Slot<u<8>> = Slot::Empty;
                let bit_tag: bool = !v;
                bit.next = if v { Slot::Full(a) } else { Slot::Empty };
                y = match bit { Slot::Full(x) => x, Slot::Empty => 0 };
                z = Slot_Full ^ bit_tag;
            }",
        );
        assert!(out.contains("localparam Slot_Full_1 = 1'b1;"), "{out}");
        assert!(out.contains("wire bit_tag_1 = \\bit [8];"), "{out}");
        assert!(
            out.contains("assign y = bit_tag_1 == Slot_Full_1 ? \\bit [7:0] : 8'd0;"),
            "{out}"
        );
    }

    #[test]
    fn the_tag_of_an_unnamed_value_is_a_temporary() {
        let out = verilog(
            "enum Op { Add(u<4>), Neg(u<4>) }
            module Inner(x: u<5>) -> (y: Op) { y = Op::from_bits(x); }
            #[top]
            module Top(x: u<5>) -> (y: u<4>) {
                y = match Inner(x) { Op::Add(v) => v +% 1, Op::Neg(v) => 0 -% v };
            }",
        );
        assert!(!out.contains("_tag"), "{out}");
        assert!(out.contains("assign y = Inner_0_y[4] == Op_Add ?"), "{out}");
    }

    #[test]
    fn a_deep_chain_of_temporaries_prints_on_a_small_stack() {
        let out = std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(|| {
                verilog(
                    "module M(a: u<4096>) -> (y: u<16>) {
                        comb {
                            y = 0;
                            for i in 0..4096 { y = y +% (a[i] as u<16>); }
                        }
                    }",
                )
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(out.lines().all(|line| line.len() <= LINE_LIMIT));
    }

    #[test]
    fn a_chain_of_three_tests_prints_as_a_case() {
        let out = verilog(
            "enum Op: u<3> { Add, Sll, Slt, Sltu, Xor, Shr, Or, And }
            module Sel(op: Op, a: u<8>, b: u<8>, s: u<8>) -> (y: u<8>) {
                y = match op {
                    Op::Add => a +% b,
                    Op::Slt => (a < b) as u<8>,
                    Op::Xor => a ^ b,
                    Op::Or | Op::And => a | b,
                    _ => s,
                };
            }",
        );
        let case = "    always @* begin
        case (op)
            Op_Add: y_t0 = a + b;
            Op_Slt: y_t0 = {7'd0, a < b};
            Op_Xor: y_t0 = a ^ b;
            Op_Or, Op_And: y_t0 = a | b;
            default: y_t0 = s;
        endcase
    end
";
        assert!(
            out.contains(&format!("    reg [7:0] y_t0;\n{case}")),
            "{out}"
        );
        assert!(out.contains("assign y = y_t0;"), "{out}");
        assert!(!out.contains('?'), "{out}");
        assert!(!out.contains("=="), "{out}");
    }

    #[test]
    fn arms_that_print_the_same_are_one_arm() {
        let out = verilog(
            "enum Op: u<3> { Add, Sll, Slt, Sltu, Xor, Shr, Or, And }
            module Sel(op: Op, a: u<8>, b: u<8>, s: u<8>) -> (y: u<8>) {
                y = match op {
                    Op::Add => a +% b,
                    Op::Slt => a ^ b,
                    Op::Xor | Op::Sll => b +% a,
                    Op::Or => a ^ b,
                    _ => s,
                };
            }",
        );
        let case = "        case (op)
            Op_Add, Op_Xor, Op_Sll: y_t0 = a + b;
            Op_Slt, Op_Or: y_t0 = a ^ b;
            default: y_t0 = s;
        endcase
";
        assert!(out.contains(case), "{out}");
    }

    #[test]
    fn an_async_memory_read_stays_out_of_a_case() {
        let out = verilog(
            "module Sel(ra: u<3>, sel: u<2>, a: u<8>) -> (y: u<8>) {
                #[read(async)]
                mem ram: [u<8>; 8] = [0, 1, 2, 3, 4, 5, 6, 7];
                y = match sel { 0 => ram.read(ra) +% a, 1 => a, 2 => a ^ 3, _ => 0 };
            }",
        );
        assert!(out.contains("    wire [7:0] y_t0 = ram[ra];\n"), "{out}");
        assert!(
            out.contains("            2'd0: y_t1 = y_t0 + a;\n"),
            "{out}"
        );
        let case = out.split("case (sel)").nth(1).unwrap();
        assert!(!case.contains("ram"), "{out}");
    }

    #[test]
    fn an_arm_that_prints_as_the_default_is_left_out() {
        let out = verilog(
            "enum Op: u<3> { Add, Sll, Slt, Sltu, Xor, Shr, Or, And }
            module Sel(op: Op, a: u<8>, b: u<8>, s: u<8>) -> (y: u<8>) {
                y = match op { Op::Add => a +% b, Op::Slt => s, Op::Xor => a ^ b, _ => s };
            }",
        );
        let case = "        case (op)
            Op_Add: y_t0 = a + b;
            Op_Xor: y_t0 = a ^ b;
            default: y_t0 = s;
        endcase
";
        assert!(out.contains(case), "{out}");
    }

    #[test]
    fn a_chain_whose_arms_all_print_as_the_default_stays_a_choice() {
        let out = verilog(
            "enum Op: u<3> { Add, Sll, Slt, Sltu, Xor, Shr, Or, And }
            module Sel(op: Op, a: u<8>, s: u<8>) -> (y: u<8>) {
                y = match op { Op::Add => s, Op::Slt => s, Op::Xor => s, _ => s };
            }",
        );
        assert!(!out.contains("case"), "{out}");
    }

    #[test]
    fn a_chain_of_two_tests_stays_a_choice() {
        let out = verilog(
            "module Sel(op: u<2>, a: u<8>, b: u<8>) -> (y: u<8>) {
                y = match op { 0 => a, 1 => b, _ => a ^ b };
            }",
        );
        assert!(
            out.contains("assign y = op == 2'd0 ? a : op == 2'd1 ? b : a ^ b;"),
            "{out}"
        );
        assert!(!out.contains("case"), "{out}");
    }

    #[test]
    fn a_named_wire_takes_a_chain_as_a_reg() {
        let out = verilog(
            "module Sel(op: u<2>, a: u<8>, b: u<8>) -> (y: u<8>, z: u<8>) {
                let class = match op { 0 => a, 1 => b, 2 => a +% b, _ => a -% b };
                y = class;
                z = class ^ a;
            }",
        );
        assert!(
            out.contains("    reg [7:0] \\class ;\n    always @* begin\n"),
            "{out}"
        );
        assert!(
            out.contains("        case (op)\n            2'd0: \\class = a;"),
            "{out}"
        );
        assert!(
            out.contains("            default: \\class = a - b;"),
            "{out}"
        );
        assert!(out.contains("assign y = \\class ;"), "{out}");
    }

    #[test]
    fn a_chain_reads_its_subject_and_not_its_tests() {
        let out = verilog(
            "enum State { Idle, Run(u<4>), Done, Halt }
            module M(s: State, a: u<4>) -> (y: u<4>, idle: bool) {
                y = match s {
                    State::Idle => a,
                    State::Done => a +% 1,
                    State::Halt => 0,
                    State::Run(n) => n,
                };
                idle = match s { State::Idle => true, _ => false };
            }",
        );
        assert!(out.contains("wire [1:0] s_tag = s[5:4];"), "{out}");
        assert!(out.contains("        case (s_tag)\n"), "{out}");
        assert!(out.contains("            State_Halt: "), "{out}");
        assert!(
            out.contains("            default: y_t0 = s[3:0];\n"),
            "{out}"
        );
        // The test of `Idle` the output reads is printed once, for the output.
        assert!(
            out.contains("assign idle = s_tag == State_Idle ? 1'b1 : 1'b0;"),
            "{out}"
        );
        assert_eq!(out.matches("== State_Idle").count(), 1, "{out}");
        assert!(!out.contains("== State_Done"), "{out}");
    }

    #[test]
    fn a_chain_on_a_literal_stays_a_choice() {
        let out = verilog(
            "const K: u<2> = 1;
            module Top(a: u<8>, b: u<8>) -> (y: u<8>) {
                y = match K { 0 => a, 1 => b, 2 => a +% b, _ => a -% b };
            }",
        );
        assert!(!out.contains("case"), "{out}");
        assert!(out.contains("2'd1 == 2'd0 ? a : 2'd1 == 2'd1 ? b"), "{out}");
    }

    #[test]
    fn a_repeated_constant_ends_a_chain() {
        let out = verilog(
            "module Top(x: u<3>, a: u<8>, b: u<8>) -> (y: u<8>) {
                y = match x { 0 => a, 1 => b, 2 => a ^ b, 2 => a & b, 3 => a | b, _ => a -% b };
            }",
        );
        assert!(out.contains("            3'd2: y_t0 = a ^ b;\n"), "{out}");
        assert!(
            out.contains("= x == 3'd2 ? a & b : x == 3'd3 ? a | b : a - b;"),
            "{out}"
        );
        assert_eq!(out.matches("3'd2").count(), 2, "{out}");
    }

    #[test]
    fn a_long_arm_splits_its_widest_temporary() {
        let out = verilog(
            "module Top(x: u<2>, a: u<64>, b: u<64>, c: u<64>) -> (y: u<64>) {
                y = match x {
                    0 => (a +% b) ^ (b -% c) ^ (a & c) ^ (a | c) ^ (b *% c),
                    1 => a,
                    2 => b,
                    _ => c,
                };
            }",
        );
        assert!(out.contains("case (x)"), "{out}");
        assert!(out.lines().all(|line| line.len() <= LINE_LIMIT), "{out}");
    }

    /// The text of `module` in `out` without its `ifndef SYNTHESIS` region,
    /// and the region.
    fn region_split(out: &str, module: &str) -> (String, String) {
        let start = out.find(&format!("module {module} (")).expect("the module");
        let text = &out[start..];
        let text = &text[..text.find("endmodule").expect("its end")];
        match text.split_once("`ifndef SYNTHESIS\n") {
            Some((before, rest)) => {
                let (inside, after) = rest.split_once("`endif\n").expect("the region's end");
                (format!("{before}{after}"), inside.to_string())
            }
            None => (text.to_string(), String::new()),
        }
    }

    #[test]
    fn hardware_that_logic_also_reads_stays_outside_the_region() {
        let out = verilog(
            "module M(a: u<4>) -> (y: u<4>) {
                reg r: u<4> = 0;
                r.next = a +% 1;
                let s = r ^ a;
                y = s;
                assert s != 3, \"not three\";
                assert r != 9, \"not nine\";
            }",
        );
        let (outside, region) = region_split(&out, "M");
        assert!(outside.contains("    reg [3:0] r;\n"), "{out}");
        assert!(outside.contains("r <= a + 4'd1;"), "{out}");
        assert!(outside.contains("    wire [3:0] s = r ^ a;\n"), "{out}");
        assert!(!region.contains("reg "), "{out}");
        assert!(
            region.contains("if (!(s != 4'd3)) $error(\"not three\");"),
            "{out}"
        );
        assert!(!out.contains("UNUSEDSIGNAL"), "{out}");
    }

    #[test]
    fn a_chain_that_only_assertions_read_moves_whole() {
        let out = verilog(
            "module M(a: u<4>, b: u<4>) -> (y: u<4>) {
                y = a;
                reg first: u<4> = 0;
                reg second: u<4> = 0;
                first.next = b +% 1;
                second.next = first ^ b;
                let sum = second +% first;
                assert sum != 3, \"sum\";
            }",
        );
        let (outside, region) = region_split(&out, "M");
        for name in ["first", "second", "sum"] {
            assert!(!outside.contains(name), "{name}: {out}");
        }
        let declarations = "    reg [3:0] first;\n    initial first = 4'd0;\n    \
                            reg [3:0] second;\n    initial second = 4'd0;\n    \
                            wire [3:0] sum = second + first;\n";
        assert!(region.starts_with(declarations), "{out}");
        assert!(region.contains("first <= b + 4'd1;"), "{out}");
        assert!(region.contains("second <= first ^ b;"), "{out}");
        // With `SYNTHESIS` defined, only `a` and `y` are read.
        for port in ["input wire clk,", "input wire rst,", "input wire [3:0] b,"] {
            assert!(waived(&out, port), "{port}: {out}");
        }
        assert!(!waived(&out, "input wire [3:0] a,"), "{out}");
    }

    #[test]
    fn an_instance_moves_with_its_connections() {
        let out = verilog(
            "module Neg(a: s<4>) -> (y: s<5>) { y = -a; }
            #[top]
            module Top(a: s<4>, b: u<4>) -> (q: u<4>) {
                q = b;
                let n = Neg(a);
                assert n != 3, \"not three\";
            }",
        );
        let (outside, region) = region_split(&out, "Top");
        assert!(!outside.contains("Neg"), "{out}");
        assert!(!outside.contains("a_u"), "{out}");
        let moved = "    wire [3:0] a_u = $unsigned(a);\n    \
                     wire signed [3:0] n_a = $signed(a_u);\n    \
                     wire signed [4:0] n_y;\n    \
                     wire [4:0] n_y_u = $unsigned(n_y);\n    \
                     Neg n (.a(n_a), .y(n_y));\n";
        assert!(region.starts_with(moved), "{out}");
        assert!(waived(&out, "input wire signed [3:0] a,"), "{out}");
        assert!(
            out.contains("module Neg ("),
            "the module is still emitted: {out}"
        );
    }

    #[test]
    fn an_unread_instance_moves_and_an_extern_one_stays() {
        let out = verilog(
            "module Check(a: u<4>) -> () { assert a != 5, \"five\"; }
            extern module Probe(a: u<4>) -> (seen: bool);
            #[top]
            module Top(a: u<4>) -> (y: u<4>) {
                y = a;
                Check(a);
                let p = Probe(a);
                assert p, \"seen\";
            }",
        );
        let (outside, region) = region_split(&out, "Top");
        assert!(
            region.contains("    Check Check_0 (.clk(clk), .rst(rst), .a(a));\n"),
            "{out}"
        );
        assert!(!outside.contains("Check"), "{out}");
        // An extern instance and the wire it drives stay outside.
        assert!(
            outside.contains("    Probe p (.a(a), .seen(p_seen));\n"),
            "{out}"
        );
        assert!(waived(&out, "wire p_seen;"), "{out}");
        assert!(!region.contains("Probe"), "{out}");
    }

    #[test]
    fn an_instance_with_an_extern_inside_stays_outside() {
        let out = verilog(
            "extern module Ila(clk: clock, probe: u<8>) -> ();
            extern module Counter(clk: clock, en: bool) -> (count: u<8>);
            module Debug(x: u<8>) -> () { Ila(x); }
            module Wrap(en: bool) -> (count: u<8>) { count = Counter(en); }
            module Outer(en: bool) -> (count: u<8>) { count = Wrap(en); }
            module Plain(x: u<8>) -> (y: u<8>) { y = x +% 1; }
            #[top]
            module Top(a: u<8>, en: bool) -> (y: u<8>) {
                y = a;
                Debug(a);
                let c = Outer(en);
                let p = Plain(a);
                assert c != 200 && p != 7, \"in range\";
            }",
        );
        let (outside, region) = region_split(&out, "Top");
        assert!(
            outside.contains("    Debug Debug_0 (.clk(clk), .x(a));\n"),
            "{out}"
        );
        assert!(
            outside.contains("    Outer c (.clk(clk), .en(en), .count(c_count));\n"),
            "{out}"
        );
        assert!(waived(&out, "wire [7:0] c_count;"), "{out}");
        assert!(region.contains("    Plain p (.x(a), .y(p_y));\n"), "{out}");
        assert!(!outside.contains("Plain"), "{out}");
    }

    #[test]
    fn a_localparam_and_bits_only_the_region_reads() {
        let out = verilog(
            "enum Mode { Idle, Run, Stop }
            module M(m: Mode, a: u<8>) -> (y: u<4>, run: bool) {
                reg r: u<8> = 0;
                r.next = a;
                y = r[3:0];
                run = m == Mode::Run;
                assert r[7:4] != 15, \"high\";
                assert m != Mode::Stop, \"stopped\";
            }",
        );
        let (outside, region) = region_split(&out, "M");
        assert!(
            outside.contains("localparam [1:0] Mode_Run = 2'd1;"),
            "{out}"
        );
        assert!(!outside.contains("Mode_Stop"), "{out}");
        assert!(
            region.starts_with("    localparam [1:0] Mode_Stop = 2'd2;\n"),
            "{out}"
        );
        // Outside the region, nothing reads the high bits of `r`.
        assert!(waived(&out, "reg [7:0] r;"), "{out}");
        assert!(!waived(&out, "input wire [1:0] m,"), "{out}");
    }

    #[test]
    fn a_sync_read_in_another_domain_has_a_block_on_its_clock() {
        let out = verilog(
            "domain Rd { clock: rclk, period_ps: 15_000 }
            #[crossing]
            module M(a: u<2>, d: u<8>, ra: u<2> @Rd) -> (y: u<8> @Rd, z: u<8>) {
                #[read_during_write(new)]
                mem m: [u<8>; 4];
                m.write(a, d);
                y = m.read(ra);
                z = m.read(a);
            }",
        );
        assert!(
            out.contains(
                "    always @(posedge clk) begin
        if (1'b1) m[a] <= d;
        m_raddr_1 <= a;
    end
    always @(posedge rclk) begin
        m_rdata <= m[ra];
    end
"
            ),
            "{out}"
        );
    }

    #[test]
    fn reads_only_assertions_read_have_blocks_in_the_region() {
        let out = verilog(
            "module M(a: u<2>, d: u<8>) -> (y: u<8>) {
                mem m: [u<8>; 4];
                m.write(a, d);
                y = m.read(a);
                let seen = m.read(a +% 1);
                assert seen != 0, \"zero\";
                mem log: [u<8>; 4];
                log.write(a, d);
                assert log.read(a) != 7, \"seven\";
            }",
        );
        let (outside, region) = region_split(&out, "M");
        assert!(outside.contains("    reg [7:0] m [0:3];\n"), "{out}");
        assert!(!outside.contains("log"), "{out}");
        assert!(!outside.contains("seen"), "{out}");
        assert!(region.starts_with("    reg [7:0] log [0:3];\n"), "{out}");
        assert!(region.contains("        if (1'b1) log[a] <= d;\n"), "{out}");
        assert!(!outside.contains("m_rdata_1"), "{out}");
        assert!(
            region.contains("    wire [7:0] seen = m_rdata_1;\n"),
            "{out}"
        );
        assert!(
            region.contains("    always @(posedge clk) begin\n        m_rdata_1 <= m[a + 2'd1];\n"),
            "{out}"
        );
    }

    #[test]
    fn the_region_holds_every_kind_of_hardware() {
        let out = verilog(
            "domain A { clock: aclk, reset: arst_n async low, period_ps: 7_000 }
            enum Op { Add, Sub, And, Or, Xor }
            extern module Pll(clk_in: clock @Sys) -> (clk_out: clock @A);
            #[top]
            module Top(a: u<4>, d: u<8>, op: Op, x: u<8> @A) -> (y: u<8>) {
                let pll = Pll();
                #[read_during_write(new)] mem m: [u<8>; 4];
                m.write(a[1:0], d);
                y = m.read(a[1:0]);
                let ahead = m.read(a[1:0] +% 1);
                mem rom: [u<8>; 4] = [3, 1, 4, 1];
                let entry = rom.read(a[1:0]);
                #[reset(d[0])]
                reg own: u<4> = 5;
                own.next = a;
                reg slow: u<8> @A = 0;
                slow.next = x;
                let result = match op {
                    Op::Add => d +% 1,
                    Op::Sub => d -% 1,
                    Op::And => d & 3,
                    Op::Or => d | 3,
                    Op::Xor => d ^ 3,
                };
                reg last: Op = Op::Add;
                last.next = op;
                assert ahead != 9 && entry != 2 && own != 15, \"sys\";
                assert result != 7 || last == Op::Or, \"op\";
                assert slow != 9, \"slow\";
            }",
        );
        let (outside, region) = region_split(&out, "Top");
        for moved in [
            "localparam [2:0] Op_Or = 3'd3;",
            "reg [7:0] rom [0:3];",
            "rom[2] = 8'd4;",
            "reg [1:0] m_raddr_1;",
            "m_raddr_1 <= m_t0 + 2'd1;",
            "wire own_reset = d[0];",
            "always @(posedge clk or posedge own_reset) begin",
            "always @(posedge aclk or negedge arst_n) begin",
            "case (op)",
            "last <= op;",
        ] {
            assert!(region.contains(moved), "{moved}: {out}");
            assert!(!outside.contains(moved), "{moved}: {out}");
        }
        assert!(
            outside.contains("    Pll pll (.clk_in(clk), .clk_out(aclk));\n"),
            "{out}"
        );
        assert!(outside.contains("m_raddr <= m_t0;"), "{out}");
        assert!(!outside.contains("localparam"), "{out}");
        // Outside the region, only the memory `m` and `y` read anything.
        for unread in [
            "input wire rst,",
            "input wire arst_n,",
            "input wire [2:0] op,",
            "wire aclk;",
        ] {
            assert!(waived(&out, unread), "{unread}: {out}");
        }
        assert!(waived(&out, "input wire [3:0] a,"), "bits 3:2: {out}");
        assert!(!waived(&out, "input wire [7:0] d,"), "{out}");
    }

    const PARTS: &str = "struct In { a: u<4>, b: u<4> }
        struct S { rd: u<4>, k: bool, inner: In }";

    #[test]
    fn a_field_of_a_named_value_is_a_wire_named_after_it() {
        let out = verilog(&format!(
            "{PARTS}
            module M(s: S, t: (u<4>, bool)) -> (y: u<4>, z: u<4>) {{
                reg instr: S = S {{ rd: 0, k: false, inner: In {{ a: 0, b: 0 }} }};
                instr.next = s;
                y = if instr.k {{ instr.rd }} else {{ instr.inner.b }};
                z = if t.1 {{ t.0 }} else {{ 0 }};
            }}"
        ));
        for line in [
            "wire instr_k = instr[8];",
            "wire [3:0] instr_rd = instr[12:9];",
            "wire [3:0] instr_inner_b = instr[3:0];",
            "wire t_1 = t[0];",
            "wire [3:0] t_0 = t[4:1];",
            "assign y = instr_k ? instr_rd : instr_inner_b;",
            "assign z = t_1 ? t_0 : 4'd0;",
        ] {
            assert!(out.contains(line), "{line}: {out}");
        }
    }

    #[test]
    fn a_field_wire_yields_a_written_name() {
        let out = verilog(&format!(
            "{PARTS}
            module M(s: S, a: u<4>) -> (y: u<4>) {{
                let s_rd = a +% 1;
                y = s.rd +% s_rd;
            }}"
        ));
        assert!(out.contains("wire [3:0] s_rd = a + 4'd1;"), "{out}");
        assert!(out.contains("wire [3:0] s_rd_1 = s[12:9];"), "{out}");
        assert!(out.contains("assign y = s_rd_1 + s_rd;"), "{out}");
    }

    #[test]
    fn a_field_and_a_bit_range_over_its_bits_are_one_wire() {
        let out = verilog(&format!(
            "{PARTS}
            module M(s: S) -> (y: u<4>, z: u<4>) {{
                y = s.bits()[12:9] +% 1;
                z = s.rd +% 2;
            }}"
        ));
        assert!(out.contains("wire [3:0] s_rd = s[12:9];"), "{out}");
        assert!(out.contains("assign y = s_rd + 4'd1;"), "{out}");
        assert!(out.contains("assign z = s_rd + 4'd2;"), "{out}");
    }

    #[test]
    fn a_field_that_a_named_wire_or_an_output_takes_has_their_name() {
        let out = verilog(&format!(
            "{PARTS}
            module M(s: S) -> (y: u<4>, z: u<4>, f: In, g: u<4>) {{
                let named = s.inner;
                y = named.a;
                z = s.inner.b +% 1;
                f = s.inner;
                g = s.rd;
            }}"
        ));
        assert!(out.contains("wire [7:0] named = s[7:0];"), "{out}");
        assert!(out.contains("assign y = named[7:4];"), "{out}");
        assert!(out.contains("wire [3:0] s_inner_b = s[3:0];"), "{out}");
        assert!(out.contains("assign z = s_inner_b + 4'd1;"), "{out}");
        assert!(out.contains("assign f = named;"), "{out}");
        assert!(out.contains("assign g = s[12:9];"), "{out}");
        assert!(!out.contains("s_inner ="), "{out}");
    }

    #[test]
    fn an_element_of_a_named_array_is_named_where_it_is_a_wire() {
        let out = verilog(
            "struct In { a: u<4>, b: u<4> }
            module M(taps: [u<4>; 4], pairs: [In; 2]) -> (y: u<4>, z: u<4>, w: u<4>) {
                y = taps[1] +% taps[2] +% taps[2];
                z = taps[3];
                w = pairs[1].a +% 1;
            }",
        );
        assert!(out.contains("wire [3:0] taps_2 = taps[11:8];"), "{out}");
        assert!(
            out.contains("assign y = taps[7:4] + taps_2 + taps_2;"),
            "{out}"
        );
        assert!(out.contains("assign z = taps[15:12];"), "{out}");
        assert!(!out.contains("pairs_1 ="), "{out}");
        assert!(
            out.contains("wire [3:0] pairs_1_a = pairs[15:12];"),
            "{out}"
        );
        assert!(out.contains("assign w = pairs_1_a + 4'd1;"), "{out}");
    }

    #[test]
    fn a_field_of_an_unnamed_value_is_a_temporary() {
        let out = verilog(&format!(
            "{PARTS}
            module M(s: S, u: S, sel: bool, pairs: [In; 2], i: u<1>) -> (y: u<4>, z: u<4>) {{
                let pick = (if sel {{ s }} else {{ u }}).rd;
                y = pick +% pick;
                let b = pairs[i].b;
                z = b +% b;
            }}"
        ));
        assert!(out.contains("wire [12:0] pick_t0 = sel ? s : u;"), "{out}");
        assert!(out.contains("wire [3:0] pick = pick_t0[12:9];"), "{out}");
        assert!(!out.contains("_rd"), "{out}");
        assert!(!out.contains("pairs_"), "{out}");
    }

    #[test]
    fn a_field_of_an_instance_output_is_named_after_its_wire() {
        let out = verilog(&format!(
            "{PARTS}
            module Sub(x: u<13>) -> (o: S) {{ o = S::from_bits(x); }}
            #[top]
            module Top(x: u<13>) -> (y: u<4>) {{
                let sub = Sub(x);
                y = sub.o.rd +% sub.o.rd;
            }}"
        ));
        assert!(out.contains("wire [3:0] sub_o_rd = sub_o[12:9];"), "{out}");
        assert!(out.contains("assign y = sub_o_rd + sub_o_rd;"), "{out}");
    }

    #[test]
    fn a_part_does_not_count_among_its_owners_temporaries() {
        let out = verilog(&format!(
            "{PARTS}
            module M(s: S, a: u<4>) -> (y: u<4>) {{
                let n = a +% s.rd;
                y = (n ^ a) +% (n ^ a) +% s.rd;
            }}"
        ));
        assert!(out.contains("wire [3:0] s_rd = s[12:9];"), "{out}");
        assert!(out.contains("wire [3:0] y_t0 = n ^ a;"), "{out}");
    }

    #[test]
    fn a_struct_port_is_preceded_by_its_layout() {
        let out = verilog(
            "struct In { a: u<4>, b: bool }
            struct Out { inner: In, rest: [u<2>; 2] }
            module M(p: Out, plain: u<8>, t: (u<4>, bool), unread: In) -> (y: In, z: u<8>) {
                y = p.inner;
                z = plain ^ (t.0 ++ p.rest.bits()) ^ (t.1 as u<8>);
            }",
        );
        let expected = "module M (
    // p: Out
    //   [8:5] inner.a
    //   [4] inner.b
    //   [3:0] rest
    input wire [8:0] p,
    input wire [7:0] plain,
    // t: (u<4>, bool)
    //   [4:1] 0
    //   [0] 1
    input wire [4:0] t,
    // unread: In
    //   [4:1] a
    //   [0] b
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [4:0] unread,
    /* verilator lint_on UNUSEDSIGNAL */
    // y: In
    //   [4:1] a
    //   [0] b
    output wire [4:0] y,
    output wire [7:0] z
);
";
        assert!(out.contains(expected), "{out}");
    }

    #[test]
    fn a_renamed_or_flattened_port_gives_its_layout_under_its_verilog_name() {
        let out = verilog(
            "struct In { a: u<4>, b: bool }
            interface Bus { req: in In, ack: out bool }
            module M(bus: Bus, #[name(\"renamed\")] p: In) -> (y: bool) {
                bus.req = p;
                y = bus.ack;
            }",
        );
        assert!(
            out.contains("    // renamed: In\n    //   [4:1] a\n    //   [0] b\n    input wire [4:0] renamed,"),
            "{out}"
        );
        assert!(
            out.contains("    // bus_req: In\n    //   [4:1] a\n    //   [0] b\n    output wire [4:0] bus_req,"),
            "{out}"
        );
    }

    #[test]
    fn a_field_only_assertions_read_is_declared_with_them() {
        let out = verilog(
            "struct In { a: u<4>, b: bool }
            module M(p: In) -> (y: bool) {
                assert(p.a != 9);
                y = p.b;
            }",
        );
        assert!(
            out.contains("`ifndef SYNTHESIS\n    wire [3:0] p_a = p[4:1];\n"),
            "{out}"
        );
        assert!(out.contains("assign y = p[0];"), "{out}");
    }

    #[test]
    fn attributes_print_where_their_signals_are_declared() {
        let out = verilog(
            r#"interface Pair { a: out bool, b: out bool }
            module Inc(x: u<8>) -> (y: u<8>) { y = x +% 1; }
            #[top]
            #[verilog(keep_hierarchy = "yes")]
            module Top(#[verilog(mark_debug = "true")] a: u<8>, w: bool) -> (
                #[verilog(keep)] y: u<8>,
                #[verilog(keep = 1)] p: Pair,
            ) {
                #[verilog(ASYNC_REG = "TRUE")]
                reg r: u<8> = 0;
                r.next = a;
                #[verilog(ram_style = "block")]
                mem m: [u<8>; 4];
                comb { if w { m.write(a.trunc::<2>(), a); } }
                #[verilog(keep)]
                let s = a +% r;
                #[verilog(dont_touch = "true")]
                let i = Inc(s);
                y = i ^ m.read(a.trunc::<2>());
                p.a = w;
                p.b = !w;
            }"#,
        );
        for line in [
            "(* keep_hierarchy = \"yes\" *) module Top (\n",
            "    (* mark_debug = \"true\" *) input wire [7:0] a,\n",
            "    (* keep *) output wire [7:0] y,\n",
            "    (* keep = 1 *) output wire p_a,\n",
            "    (* keep = 1 *) output wire p_b\n",
            "    (* ASYNC_REG = \"TRUE\" *) reg [7:0] r;\n",
            "    (* ram_style = \"block\" *) reg [7:0] m [0:3];\n",
            "    (* keep *) wire [7:0] s = a + r;\n",
            "    (* dont_touch = \"true\" *) Inc i (.x(s), .y(i_y));\n",
            "    reg [7:0] m_rdata;\n",
        ] {
            assert!(out.contains(line), "{line}\n{out}");
        }
        assert!(
            out.contains("// Inc\n`timescale 1ns / 1ns\nmodule Inc ("),
            "{out}"
        );
    }

    #[test]
    fn a_chain_that_a_let_takes_carries_its_attributes() {
        let out = verilog(
            r#"module M(op: u<2>, a: u<8>, b: u<8>) -> (y: u<8>) {
                #[verilog(keep)]
                let r = match op { 0 => a, 1 => b, 2 => a & b, _ => 0 };
                y = r;
            }"#,
        );
        assert!(
            out.contains("    (* keep *) reg [7:0] r;\n    always @* begin\n"),
            "{out}"
        );
    }

    #[test]
    fn attribute_values_print_as_parameter_values() {
        let out = verilog(
            r#"const S: s<8> = -3;
            module M(a: u<8>) -> (y: u<8>) {
                #[verilog(i = 16, big = 5000000000, n = -2, t = true, c = S, x = "a\"b*)c")]
                reg r: u<8> = 0;
                r.next = a;
                y = r;
            }"#,
        );
        let line = r#"    (* i = 16, big = 33'd5000000000, n = -2, t = 1'b1, c = -8'sd3, x = "a\"b*\051c" *) reg [7:0] r;"#;
        assert!(out.contains(line), "{out}");
    }

    #[test]
    fn signals_with_attributes_are_emitted_unread_and_outside_the_region() {
        let out = verilog(
            r#"module Check(x: u<8>) -> (ok: bool) { ok = x != 3; }
            #[top]
            module M(a: u<8>, w: bool) -> (y: u<8>) {
                #[verilog(keep)]
                reg seen: u<8> = 0;
                seen.next = a;
                #[verilog(mark_debug = "true")]
                let probe = a ^ 8;
                #[verilog(keep)]
                reg watched: u<8> = 0;
                watched.next = a;
                assert watched != 200;
                #[verilog(keep_hierarchy = "yes")]
                let checked = Check(a);
                assert checked;
                #[verilog(ram_style = "block")]
                mem m: [u<8>; 4];
                comb { if w { m.write(a.trunc::<2>(), a); } }
                y = a;
            }"#,
        );
        let (outside, region) = out.split_once("`ifndef SYNTHESIS").unwrap();
        for declaration in [
            "(* keep *) reg [7:0] seen;",
            "(* mark_debug = \"true\" *) wire [7:0] probe = a ^ 8'd8;",
            "(* ram_style = \"block\" *) reg [7:0] m [0:3];",
            // Only assertions read it, so outside the region nothing does.
            "(* keep *) reg [7:0] watched;",
        ] {
            assert!(outside.contains(declaration), "{declaration}\n{out}");
            assert!(waived(&out, declaration), "{declaration}\n{out}");
        }
        let instance = "(* keep_hierarchy = \"yes\" *) Check checked (.x(a), .ok(checked_ok));";
        assert!(outside.contains(instance), "{out}");
        assert!(!region.contains("watched;"), "{out}");
        assert!(!region.contains("Check checked"), "{out}");
    }

    #[test]
    fn attributes_count_toward_no_line_limit() {
        let source = |attribute: &str| {
            format!(
                "module Leaf(a_long_input_name: u<8>, another_long_input: u<8>) -> (y: u<8>) {{
                    y = a_long_input_name ^ another_long_input;
                }}
                #[top]
                module Top(a_long_input_name: u<8>, another_long_input: u<8>) -> (y: u<8>) {{
                    {attribute}
                    let instance_with_a_long_name = Leaf(a_long_input_name, another_long_input);
                    y = instance_with_a_long_name;
                }}"
            )
        };
        let attribute =
            r#"#[verilog(keep_hierarchy = "yes", dont_touch = "true", max_fanout = 1000)]"#;
        let plain = verilog(&source(""));
        let marked = verilog(&source(attribute));
        let prefix = r#"(* keep_hierarchy = "yes", dont_touch = "true", max_fanout = 1000 *) "#;
        assert_eq!(marked.replace(prefix, ""), plain, "{marked}");
        assert!(marked.contains(prefix), "{marked}");
    }
}
