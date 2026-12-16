//! The compiled form of a flattened module. One arena of words holds every
//! node's value, and a linear instruction sequence computes the
//! combinational nodes in evaluation order.
//!
//! A value takes `words(width)` limbs of bits, then as many limbs of poison,
//! so a value of up to 64 bits takes one word of each. Poisoned bits are 0,
//! as are the bits above the width.

use super::Value;
use super::limbs::{self, words};
use crate::bits::Bits;
use crate::ir::{
    BinaryOp, ConstId, Domain, DomainId, Init, MemoryId, Module, NodeId, NodeKind, ReadDuringWrite,
    ReadKind, ReduceOp, ResetKind, ResetPolarity, ShiftKind,
};

pub struct Engine {
    /// Every value, at its slot.
    state: Vec<u64>,
    /// The offset of each node's value in `state`. A wire shares its
    /// driver's slot, and a zero extension its operand's when both take
    /// as many limbs.
    slots: Vec<u32>,
    widths: Vec<u32>,
    /// The slot of each input port.
    inputs: Vec<Option<u32>>,
    /// The slot of each node that holds the level of a domain's reset.
    resets: Vec<(DomainId, u32)>,
    program: Vec<Instr>,
    memories: Vec<Contents>,
    /// The registers of each domain, by id.
    registers: Vec<Vec<Register>>,
    /// What each memory does at its domain's edges, by id.
    ports: Vec<Ports>,
    /// The values a commit stores, gathered before any is stored.
    staging: Vec<u64>,
    stores: Vec<Store>,
    /// The words written to one memory at one edge: each word and the
    /// offset in `staging` of its new value, followed by the mask of the
    /// bits written to it.
    written: Vec<(u64, usize)>,
    /// Room for a write port's data and the bits it writes, in place in a word.
    placed: Vec<u64>,
}

/// One step of the program. Narrow instructions have operands and a result
/// of at most 64 bits. Slots and widths are those of the operands' and the
/// result's nodes.
#[derive(Debug, Clone)]
enum Instr {
    Not {
        dst: u32,
        a: u32,
        width: u32,
    },
    And {
        dst: u32,
        a: u32,
        b: u32,
    },
    Or {
        dst: u32,
        a: u32,
        b: u32,
    },
    Xor {
        dst: u32,
        a: u32,
        b: u32,
    },
    Add {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
    },
    Sub {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
    },
    Mul {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
    },
    Div {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
        signed: bool,
    },
    Rem {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
        signed: bool,
    },
    Eq {
        dst: u32,
        a: u32,
        b: u32,
    },
    Ne {
        dst: u32,
        a: u32,
        b: u32,
    },
    LtU {
        dst: u32,
        a: u32,
        b: u32,
    },
    LeU {
        dst: u32,
        a: u32,
        b: u32,
    },
    /// `width` is the operands'.
    LtS {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
    },
    LeS {
        dst: u32,
        a: u32,
        b: u32,
        width: u32,
    },
    /// `width` is the operand's.
    ReduceAnd {
        dst: u32,
        a: u32,
        width: u32,
    },
    ReduceOr {
        dst: u32,
        a: u32,
    },
    ReduceXor {
        dst: u32,
        a: u32,
    },
    Shl {
        dst: u32,
        a: u32,
        amount: u32,
        width: u32,
    },
    ShrU {
        dst: u32,
        a: u32,
        amount: u32,
        width: u32,
    },
    ShrS {
        dst: u32,
        a: u32,
        amount: u32,
        width: u32,
    },
    SignExtend {
        dst: u32,
        a: u32,
        from: u32,
        width: u32,
    },
    Slice {
        dst: u32,
        a: u32,
        lo: u32,
        width: u32,
    },
    /// A slice of at most 64 bits of a wider value of `words` limbs.
    Extract {
        dst: u32,
        a: u32,
        words: u32,
        lo: u32,
        width: u32,
    },
    Concat {
        dst: u32,
        high: u32,
        low: u32,
        low_width: u32,
    },
    /// Copies of `a` side by side: `ones` has a 1 at the lowest bit of each.
    Repeat {
        dst: u32,
        a: u32,
        ones: u64,
    },
    Reverse {
        dst: u32,
        a: u32,
        width: u32,
    },
    Mux {
        dst: u32,
        select: u32,
        then: u32,
        otherwise: u32,
    },
    /// `racing` is the domain of a read in another domain than its memory.
    MemRead {
        dst: u32,
        memory: u32,
        address: u32,
        width: u32,
        racing: Option<DomainId>,
    },
    /// Loads the register at `dst` with its reset value at `init` while
    /// the 1-bit `reset` is `active`, and with poison while it is poison.
    Reset {
        dst: u32,
        init: u32,
        width: u32,
        reset: u32,
        active: bool,
    },
    Wide(Box<Wide>),
}

/// An instruction with an operand or a result wider than 64 bits. `a`, `b`
/// and `c` are its operands in node order, `a_width` and `b_width` the
/// widths of the first two, and `width` the result's.
#[derive(Debug, Clone)]
struct Wide {
    op: WideOp,
    dst: u32,
    a: u32,
    b: u32,
    c: u32,
    width: u32,
    a_width: u32,
    b_width: u32,
}

#[derive(Debug, Clone, Copy)]
enum WideOp {
    Not,
    Binary(BinaryOp),
    Reduce(ReduceOp),
    Shift(ShiftKind),
    Extend {
        signed: bool,
    },
    Slice {
        lo: u32,
    },
    Concat,
    Repeat,
    Reverse,
    Mux,
    MemRead {
        memory: u32,
        racing: Option<DomainId>,
    },
}

/// A memory's words, each laid out as a value in the arena.
struct Contents {
    width: u32,
    depth: u64,
    domain: DomainId,
    words: Vec<u64>,
    /// The bits the writes of the current edge write, while reads in other
    /// domains with an edge now read them.
    race: Option<Race>,
}

/// The bits a memory's writes write at one edge, which a read in another
/// domain with an edge at the same time reads as poison.
struct Race {
    /// The domains with an edge now.
    domains: Vec<DomainId>,
    /// Whether a write with a poisoned address writes every word.
    everything: bool,
    /// Each word written and the offset in `masks` of the bits written.
    words: Vec<(u64, usize)>,
    masks: Vec<u64>,
    /// The limbs of a mask.
    count: usize,
}

impl Race {
    /// The bits written to `word`, or `None` if every bit of it is.
    fn mask(&self, word: u64) -> Option<&[u64]> {
        if self.everything {
            return None;
        }
        let count = self.count;
        let &(_, at) = self.words.iter().find(|&&(written, _)| written == word)?;
        Some(&self.masks[at..at + count])
    }

    /// Whether a read in `domain` of `word` races a write.
    fn hits(&self, domain: DomainId, word: u64) -> bool {
        self.domains.contains(&domain)
            && (self.everything || self.words.iter().any(|&(written, _)| written == word))
    }
}

impl Contents {
    /// The number of arena words a memory word takes.
    fn stride(&self) -> usize {
        2 * words(self.width)
    }
}

struct Register {
    slot: u32,
    next: u32,
    /// The slot of its reset value.
    init: Option<u32>,
    width: u32,
    /// Whether its domain's reset loads it: it has a reset value and no
    /// reset of its own.
    domain_reset: bool,
    /// The slot of the 1-bit node that holds its async reset, its own or
    /// its domain's, if a node does, and the level that asserts it.
    async_reset: Option<(u32, bool)>,
}

/// A memory's write ports and sync reads.
#[derive(Default)]
struct Ports {
    writes: Vec<WritePort>,
    reads: Vec<SyncRead>,
    /// The domains of its reads in other domains than its own, sync or async.
    racing: Vec<DomainId>,
    /// Whether one of those reads is async.
    racing_async: bool,
}

struct WritePort {
    address: u32,
    address_width: u32,
    data: u32,
    enable: u32,
    /// The bits of the word it writes, from `lo`, as many as `data` has.
    lo: u32,
    width: u32,
}

struct SyncRead {
    slot: u32,
    domain: DomainId,
    address: u32,
    address_width: u32,
    policy: ReadDuringWrite,
}

/// Where a commit stores a staged value.
enum Store {
    /// `len` words of `staging` from `from` into the arena at `slot`.
    State { slot: u32, from: usize, len: usize },
    /// Into word `word` of `memory`, from `staging` at `from`.
    Word {
        memory: usize,
        word: u64,
        from: usize,
    },
    /// Every word of `memory` becomes poison.
    Poison { memory: usize },
}

impl Engine {
    /// Compiles `module`, a flattened module, and puts it in the power-on
    /// state: registers with a reset value start at it in an `init: defined`
    /// domain, and every other register and every sync read as poison.
    /// Every input is 0. A register whose async reset a node drives, its
    /// own or its domain's, is loaded by an instruction after that node.
    pub fn new(module: &Module, domains: &[Domain]) -> Self {
        let mut state = Vec::new();
        let mut slots = vec![u32::MAX; module.nodes.len()];
        let mut inputs = vec![None; module.inputs.len()];
        let mut resets = Vec::new();
        let mut ports: Vec<Ports> = module.memories.iter().map(|_| Ports::default()).collect();
        let mut program = Vec::new();
        let allocate = |state: &mut Vec<u64>, width: u32| {
            let slot = state.len();
            state.resize(slot + 2 * words(width), 0);
            u32::try_from(slot).expect("every slot is below 2^32 words")
        };
        // The slot of each register's reset value, and its async reset if a node drives it.
        let mut inits: Vec<Option<u32>> = vec![None; module.nodes.len()];
        let mut async_resets: Vec<Option<(u32, bool)>> = vec![None; module.nodes.len()];

        for &id in &module.order {
            let node = module.node(id);
            let index = id.0 as usize;
            match node.kind {
                NodeKind::Wire { driver } => {
                    slots[index] = slots[driver.0 as usize];
                    continue;
                }
                NodeKind::Extend {
                    value,
                    signed: false,
                } if words(module.node(value).width) == words(node.width) => {
                    slots[index] = slots[value.0 as usize];
                    continue;
                }
                _ => {}
            }
            let slot = allocate(&mut state, node.width);
            slots[index] = slot;
            match node.kind {
                NodeKind::Input(port) => inputs[port] = Some(slot),
                NodeKind::Const(constant) => {
                    store(&mut state, slot, &defined(module, constant, node.width))
                }
                NodeKind::Poison => store(&mut state, slot, &Value::poison(node.width)),
                NodeKind::Reset(domain) => {
                    // A reset starts deasserted.
                    let reset = domains[domain.0 as usize].reset.as_ref();
                    let low = reset.is_some_and(|reset| reset.polarity == ResetPolarity::Low);
                    store(&mut state, slot, &Value::defined(Bits::from_bool(low)));
                    resets.push((domain, slot));
                }
                NodeKind::Reg {
                    domain,
                    init: Some(init),
                    reset,
                    ..
                } => {
                    let at = allocate(&mut state, node.width);
                    store(&mut state, at, &defined(module, init, node.width));
                    inits[index] = Some(at);
                    let settings = &domains[domain.0 as usize];
                    let reset = match reset {
                        Some(reset) => Some((reset, true)),
                        None => settings
                            .reset
                            .as_ref()
                            .filter(|reset| reset.kind == ResetKind::Async)
                            .and_then(|reset| {
                                let node = module.driver(domain)?;
                                Some((node, reset.polarity == ResetPolarity::High))
                            }),
                    };
                    if let Some((reset, active)) = reset {
                        let reset = slots[reset.0 as usize];
                        async_resets[index] = Some((reset, active));
                        program.push(Instr::Reset {
                            dst: slot,
                            init: at,
                            width: node.width,
                            reset,
                            active,
                        });
                    }
                }
                NodeKind::Reg { .. }
                | NodeKind::MemRead {
                    kind: ReadKind::Sync(_),
                    ..
                } => {}
                kind => {
                    // A read in another domain than its memory can race its writes.
                    let racing = match kind {
                        NodeKind::MemRead { memory, .. } => node
                            .domain
                            .filter(|&domain| domain != module.memory(memory).domain),
                        _ => None,
                    };
                    if let (NodeKind::MemRead { memory, .. }, Some(domain)) = (kind, racing) {
                        let ports = &mut ports[memory.0 as usize];
                        ports.racing.push(domain);
                        ports.racing_async = true;
                    }
                    program.push(instruction(module, &slots, kind, slot, node.width, racing));
                }
            }
        }

        let mut registers: Vec<Vec<Register>> = domains.iter().map(|_| Vec::new()).collect();
        let slot = |id: NodeId| slots[id.0 as usize];
        let width = |id: NodeId| module.node(id).width;
        for (index, node) in module.nodes.iter().enumerate() {
            match node.kind {
                NodeKind::Reg {
                    domain,
                    next,
                    reset,
                    ..
                } => {
                    let init = inits[index];
                    let register = Register {
                        slot: slots[index],
                        next: slot(next),
                        init,
                        width: node.width,
                        domain_reset: init.is_some() && reset.is_none(),
                        async_reset: async_resets[index],
                    };
                    let value = match init {
                        Some(init) if domains[domain.0 as usize].init == Init::Defined => {
                            read(&state, init, node.width)
                        }
                        _ => Value::poison(node.width),
                    };
                    store(&mut state, register.slot, &value);
                    registers[domain.0 as usize].push(register);
                }
                NodeKind::MemRead {
                    memory,
                    address,
                    kind: ReadKind::Sync(policy),
                } => {
                    store(&mut state, slots[index], &Value::poison(node.width));
                    let domain = node.domain.unwrap_or(module.memory(memory).domain);
                    if domain != module.memory(memory).domain {
                        ports[memory.0 as usize].racing.push(domain);
                    }
                    ports[memory.0 as usize].reads.push(SyncRead {
                        slot: slots[index],
                        domain,
                        address: slot(address),
                        address_width: width(address),
                        policy,
                    });
                }
                _ => {}
            }
        }

        // Contents apply in every domain. Words without contents start as poison.
        let memories = module
            .memories
            .iter()
            .zip(&mut ports)
            .map(|(memory, ports)| {
                ports.writes = memory
                    .writes
                    .iter()
                    .map(|port| WritePort {
                        address: slot(port.address),
                        address_width: width(port.address),
                        data: slot(port.data),
                        enable: slot(port.enable),
                        lo: port.lo,
                        width: width(port.data),
                    })
                    .collect();
                let stride = 2 * words(memory.width);
                let mut contents = vec![0; memory.depth as usize * stride];
                for (word, region) in contents.chunks_mut(stride).enumerate() {
                    let value = match memory.init.get(word as u32) {
                        Some(bits) => Value::defined(bits),
                        None => Value::poison(memory.width),
                    };
                    place(region, &value);
                }
                Contents {
                    width: memory.width,
                    depth: u64::from(memory.depth),
                    domain: memory.domain,
                    words: contents,
                    race: None,
                }
            })
            .collect();

        Self {
            state,
            slots,
            widths: module.nodes.iter().map(|node| node.width).collect(),
            inputs,
            resets,
            program,
            memories,
            registers,
            ports,
            staging: Vec::new(),
            stores: Vec::new(),
            written: Vec::new(),
            placed: Vec::new(),
        }
    }

    /// Gives the nodes that hold the level of `domain`'s reset `level`.
    pub fn set_reset(&mut self, domain: DomainId, level: bool) {
        for &(_, slot) in self.resets.iter().filter(|(of, _)| *of == domain) {
            store(
                &mut self.state,
                slot,
                &Value::defined(Bits::from_bool(level)),
            );
        }
    }

    /// Drives input `port` with `bits`.
    pub fn set_input(&mut self, port: usize, bits: &Bits) {
        if let Some(slot) = self.inputs[port] {
            store(&mut self.state, slot, &Value::defined(bits.clone()));
        }
    }

    /// The value of `node`.
    pub fn value(&self, node: NodeId) -> Value {
        let index = node.0 as usize;
        read(&self.state, self.slots[index], self.widths[index])
    }

    /// Word `index` of `memory`.
    pub fn word(&self, memory: MemoryId, index: u32) -> Value {
        let contents = &self.memories[memory.0 as usize];
        let (width, count) = (contents.width, words(contents.width));
        let at = index as usize * contents.stride();
        Value {
            bits: Bits::from_words(width, &contents.words[at..at + count]),
            poison: Bits::from_words(width, &contents.words[at + count..at + 2 * count]),
        }
    }

    /// Whether no bit of `node` is poison.
    pub fn is_defined(&self, node: NodeId) -> bool {
        let index = node.0 as usize;
        let count = words(self.widths[index]);
        let slot = self.slots[index] as usize;
        limbs::is_zero(&self.state[slot + count..slot + 2 * count])
    }

    /// The low bit of `node`, or `None` if any of its bits is poison.
    pub fn flag(&self, node: NodeId) -> Option<bool> {
        let slot = self.slots[node.0 as usize] as usize;
        self.is_defined(node).then(|| self.state[slot] & 1 == 1)
    }

    /// Holds every register that `domain`'s reset loads at its reset value.
    pub fn hold(&mut self, domain: DomainId) {
        for register in &self.registers[domain.0 as usize] {
            if let Some(init) = register.init.filter(|_| register.domain_reset) {
                let len = 2 * words(register.width);
                let from = init as usize;
                self.state
                    .copy_within(from..from + len, register.slot as usize);
            }
        }
    }

    /// Computes every combinational node from the inputs and the state.
    pub fn run(&mut self) {
        let s = &mut self.state[..];
        for instruction in &self.program {
            execute(s, &self.memories, instruction);
        }
    }

    /// Loads every register of `domains` with its next value, or, if its
    /// domain's reset loads it, with its reset value where `in_reset` is
    /// true for the domain and with poison where it is `None`. A register
    /// whose async reset a node drives follows that node instead. Samples
    /// the sync reads and performs the writes of the memories of `domains`.
    /// Every new value is gathered before any is stored.
    pub fn commit(&mut self, domains: &[DomainId], in_reset: impl Fn(DomainId) -> Option<bool>) {
        self.staging.clear();
        self.stores.clear();
        self.race(domains);

        for memory in 0..self.memories.len() {
            let ports = &self.ports[memory];
            if domains.contains(&self.memories[memory].domain)
                || ports
                    .reads
                    .iter()
                    .any(|read| domains.contains(&read.domain))
            {
                self.stage_memory(memory, domains);
            }
        }

        for &domain in domains {
            let in_domain = in_reset(domain);
            for register in &self.registers[domain.0 as usize] {
                let reset = match register.async_reset {
                    Some((slot, active)) => {
                        let (level, poisoned) = get(&self.state, slot);
                        (poisoned & 1 == 0).then_some((level & 1 == 1) == active)
                    }
                    None if register.domain_reset => in_domain,
                    None => Some(false),
                };
                let len = 2 * words(register.width);
                self.stores.push(Store::State {
                    slot: register.slot,
                    from: self.staging.len(),
                    len,
                });
                // A register without a reset value ignores reset.
                let from = match (register.init, reset) {
                    (Some(init), Some(true)) => init,
                    (Some(_), None) => {
                        let from = self.staging.len();
                        self.staging.resize(from + len, 0);
                        poison(&mut self.staging[from..], register.width);
                        continue;
                    }
                    _ => register.next,
                } as usize;
                self.staging
                    .extend_from_slice(&self.state[from..from + len]);
            }
        }

        for store in &self.stores {
            match *store {
                Store::State { slot, from, len } => {
                    let slot = slot as usize;
                    self.state[slot..slot + len].copy_from_slice(&self.staging[from..from + len]);
                }
                Store::Word { memory, word, from } => {
                    let contents = &mut self.memories[memory];
                    let stride = contents.stride();
                    let at = word as usize * stride;
                    contents.words[at..at + stride]
                        .copy_from_slice(&self.staging[from..from + stride]);
                }
                Store::Poison { memory } => {
                    let contents = &mut self.memories[memory];
                    let (stride, width) = (contents.stride(), contents.width);
                    for region in contents.words.chunks_mut(stride) {
                        poison(region, width);
                    }
                }
            }
        }
        for contents in &mut self.memories {
            contents.race = None;
        }
    }

    /// Records, for each memory with an edge in `domains` and a read in
    /// another domain with an edge there too, the bits its writes write at
    /// this edge. Returns whether an async read of one of them races a
    /// write, so the program must run again for the edge.
    pub fn race(&mut self, domains: &[DomainId]) -> bool {
        let mut again = false;
        for memory in 0..self.memories.len() {
            let (ports, contents) = (&self.ports[memory], &self.memories[memory]);
            let race = (domains.contains(&contents.domain)
                && ports.racing.iter().any(|domain| domains.contains(domain)))
            .then(|| written(&self.state, contents, &ports.writes, domains));
            again |= ports.racing_async
                && race
                    .as_ref()
                    .is_some_and(|race| race.everything || !race.words.is_empty());
            self.memories[memory].race = race;
        }
        again
    }

    /// Stages what `memory`'s write ports write and its sync reads read at
    /// this edge of `domains`. A bit written by two ports, or by one whose
    /// enable is poison, becomes poison. A poisoned address with an enable
    /// that is not a defined 0 poisons every word. A read in another domain
    /// reads the bits written now as poison.
    fn stage_memory(&mut self, memory: usize, domains: &[DomainId]) {
        let contents = &self.memories[memory];
        let (stride, width) = (contents.stride(), contents.width);
        let count = words(width);
        self.written.clear();
        let mut everything = false;
        let writing = domains.contains(&contents.domain);

        for port in self.ports[memory].writes.iter().filter(|_| writing) {
            let enable = &self.state[port.enable as usize..];
            let (enabled, defined) = (enable[0] != 0, enable[1] == 0);
            if defined && !enabled {
                continue;
            }
            let Some(word) = address(
                &self.state,
                port.address,
                port.address_width,
                contents.depth,
            ) else {
                everything = true;
                continue;
            };
            let from = match self.written.iter().find(|&&(written, _)| written == word) {
                Some(&(_, from)) => from,
                None => {
                    let from = self.staging.len();
                    let at = word as usize * stride;
                    self.staging
                        .extend_from_slice(&contents.words[at..at + stride]);
                    self.staging.resize(from + stride + count, 0);
                    self.written.push((word, from));
                    from
                }
            };

            // The port's bits, its data's bits and its data's poison, each
            // in place in a word.
            self.placed.clear();
            self.placed.resize(3 * count, 0);
            let (range, data) = self.placed.split_at_mut(count);
            let (bits, poison) = data.split_at_mut(count);
            set_range(range, port.lo, port.width);
            let source = port.data as usize;
            let source_count = words(port.width);
            limbs::concat(
                bits,
                &self.state[source..source + source_count],
                &[],
                port.lo,
            );
            limbs::concat(
                poison,
                &self.state[source + source_count..source + 2 * source_count],
                &[],
                port.lo,
            );

            let staged = &mut self.staging[from..from + stride + count];
            let (value, touched) = staged.split_at_mut(stride);
            let (value_bits, value_poison) = value.split_at_mut(count);
            for index in 0..count {
                let mask = range[index];
                let clash = touched[index] & mask;
                let (new_bits, new_poison) = match defined {
                    true => (bits[index], poison[index] | clash),
                    false => (0, mask),
                };
                value_bits[index] = (value_bits[index] & !mask) | (new_bits & mask & !clash);
                value_poison[index] = (value_poison[index] & !mask) | (new_poison & mask);
                touched[index] |= mask;
            }
        }

        let reads = self.ports[memory].reads.iter();
        for read in reads.filter(|read| domains.contains(&read.domain)) {
            let word = address(
                &self.state,
                read.address,
                read.address_width,
                contents.depth,
            );
            let from = self.staging.len();
            match (word, read.policy) {
                (Some(word), _) if read.domain != contents.domain => {
                    let at = word as usize * stride;
                    self.staging
                        .extend_from_slice(&contents.words[at..at + stride]);
                    let race = contents.race.as_ref();
                    if let Some(race) = race.filter(|race| race.hits(read.domain, word)) {
                        let staged = &mut self.staging[from..from + stride];
                        match race.mask(word) {
                            Some(written) => {
                                let (bits, poison) = staged.split_at_mut(count);
                                for index in 0..count {
                                    poison[index] |= written[index];
                                    bits[index] &= !poison[index];
                                }
                            }
                            None => poison(staged, width),
                        }
                    }
                }
                (Some(word), ReadDuringWrite::Old) => {
                    let at = word as usize * stride;
                    self.staging
                        .extend_from_slice(&contents.words[at..at + stride]);
                }
                (Some(word), ReadDuringWrite::New) if !everything => {
                    match self.written.iter().find(|&&(written, _)| written == word) {
                        Some(&(_, data)) => {
                            self.staging.extend_from_within(data..data + stride);
                        }
                        None => {
                            let at = word as usize * stride;
                            self.staging
                                .extend_from_slice(&contents.words[at..at + stride]);
                        }
                    }
                }
                _ => {
                    self.staging.resize(from + stride, 0);
                    poison(&mut self.staging[from..], contents.width);
                }
            }
            self.stores.push(Store::State {
                slot: read.slot,
                from,
                len: stride,
            });
        }

        if !writing {
            return;
        }
        if everything {
            self.stores.push(Store::Poison { memory });
        } else {
            for &(word, from) in &self.written {
                self.stores.push(Store::Word { memory, word, from });
            }
        }
    }

    /// Writes `value` into `node`'s slot, poison included.
    #[cfg(test)]
    pub fn poke(&mut self, node: NodeId, value: &Value) {
        store(&mut self.state, self.slots[node.0 as usize], value);
    }
}

/// The instruction computing a node of `kind` into `dst`.
fn instruction(
    module: &Module,
    slots: &[u32],
    kind: NodeKind,
    dst: u32,
    width: u32,
    racing: Option<DomainId>,
) -> Instr {
    let slot = |id: NodeId| slots[id.0 as usize];
    let width_of = |id: NodeId| module.node(id).width;
    let narrow = width <= 64 && kind.operands().all(|operand| width_of(operand) <= 64);
    let wide = |op, operands: &[NodeId]| {
        let a = operands.first().copied();
        let b = operands.get(1).copied();
        Instr::Wide(Box::new(Wide {
            op,
            dst,
            a: a.map_or(0, slot),
            b: b.map_or(0, slot),
            c: operands.get(2).copied().map_or(0, slot),
            width,
            a_width: a.map_or(0, width_of),
            b_width: b.map_or(0, width_of),
        }))
    };

    match kind {
        NodeKind::Not(a) if narrow => Instr::Not {
            dst,
            a: slot(a),
            width,
        },
        NodeKind::Not(a) => wide(WideOp::Not, &[a]),
        NodeKind::Binary(op, a, b) if narrow => {
            let (a, b, operand_width) = (slot(a), slot(b), width_of(a));
            match op {
                BinaryOp::And => Instr::And { dst, a, b },
                BinaryOp::Or => Instr::Or { dst, a, b },
                BinaryOp::Xor => Instr::Xor { dst, a, b },
                BinaryOp::Add => Instr::Add { dst, a, b, width },
                BinaryOp::Sub => Instr::Sub { dst, a, b, width },
                BinaryOp::Mul => Instr::Mul { dst, a, b, width },
                BinaryOp::DivU | BinaryOp::DivS => Instr::Div {
                    dst,
                    a,
                    b,
                    width,
                    signed: op == BinaryOp::DivS,
                },
                BinaryOp::RemU | BinaryOp::RemS => Instr::Rem {
                    dst,
                    a,
                    b,
                    width,
                    signed: op == BinaryOp::RemS,
                },
                BinaryOp::Eq => Instr::Eq { dst, a, b },
                BinaryOp::Ne => Instr::Ne { dst, a, b },
                BinaryOp::LtU => Instr::LtU { dst, a, b },
                BinaryOp::LeU => Instr::LeU { dst, a, b },
                BinaryOp::LtS => Instr::LtS {
                    dst,
                    a,
                    b,
                    width: operand_width,
                },
                BinaryOp::LeS => Instr::LeS {
                    dst,
                    a,
                    b,
                    width: operand_width,
                },
            }
        }
        NodeKind::Binary(op, a, b) => wide(WideOp::Binary(op), &[a, b]),
        NodeKind::Reduce(op, a) if narrow => {
            let (a, operand_width) = (slot(a), width_of(a));
            match op {
                ReduceOp::And => Instr::ReduceAnd {
                    dst,
                    a,
                    width: operand_width,
                },
                ReduceOp::Or => Instr::ReduceOr { dst, a },
                ReduceOp::Xor => Instr::ReduceXor { dst, a },
            }
        }
        NodeKind::Reduce(op, a) => wide(WideOp::Reduce(op), &[a]),
        NodeKind::Shift {
            kind,
            value,
            amount,
        } if narrow => {
            let (a, amount) = (slot(value), slot(amount));
            match kind {
                ShiftKind::Left => Instr::Shl {
                    dst,
                    a,
                    amount,
                    width,
                },
                ShiftKind::RightLogical => Instr::ShrU {
                    dst,
                    a,
                    amount,
                    width,
                },
                ShiftKind::RightArithmetic => Instr::ShrS {
                    dst,
                    a,
                    amount,
                    width,
                },
            }
        }
        NodeKind::Shift {
            kind,
            value,
            amount,
        } => wide(WideOp::Shift(kind), &[value, amount]),
        NodeKind::Extend {
            value,
            signed: true,
        } if narrow => Instr::SignExtend {
            dst,
            a: slot(value),
            from: width_of(value),
            width,
        },
        NodeKind::Extend { value, signed } => wide(WideOp::Extend { signed }, &[value]),
        NodeKind::Slice { value, lo } if narrow => Instr::Slice {
            dst,
            a: slot(value),
            lo,
            width,
        },
        NodeKind::Slice { value, lo } if width <= 64 => Instr::Extract {
            dst,
            a: slot(value),
            words: words(width_of(value)) as u32,
            lo,
            width,
        },
        NodeKind::Slice { value, lo } => wide(WideOp::Slice { lo }, &[value]),
        NodeKind::Concat { high, low } if narrow => Instr::Concat {
            dst,
            high: slot(high),
            low: slot(low),
            low_width: width_of(low),
        },
        NodeKind::Concat { high, low } => wide(WideOp::Concat, &[high, low]),
        NodeKind::Repeat(a) if narrow => {
            let from = width_of(a);
            let ones = (0..width).step_by(from as usize).map(|lo| 1 << lo).sum();
            Instr::Repeat {
                dst,
                a: slot(a),
                ones,
            }
        }
        NodeKind::Repeat(a) => wide(WideOp::Repeat, &[a]),
        NodeKind::Reverse(a) if narrow => Instr::Reverse {
            dst,
            a: slot(a),
            width,
        },
        NodeKind::Reverse(a) => wide(WideOp::Reverse, &[a]),
        NodeKind::Mux {
            select,
            then,
            otherwise,
        } if narrow => Instr::Mux {
            dst,
            select: slot(select),
            then: slot(then),
            otherwise: slot(otherwise),
        },
        NodeKind::Mux {
            select,
            then,
            otherwise,
        } => wide(WideOp::Mux, &[select, then, otherwise]),
        NodeKind::MemRead {
            memory, address, ..
        } if narrow => Instr::MemRead {
            dst,
            memory: memory.0,
            address: slot(address),
            width,
            racing,
        },
        NodeKind::MemRead {
            memory, address, ..
        } => wide(
            WideOp::MemRead {
                memory: memory.0,
                racing,
            },
            &[address],
        ),
        NodeKind::Input(_)
        | NodeKind::Const(_)
        | NodeKind::Poison
        | NodeKind::Reset(_)
        | NodeKind::Wire { .. }
        | NodeKind::Reg { .. } => unreachable!("a node without an instruction"),
        NodeKind::InstanceOutput { .. } => unreachable!("a flattened design has no instances"),
    }
}

/// The bits a narrow value of `width` bits may use.
#[inline(always)]
fn mask(width: u32) -> u64 {
    u64::MAX >> (64 - width)
}

/// A narrow value's bits and poison.
#[inline(always)]
fn get(s: &[u64], slot: u32) -> (u64, u64) {
    (s[slot as usize], s[slot as usize + 1])
}

#[inline(always)]
fn put(s: &mut [u64], slot: u32, bits: u64, poison: u64) {
    s[slot as usize] = bits;
    s[slot as usize + 1] = poison;
}

/// `value` masked to `width` bits, or all poison if `poisoned` has a bit set.
#[inline(always)]
fn strict(s: &mut [u64], dst: u32, poisoned: u64, value: u64, width: u32) {
    if poisoned == 0 {
        put(s, dst, value & mask(width), 0);
    } else {
        put(s, dst, 0, mask(width));
    }
}

/// The low `width` bits of `value` as two's complement.
#[inline(always)]
fn signed(value: u64, width: u32) -> i64 {
    ((value << (64 - width)) as i64) >> (64 - width)
}

fn execute(s: &mut [u64], memories: &[Contents], instruction: &Instr) {
    match *instruction {
        Instr::Reset {
            dst,
            init,
            width,
            reset,
            active,
        } => {
            let (level, poisoned) = get(s, reset);
            let len = 2 * words(width);
            let dst = dst as usize;
            if poisoned & 1 == 1 {
                poison(&mut s[dst..dst + len], width);
            } else if (level & 1 == 1) == active {
                s.copy_within(init as usize..init as usize + len, dst);
            }
        }
        Instr::Not { dst, a, width } => {
            let (x, p) = get(s, a);
            put(s, dst, !x & !p & mask(width), p);
        }
        // A defined 0 decides an `&`, and a defined 1 an `|`. Poisoned bits
        // are stored as 0, so `x` and `y` hold only defined ones.
        Instr::And { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let poison = (px & (y | py)) | (py & (x | px));
            put(s, dst, x & y, poison);
        }
        Instr::Or { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let poison = (px & !y) | (py & !x);
            put(s, dst, (x | y) & !poison, poison);
        }
        Instr::Xor { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let poison = px | py;
            put(s, dst, (x ^ y) & !poison, poison);
        }
        Instr::Add { dst, a, b, width } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, x.wrapping_add(y), width);
        }
        Instr::Sub { dst, a, b, width } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, x.wrapping_sub(y), width);
        }
        Instr::Mul { dst, a, b, width } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, x.wrapping_mul(y), width);
        }
        // A zero divisor gives poison. Signed overflow wraps.
        Instr::Div {
            dst,
            a,
            b,
            width,
            signed: sign,
        } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let poisoned = px | py | u64::from(y == 0);
            let quotient = match (y, sign) {
                (0, _) => 0,
                (_, false) => x / y,
                (_, true) => signed(x, width).wrapping_div(signed(y, width)) as u64,
            };
            strict(s, dst, poisoned, quotient, width);
        }
        Instr::Rem {
            dst,
            a,
            b,
            width,
            signed: sign,
        } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let poisoned = px | py | u64::from(y == 0);
            let remainder = match (y, sign) {
                (0, _) => 0,
                (_, false) => x % y,
                (_, true) => signed(x, width).wrapping_rem(signed(y, width)) as u64,
            };
            strict(s, dst, poisoned, remainder, width);
        }
        Instr::Eq { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, u64::from(x == y), 1);
        }
        Instr::Ne { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, u64::from(x != y), 1);
        }
        Instr::LtU { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, u64::from(x < y), 1);
        }
        Instr::LeU { dst, a, b } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            strict(s, dst, px | py, u64::from(x <= y), 1);
        }
        Instr::LtS { dst, a, b, width } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let less = signed(x, width) < signed(y, width);
            strict(s, dst, px | py, u64::from(less), 1);
        }
        Instr::LeS { dst, a, b, width } => {
            let ((x, px), (y, py)) = (get(s, a), get(s, b));
            let at_most = signed(x, width) <= signed(y, width);
            strict(s, dst, px | py, u64::from(at_most), 1);
        }
        Instr::ReduceAnd { dst, a, width } => {
            let (x, p) = get(s, a);
            strict(s, dst, p, u64::from(x == mask(width)), 1);
        }
        Instr::ReduceOr { dst, a } => {
            let (x, p) = get(s, a);
            strict(s, dst, p, u64::from(x != 0), 1);
        }
        Instr::ReduceXor { dst, a } => {
            let (x, p) = get(s, a);
            strict(s, dst, p, u64::from(x.count_ones() % 2), 1);
        }
        // A poisoned amount poisons the whole result. Otherwise poison moves
        // with its bits, and bits shifted in are defined, except that an
        // arithmetic shift copies the sign bit's poison.
        Instr::Shl {
            dst,
            a,
            amount,
            width,
        } => {
            let ((x, p), (n, pn)) = (get(s, a), get(s, amount));
            match (pn, n) {
                (0, n) if n < u64::from(width) => {
                    put(s, dst, (x << n) & mask(width), (p << n) & mask(width));
                }
                (0, _) => put(s, dst, 0, 0),
                _ => put(s, dst, 0, mask(width)),
            }
        }
        Instr::ShrU {
            dst,
            a,
            amount,
            width,
        } => {
            let ((x, p), (n, pn)) = (get(s, a), get(s, amount));
            match (pn, n) {
                (0, n) if n < u64::from(width) => put(s, dst, x >> n, p >> n),
                (0, _) => put(s, dst, 0, 0),
                _ => put(s, dst, 0, mask(width)),
            }
        }
        Instr::ShrS {
            dst,
            a,
            amount,
            width,
        } => {
            let ((x, p), (n, pn)) = (get(s, a), get(s, amount));
            if pn != 0 {
                put(s, dst, 0, mask(width));
            } else {
                let n = n.min(u64::from(width) - 1);
                let poison = (signed(p, width) >> n) as u64 & mask(width);
                let bits = (signed(x, width) >> n) as u64 & mask(width);
                put(s, dst, bits & !poison, poison);
            }
        }
        Instr::SignExtend {
            dst,
            a,
            from,
            width,
        } => {
            let (x, p) = get(s, a);
            let poison = signed(p, from) as u64 & mask(width);
            put(s, dst, signed(x, from) as u64 & mask(width), poison);
        }
        Instr::Slice { dst, a, lo, width } => {
            let (x, p) = get(s, a);
            put(s, dst, (x >> lo) & mask(width), (p >> lo) & mask(width));
        }
        Instr::Extract {
            dst,
            a,
            words,
            lo,
            width,
        } => {
            let (a, count) = (a as usize, words as usize);
            let (index, offset) = ((lo / 64) as usize, lo % 64);
            let part = |base: usize| {
                let low = s[base + index] >> offset;
                let high = if offset != 0 && index + 1 < count {
                    s[base + index + 1] << (64 - offset)
                } else {
                    0
                };
                (low | high) & mask(width)
            };
            let (bits, poison) = (part(a), part(a + count));
            put(s, dst, bits, poison);
        }
        Instr::Concat {
            dst,
            high,
            low,
            low_width,
        } => {
            let ((h, ph), (l, pl)) = (get(s, high), get(s, low));
            put(s, dst, (h << low_width) | l, (ph << low_width) | pl);
        }
        // The copies don't overlap, so the products carry nothing.
        Instr::Repeat { dst, a, ones } => {
            let (x, p) = get(s, a);
            put(s, dst, x.wrapping_mul(ones), p.wrapping_mul(ones));
        }
        Instr::Reverse { dst, a, width } => {
            let (x, p) = get(s, a);
            let unused = 64 - width;
            put(
                s,
                dst,
                x.reverse_bits() >> unused,
                p.reverse_bits() >> unused,
            );
        }
        Instr::Mux {
            dst,
            select,
            then,
            otherwise,
        } => {
            let (choice, poisoned) = get(s, select);
            if poisoned != 0 {
                // The bits on which both inputs agree don't depend on the select.
                let ((x, px), (y, py)) = (get(s, then), get(s, otherwise));
                let poison = px | py | (x ^ y);
                put(s, dst, x & !poison, poison);
            } else {
                let (x, p) = get(s, if choice != 0 { then } else { otherwise });
                put(s, dst, x, p);
            }
        }
        Instr::MemRead {
            dst,
            memory,
            address,
            width,
            racing,
        } => {
            let contents = &memories[memory as usize];
            let (word, poisoned) = get(s, address);
            if poisoned != 0 || word >= contents.depth {
                put(s, dst, 0, mask(width));
            } else {
                let at = 2 * word as usize;
                let (bits, mut poison) = (contents.words[at], contents.words[at + 1]);
                if let (Some(domain), Some(race)) = (racing, &contents.race)
                    && race.hits(domain, word)
                {
                    poison |= race.mask(word).map_or(mask(width), |written| written[0]);
                }
                put(s, dst, bits & !poison, poison);
            }
        }
        Instr::Wide(ref wide) => execute_wide(s, memories, wide),
    }
}

/// The arena with a value's words taken out for writing.
struct Rest<'a> {
    before: &'a [u64],
    after: &'a [u64],
    /// The offset of `after` in the arena.
    start: usize,
}

impl Rest<'_> {
    /// The bits and poison limbs of the `width`-bit value at `slot`.
    fn value(&self, slot: u32, width: u32) -> (&[u64], &[u64]) {
        let (slot, count) = (slot as usize, words(width));
        let all = if slot < self.before.len() {
            &self.before[slot..slot + 2 * count]
        } else {
            &self.after[slot - self.start..][..2 * count]
        };
        all.split_at(count)
    }
}

/// Writes all poison into `bits` and `poison`, `width` bits each.
fn poisoned(bits: &mut [u64], poison: &mut [u64], width: u32) {
    bits.fill(0);
    limbs::fill(poison, width);
}

/// Sets bits `lo .. lo + width` of `mask` and clears the others.
fn set_range(mask: &mut [u64], lo: u32, width: u32) {
    let hi = u64::from(lo) + u64::from(width);
    for (index, limb) in mask.iter_mut().enumerate() {
        let base = index as u64 * 64;
        let from = u64::from(lo).clamp(base, base + 64) - base;
        let to = hi.clamp(base, base + 64) - base;
        *limb = match to - from {
            0 => 0,
            64 => u64::MAX,
            span => ((1u64 << span) - 1) << from,
        };
    }
}

/// Writes all poison into a value's `region` of the arena or of a memory.
fn poison(region: &mut [u64], width: u32) {
    let (bits, poison) = region.split_at_mut(region.len() / 2);
    poisoned(bits, poison, width);
}

fn execute_wide(s: &mut [u64], memories: &[Contents], wide: &Wide) {
    let Wide {
        op,
        dst,
        a,
        b,
        c,
        width,
        a_width,
        b_width,
    } = *wide;
    let count = words(width);
    let (before, rest) = s.split_at_mut(dst as usize);
    let (target, after) = rest.split_at_mut(2 * count);
    let rest = Rest {
        before,
        after,
        start: dst as usize + 2 * count,
    };
    let (bits, poison) = target.split_at_mut(count);

    match op {
        WideOp::Not => {
            let (x, p) = rest.value(a, width);
            for (index, (bit, poison)) in bits.iter_mut().zip(poison.iter_mut()).enumerate() {
                *bit = !x[index] & !p[index];
                *poison = p[index];
            }
            limbs::normalize(bits, width);
        }
        WideOp::Binary(op) => {
            let ((x, px), (y, py)) = (rest.value(a, a_width), rest.value(b, b_width));
            binary(op, bits, poison, (x, px), (y, py), width, a_width);
        }
        WideOp::Reduce(op) => {
            let (x, p) = rest.value(a, a_width);
            if !limbs::is_zero(p) {
                return poisoned(bits, poison, width);
            }
            let result = match op {
                ReduceOp::And => limbs::is_ones(x, a_width),
                ReduceOp::Or => !limbs::is_zero(x),
                ReduceOp::Xor => x.iter().map(|word| word.count_ones()).sum::<u32>() % 2 == 1,
            };
            bits[0] = u64::from(result);
            poison[0] = 0;
        }
        WideOp::Shift(kind) => {
            let ((x, p), (n, pn)) = (rest.value(a, width), rest.value(b, b_width));
            if !limbs::is_zero(pn) {
                return poisoned(bits, poison, width);
            }
            let amount = limbs::to_u64(n);
            limbs::shift(kind, bits, x, amount, width);
            limbs::shift(kind, poison, p, amount, width);
            for (bit, &poison) in bits.iter_mut().zip(poison.iter()) {
                *bit &= !poison;
            }
        }
        WideOp::Extend { signed } => {
            let (x, p) = rest.value(a, a_width);
            limbs::extend(bits, x, a_width, width, signed);
            limbs::extend(poison, p, a_width, width, signed);
        }
        WideOp::Slice { lo } => {
            let (x, p) = rest.value(a, a_width);
            limbs::slice(bits, x, lo, width);
            limbs::slice(poison, p, lo, width);
        }
        WideOp::Concat => {
            let ((h, ph), (l, pl)) = (rest.value(a, a_width), rest.value(b, b_width));
            limbs::concat(bits, h, l, b_width);
            limbs::concat(poison, ph, pl, b_width);
        }
        WideOp::Repeat => {
            let (x, p) = rest.value(a, a_width);
            limbs::repeat(bits, x, a_width, width);
            limbs::repeat(poison, p, a_width, width);
        }
        WideOp::Reverse => {
            let (x, p) = rest.value(a, width);
            limbs::reverse(bits, x, width);
            limbs::reverse(poison, p, width);
        }
        WideOp::Mux => {
            let (choice, poisoned_select) = rest.value(a, 1);
            if poisoned_select[0] != 0 {
                let ((x, px), (y, py)) = (rest.value(b, width), rest.value(c, width));
                for (index, (bit, poison)) in bits.iter_mut().zip(poison.iter_mut()).enumerate() {
                    *poison = px[index] | py[index] | (x[index] ^ y[index]);
                    *bit = x[index] & !*poison;
                }
                return;
            }
            let (x, p) = rest.value(if choice[0] != 0 { b } else { c }, width);
            bits.copy_from_slice(x);
            poison.copy_from_slice(p);
        }
        WideOp::MemRead { memory, racing } => {
            let contents = &memories[memory as usize];
            let (address, poisoned_address) = rest.value(a, a_width);
            let word = limbs::to_u64(address).filter(|&word| word < contents.depth);
            match word {
                Some(word) if limbs::is_zero(poisoned_address) => {
                    let at = word as usize * contents.stride();
                    let (x, p) = contents.words[at..at + 2 * count].split_at(count);
                    bits.copy_from_slice(x);
                    poison.copy_from_slice(p);
                    if let (Some(domain), Some(race)) = (racing, &contents.race)
                        && race.hits(domain, word)
                    {
                        match race.mask(word) {
                            Some(written) => {
                                for index in 0..count {
                                    poison[index] |= written[index];
                                    bits[index] &= !poison[index];
                                }
                            }
                            None => poisoned(bits, poison, width),
                        }
                    }
                }
                _ => poisoned(bits, poison, width),
            }
        }
    }
}

/// `x op y` into `bits` and `poison`, the result `width` bits wide and the
/// operands `operand_width`.
fn binary(
    op: BinaryOp,
    bits: &mut [u64],
    poison: &mut [u64],
    (x, px): (&[u64], &[u64]),
    (y, py): (&[u64], &[u64]),
    width: u32,
    operand_width: u32,
) {
    let limbs = bits.iter_mut().zip(poison.iter_mut()).enumerate();
    match op {
        BinaryOp::And => {
            for (index, (bit, poison)) in limbs {
                *poison =
                    (px[index] & (y[index] | py[index])) | (py[index] & (x[index] | px[index]));
                *bit = x[index] & y[index];
            }
            return;
        }
        BinaryOp::Or => {
            for (index, (bit, poison)) in limbs {
                *poison = (px[index] & !y[index]) | (py[index] & !x[index]);
                *bit = (x[index] | y[index]) & !*poison;
            }
            return;
        }
        BinaryOp::Xor => {
            for (index, (bit, poison)) in limbs {
                *poison = px[index] | py[index];
                *bit = (x[index] ^ y[index]) & !*poison;
            }
            return;
        }
        _ => {}
    }

    let divides = matches!(
        op,
        BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS
    );
    if !limbs::is_zero(px) || !limbs::is_zero(py) || divides && limbs::is_zero(y) {
        return poisoned(bits, poison, width);
    }
    poison.fill(0);

    let compared = match op {
        BinaryOp::Add => return limbs::add(bits, x, y, width),
        BinaryOp::Sub => return limbs::sub(bits, x, y, width),
        BinaryOp::Mul => return limbs::mul(bits, x, y, width),
        BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS => {
            let (x, y) = (Bits::from_words(width, x), Bits::from_words(width, y));
            let signed = matches!(op, BinaryOp::DivS | BinaryOp::RemS);
            let result = match op {
                BinaryOp::DivU | BinaryOp::DivS => x.div(&y, signed),
                _ => x.rem(&y, signed),
            };
            return bits.copy_from_slice(result.words());
        }
        BinaryOp::Eq => x == y,
        BinaryOp::Ne => x != y,
        BinaryOp::LtU => limbs::lt_unsigned(x, y),
        BinaryOp::LeU => !limbs::lt_unsigned(y, x),
        BinaryOp::LtS => limbs::lt_signed(x, y, operand_width),
        BinaryOp::LeS => !limbs::lt_signed(y, x, operand_width),
        BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => unreachable!("handled above"),
    };
    bits[0] = u64::from(compared);
}

/// The word an address selects in a memory `depth` words deep, or `None`
/// if any of its bits is poison or it is `depth` or more.
/// The bits that `writes`, the write ports of the memory with `contents`,
/// write at an edge of `domains`.
fn written(state: &[u64], contents: &Contents, writes: &[WritePort], domains: &[DomainId]) -> Race {
    let count = words(contents.width);
    let mut race = Race {
        domains: domains.to_vec(),
        everything: false,
        words: Vec::new(),
        masks: Vec::new(),
        count,
    };
    let mut range = vec![0; count];
    for port in writes {
        let enable = &state[port.enable as usize..];
        if enable[0] == 0 && enable[1] == 0 {
            continue;
        }
        let Some(word) = address(state, port.address, port.address_width, contents.depth) else {
            race.everything = true;
            continue;
        };
        set_range(&mut range, port.lo, port.width);
        let at = match race.words.iter().find(|&&(written, _)| written == word) {
            Some(&(_, at)) => at,
            None => {
                let at = race.masks.len();
                race.masks.resize(at + count, 0);
                race.words.push((word, at));
                at
            }
        };
        for (limb, bits) in race.masks[at..at + count].iter_mut().zip(&range) {
            *limb |= bits;
        }
    }
    race
}

fn address(state: &[u64], slot: u32, width: u32, depth: u64) -> Option<u64> {
    let (slot, count) = (slot as usize, words(width));
    if !limbs::is_zero(&state[slot + count..slot + 2 * count]) {
        return None;
    }
    limbs::to_u64(&state[slot..slot + count]).filter(|&word| word < depth)
}

/// Constant `id` of `module` as a value, which is `width` bits wide.
fn defined(module: &Module, id: ConstId, width: u32) -> Value {
    let bits = module.constant(id);
    assert_eq!(bits.width(), width, "constant {id:?}");
    Value::defined(bits.clone())
}

/// Writes `value` at `slot` of `state`.
fn store(state: &mut [u64], slot: u32, value: &Value) {
    place(&mut state[slot as usize..], value);
}

/// Writes `value` at the start of `region`: its bits limbs, then its poison limbs.
fn place(region: &mut [u64], value: &Value) {
    let count = words(value.width());
    region[..count].copy_from_slice(value.bits.words());
    region[count..2 * count].copy_from_slice(value.poison.words());
}

/// The `width`-bit value at `slot` of `state`.
fn read(state: &[u64], slot: u32, width: u32) -> Value {
    let (slot, count) = (slot as usize, words(width));
    Value {
        bits: Bits::from_words(width, &state[slot..slot + count]),
        poison: Bits::from_words(width, &state[slot + count..slot + 2 * count]),
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::*;
    use crate::ir::{Contents, Memory, ModuleKind, Node, Port};
    use crate::lexer::Symbol;
    use crate::sim::tests::value;
    use crate::source::{SourceId, Span};

    /// Widths on both sides of each word boundary.
    const WIDTHS: [u32; 8] = [1, 7, 63, 64, 65, 100, 128, 130];

    const TRIALS: usize = 200;

    /// What the engine computes, over `Value`s and `Bits`.
    mod reference {
        use super::*;

        /// `bits` with the bits under `poison` poisoned, and stored as 0.
        fn masked(bits: Bits, poison: Bits) -> Value {
            Value {
                bits: bits.and(&poison.not()),
                poison,
            }
        }

        /// `compute()`, or all poison if any bit of `operands` is poison.
        fn strict(operands: &[&Value], width: u32, compute: impl FnOnce() -> Bits) -> Value {
            if operands.iter().all(|operand| operand.is_defined()) {
                Value::defined(compute())
            } else {
                Value::poison(width)
            }
        }

        /// A node of `kind` and `width` over the values `get` gives its
        /// operands. `memory` holds the words its memory read reads.
        pub fn evaluate(
            kind: NodeKind,
            width: u32,
            get: &dyn Fn(NodeId) -> Value,
            memory: &[Value],
        ) -> Value {
            match kind {
                NodeKind::Not(operand) => {
                    let operand = get(operand);
                    masked(operand.bits.not(), operand.poison)
                }
                NodeKind::Reduce(op, value) => {
                    let value = get(value);
                    strict(&[&value], 1, || {
                        Bits::from_bool(match op {
                            ReduceOp::And => value.bits.not().is_zero(),
                            ReduceOp::Or => !value.bits.is_zero(),
                            ReduceOp::Xor => value.bits.count_ones() % 2 == 1,
                        })
                    })
                }
                NodeKind::Extend { value, signed } => {
                    let value = get(value);
                    Value {
                        bits: value.bits.extend(width, signed),
                        poison: value.poison.extend(width, signed),
                    }
                }
                NodeKind::Slice { value, lo } => {
                    let value = get(value);
                    Value {
                        bits: value.bits.slice(lo, width),
                        poison: value.poison.slice(lo, width),
                    }
                }
                NodeKind::Shift {
                    kind,
                    value,
                    amount,
                } => {
                    let (value, amount) = (get(value), get(amount));
                    if amount.is_defined() {
                        masked(
                            shift(kind, &value.bits, &amount.bits),
                            shift(kind, &value.poison, &amount.bits),
                        )
                    } else {
                        Value::poison(width)
                    }
                }
                NodeKind::Concat { high, low } => {
                    let (high, low) = (get(high), get(low));
                    Value {
                        bits: Bits::concat(&high.bits, &low.bits),
                        poison: Bits::concat(&high.poison, &low.poison),
                    }
                }
                NodeKind::Repeat(value) => {
                    let value = get(value);
                    let count = width / value.bits.width();
                    Value {
                        bits: value.bits.repeat(count),
                        poison: value.poison.repeat(count),
                    }
                }
                NodeKind::Reverse(value) => {
                    let value = get(value);
                    Value {
                        bits: value.bits.reverse(),
                        poison: value.poison.reverse(),
                    }
                }
                NodeKind::Binary(
                    BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS,
                    _,
                    right,
                ) if get(right).is_defined() && get(right).bits.is_zero() => Value::poison(width),
                NodeKind::Binary(
                    op @ (BinaryOp::And | BinaryOp::Or | BinaryOp::Xor),
                    left,
                    right,
                ) => bitwise(op, &get(left), &get(right)),
                NodeKind::Binary(op, left, right) => {
                    let (left, right) = (get(left), get(right));
                    strict(&[&left, &right], width, || {
                        eval(op, &left.bits, &right.bits)
                    })
                }
                NodeKind::Mux {
                    select,
                    then,
                    otherwise,
                } => {
                    let select = get(select);
                    if !select.is_defined() {
                        let (then, otherwise) = (get(then), get(otherwise));
                        let differ = then.bits.xor(&otherwise.bits);
                        masked(then.bits, then.poison.or(&otherwise.poison).or(&differ))
                    } else if select.bits.bit(0) {
                        get(then)
                    } else {
                        get(otherwise)
                    }
                }
                NodeKind::MemRead { address, .. } => {
                    let address = get(address);
                    let word = address
                        .bits
                        .to_u32()
                        .filter(|&word| address.is_defined() && (word as usize) < memory.len());
                    match word {
                        Some(word) => memory[word as usize].clone(),
                        None => Value::poison(width),
                    }
                }
                _ => unreachable!("a node without an instruction"),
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
                BinaryOp::DivU => left.div(right, false),
                BinaryOp::DivS => left.div(right, true),
                BinaryOp::RemU => left.rem(right, false),
                BinaryOp::RemS => left.rem(right, true),
                BinaryOp::Eq => Bits::from_bool(left == right),
                BinaryOp::Ne => Bits::from_bool(left != right),
                BinaryOp::LtU => Bits::from_bool(left.lt_unsigned(right)),
                BinaryOp::LeU => Bits::from_bool(!right.lt_unsigned(left)),
                BinaryOp::LtS => Bits::from_bool(left.lt_signed(right)),
                BinaryOp::LeS => Bits::from_bool(!right.lt_signed(left)),
            }
        }

        /// `left op right` for a bitwise `op`, bit by bit. A result bit is
        /// poison if an operand bit is, unless the other operand's bit
        /// decides it: a defined 0 for `And`, a defined 1 for `Or`.
        fn bitwise(op: BinaryOp, left: &Value, right: &Value) -> Value {
            let poison = match op {
                BinaryOp::And => {
                    let left_open = left.bits.or(&left.poison);
                    let right_open = right.bits.or(&right.poison);
                    left.poison
                        .and(&right_open)
                        .or(&right.poison.and(&left_open))
                }
                BinaryOp::Or => left
                    .poison
                    .and(&right.bits.not())
                    .or(&right.poison.and(&left.bits.not())),
                _ => left.poison.or(&right.poison),
            };
            masked(eval(op, &left.bits, &right.bits), poison)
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
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        /// Random `width`-bit values, half of them edge values.
        fn bits(&mut self, width: u32) -> Bits {
            match self.next() % 8 {
                0 => Bits::zero(width),
                1 => Bits::from_u64(1, width),
                2 => Bits::zero(width).not(),
                3 => Bits::from_bigint(&(BigInt::from(1) << (width - 1)), width),
                _ => {
                    let words: Vec<u64> = (0..words(width)).map(|_| self.next()).collect();
                    Bits::from_words(width, &words)
                }
            }
        }

        /// A random value, defined half the time. Poison covers every bit,
        /// the sign bit, one random bit or random bits.
        fn value(&mut self, width: u32) -> Value {
            let poison = match self.next() % 8 {
                0 => Bits::zero(width).not(),
                1 => Bits::from_bigint(&(BigInt::from(1) << (width - 1)), width),
                2 => Bits::from_bigint(
                    &(BigInt::from(1) << (self.next() % u64::from(width))),
                    width,
                ),
                3 => self.bits(width).and(&self.bits(width)),
                _ => Bits::zero(width),
            };
            let bits = self.bits(width).and(&poison.not());
            Value { bits, poison }
        }

        /// A `width`-bit shift amount for a `value_width`-bit value: half
        /// the time defined and at most one more than `value_width`.
        fn amount(&mut self, width: u32, value_width: u32) -> Value {
            if self.next().is_multiple_of(2) {
                let amount = self.next() % (u64::from(value_width) + 2);
                Value::defined(Bits::from_u64(amount, width))
            } else {
                self.value(width)
            }
        }
    }

    fn node(kind: NodeKind, width: u32) -> Node {
        Node {
            attributes: Vec::new(),
            kind,
            width,
            span: Span::new(SourceId::new(0), 0, 0),
            name: None,
            generated: false,
            pinned: false,
            domain: None,
            iteration: Vec::new(),
            label: None,
        }
    }

    /// One node of `kind` and `width` over inputs of `widths`, compiled.
    struct Case {
        engine: Engine,
        kind: NodeKind,
        width: u32,
        /// The words of the module's memory, if it has one.
        contents: Vec<Value>,
    }

    impl Case {
        fn new(kind: NodeKind, width: u32, widths: &[u32], memories: Vec<Memory>) -> Self {
            let mut nodes: Vec<Node> = widths
                .iter()
                .enumerate()
                .map(|(port, &width)| node(NodeKind::Input(port), width))
                .collect();
            nodes.push(node(kind, width));
            let contents = memories
                .first()
                .map(|memory| {
                    (0..memory.depth as usize)
                        .map(|word| match memory.init.get(word as u32) {
                            Some(bits) => Value::defined(bits),
                            None => Value::poison(memory.width),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let module = Module {
                attributes: Vec::new(),
                name: Symbol::from("M"),
                declared: Symbol::from("M"),
                written: Symbol::from("M"),
                file: Symbol::from(""),
                kind: ModuleKind::Normal,
                inputs: widths
                    .iter()
                    .map(|&width| Port {
                        attributes: Vec::new(),
                        name: Symbol::from("x"),
                        width,
                        signed: false,
                        domain: DomainId(0),
                        limits: Vec::new(),
                        layout: None,
                    })
                    .collect(),
                outputs: Vec::new(),
                inouts: Vec::new(),
                order: (0..nodes.len() as u32).map(NodeId).collect(),
                nodes,
                constants: Vec::new(),
                memories,
                assertions: Vec::new(),
                instances: Vec::new(),
                summary: Vec::new(),
                needs: Vec::new(),
                sources: Vec::new(),
                driven: Vec::new(),
                inherited: Vec::new(),
                reset_summary: Vec::new(),
            };
            Self {
                engine: Engine::new(&module, &[]),
                kind,
                width,
                contents,
            }
        }

        /// Requires the engine to compute what the reference does from `values`.
        fn check(&mut self, values: &[Value]) {
            for (index, value) in values.iter().enumerate() {
                self.engine.poke(NodeId(index as u32), value);
            }
            self.engine.run();
            let result = self.engine.value(NodeId(values.len() as u32));
            let get = |id: NodeId| values[id.0 as usize].clone();
            let expected = reference::evaluate(self.kind, self.width, &get, &self.contents);
            assert_eq!(
                result, expected,
                "{:?} into {} bits, from {values:?}",
                self.kind, self.width
            );
        }
    }

    const A: NodeId = NodeId(0);
    const B: NodeId = NodeId(1);
    const C: NodeId = NodeId(2);

    #[test]
    fn binary_operations_match_the_reference() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let ops = [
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
        for width in WIDTHS {
            for op in ops {
                let compares = matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::LtU
                        | BinaryOp::LeU
                        | BinaryOp::LtS
                        | BinaryOp::LeS
                );
                let result = if compares { 1 } else { width };
                let mut case = Case::new(
                    NodeKind::Binary(op, A, B),
                    result,
                    &[width, width],
                    Vec::new(),
                );
                for _ in 0..TRIALS {
                    case.check(&[rng.value(width), rng.value(width)]);
                }
            }
        }
    }

    #[test]
    fn unary_operations_match_the_reference() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for width in WIDTHS {
            let kinds = [
                (NodeKind::Not(A), width),
                (NodeKind::Reverse(A), width),
                (NodeKind::Reduce(ReduceOp::And, A), 1),
                (NodeKind::Reduce(ReduceOp::Or, A), 1),
                (NodeKind::Reduce(ReduceOp::Xor, A), 1),
            ];
            for (kind, result) in kinds {
                let mut case = Case::new(kind, result, &[width], Vec::new());
                for _ in 0..TRIALS {
                    case.check(&[rng.value(width)]);
                }
            }
        }
    }

    #[test]
    fn shifts_match_the_reference() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let kinds = [
            ShiftKind::Left,
            ShiftKind::RightLogical,
            ShiftKind::RightArithmetic,
        ];
        for width in WIDTHS {
            for amount_width in [1, 3, 8, 64, 65, 70] {
                for kind in kinds {
                    let shift = NodeKind::Shift {
                        kind,
                        value: A,
                        amount: B,
                    };
                    let mut case = Case::new(shift, width, &[width, amount_width], Vec::new());
                    for _ in 0..TRIALS {
                        case.check(&[rng.value(width), rng.amount(amount_width, width)]);
                    }
                }
            }
        }
    }

    #[test]
    fn extensions_slices_and_concatenations_match_the_reference() {
        let mut rng = Rng(0x94D0_49BB_1331_11EB);
        for from in WIDTHS {
            for to in WIDTHS {
                if to >= from {
                    for signed in [false, true] {
                        let extend = NodeKind::Extend { value: A, signed };
                        let mut case = Case::new(extend, to, &[from], Vec::new());
                        for _ in 0..TRIALS {
                            case.check(&[rng.value(from)]);
                        }
                    }
                } else {
                    let room = from - to;
                    for lo in [0, 1, room / 2, room] {
                        let mut case =
                            Case::new(NodeKind::Slice { value: A, lo }, to, &[from], Vec::new());
                        for _ in 0..TRIALS {
                            case.check(&[rng.value(from)]);
                        }
                    }
                }

                let concat = NodeKind::Concat { high: A, low: B };
                let mut case = Case::new(concat, from + to, &[from, to], Vec::new());
                for _ in 0..TRIALS {
                    case.check(&[rng.value(from), rng.value(to)]);
                }
            }
        }
    }

    #[test]
    fn muxes_and_reads_match_the_reference() {
        let mut rng = Rng(0xBF58_476D_1CE4_E5B9);
        for width in WIDTHS {
            let mux = NodeKind::Mux {
                select: A,
                then: B,
                otherwise: C,
            };
            let mut case = Case::new(mux, width, &[1, width, width], Vec::new());
            for _ in 0..TRIALS {
                case.check(&[rng.value(1), rng.value(width), rng.value(width)]);
            }

            // Five words, two of them without contents, behind a 3-bit address.
            let memory = Memory {
                attributes: Vec::new(),
                name: Symbol::from("m"),
                domain: DomainId(0),
                width,
                depth: 5,
                init: Contents::from_words(
                    width,
                    &(0..3).map(|_| rng.bits(width)).collect::<Vec<_>>(),
                ),
                writes: Vec::new(),
                pinned: false,
                traced: false,
                span: Span::new(SourceId::new(0), 0, 0),
                iteration: Vec::new(),
            };
            let read = NodeKind::MemRead {
                memory: crate::ir::MemoryId(0),
                address: A,
                kind: ReadKind::Async,
            };
            let mut case = Case::new(read, width, &[3], vec![memory]);
            for _ in 0..TRIALS {
                case.check(&[rng.value(3)]);
            }
        }
    }

    #[test]
    fn repeats_match_the_reference() {
        let mut rng = Rng(0xD6E8_FEB8_6659_FD93);
        for from in WIDTHS {
            for count in [2, 3, 5, 64] {
                let mut case = Case::new(NodeKind::Repeat(A), from * count, &[from], Vec::new());
                for _ in 0..TRIALS {
                    case.check(&[rng.value(from)]);
                }
            }
        }
    }

    #[test]
    fn a_repeat_copies_poison_with_each_bit() {
        let mut case = Case::new(NodeKind::Repeat(A), 12, &[4], Vec::new());
        case.engine.poke(A, &value(0b1001, 0b0100, 4));
        case.engine.run();
        assert_eq!(
            case.engine.value(B),
            value(0b1001_1001_1001, 0b0100_0100_0100, 12)
        );
    }

    #[test]
    fn sign_extension_copies_the_sign_bits_poison() {
        let extend = |signed| {
            let mut case = Case::new(NodeKind::Extend { value: A, signed }, 8, &[4], Vec::new());
            move |bits, poison| {
                case.engine.poke(A, &value(bits, poison, 4));
                case.engine.run();
                case.engine.value(B)
            }
        };
        let (mut signed, mut unsigned) = (extend(true), extend(false));
        assert_eq!(signed(0b1000, 0b0001), value(0b1111_1000, 0b0000_0001, 8));
        assert_eq!(signed(0b0001, 0b1000), value(0b0000_0001, 0b1111_1000, 8));
        assert_eq!(unsigned(0b0001, 0b1000), value(0b0000_0001, 0b0000_1000, 8));
    }

    #[test]
    fn wires_and_same_size_extensions_share_a_slot() {
        let case = Case::new(
            NodeKind::Extend {
                value: A,
                signed: false,
            },
            64,
            &[8],
            Vec::new(),
        );
        assert_eq!(case.engine.slots[0], case.engine.slots[1]);
        assert!(case.engine.program.is_empty());

        let case = Case::new(
            NodeKind::Extend {
                value: A,
                signed: false,
            },
            65,
            &[8],
            Vec::new(),
        );
        assert_ne!(case.engine.slots[0], case.engine.slots[1]);
        assert_eq!(case.engine.program.len(), 1);
    }
}
