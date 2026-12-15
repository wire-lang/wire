//! The transition system of a flattened design with one domain. Each node
//! has the value the hardware could have, and the poison mask the
//! simulator would give it.

use std::collections::HashMap;

use crate::bits::Bits;
use crate::ir::{
    AssertionKind, BinaryOp, Contents, Design, DomainId, Init, Limit, Module, NodeId, NodeKind,
    ReadDuringWrite, ReadKind, ReduceOp, ResetKind, ResetPolarity, ShiftKind,
};
use crate::sim::AssertionPoison;

use super::eval::Replay;
use super::system::{Binary, Sort, System, TermId, Unary};

/// A check the simulator makes before an edge, which can fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// A poisoned enable of a write port.
    WriteEnable { memory: usize, port: usize },
    /// A poisoned address of an enabled write port.
    WriteAddress { memory: usize, port: usize },
    /// Poison that decides whether the `assert` or `assume` of this index fails.
    Poisoned(usize, AssertionPoison),
    /// The `assert` of this index.
    Assert(usize),
}

pub struct Model {
    pub system: System,
    /// The input of each top-level input port.
    pub ports: Vec<TermId>,
    /// The input that holds 1 while the domain's reset is asserted, if it
    /// has one and the design doesn't drive it.
    pub reset: Option<TermId>,
    /// Each node's value, by flattened node id. A node that passes on bits
    /// of a `Poison` node has none, since each reader chooses its own.
    pub values: Vec<Option<TermId>>,
    /// Each node's poison mask, by flattened node id.
    #[cfg_attr(not(test), allow(dead_code))]
    pub masks: Vec<TermId>,
    /// The array state of each memory's words, by flattened memory id.
    pub words: Vec<TermId>,
    /// The overlay of each memory with contents for its first words only.
    pub overlays: Vec<Option<Overlay>>,
    /// Each failure, in the order the simulator checks them, with the term
    /// that holds when it happens.
    pub failures: Vec<(Failure, TermId)>,
    /// Each `cover`, by assertion index, with the term that holds when it is hit.
    pub covers: Vec<(usize, TermId)>,
}

impl Model {
    /// The bad-state property that holds when anything fails.
    pub const SAFETY: usize = 0;

    /// The bad-state property of entry `index` of `covers`.
    pub fn cover_property(index: usize) -> usize {
        1 + index
    }

    /// Word `index` of memory `memory` at the replay's step.
    pub fn word<'r>(&self, replay: &'r Replay, memory: usize, index: u64) -> &'r Bits {
        if let Some(overlay) = self.overlays[memory] {
            let given = index < u64::from(overlay.given);
            if given && !replay.word(overlay.touched, index).bit(0) {
                return replay.word(overlay.contents, index);
            }
        }
        replay.word(self.words[memory], index)
    }
}

/// The model of `module`, the flattened `design`, whose registers, memories
/// and assertions are all in `domain`.
pub fn build(design: &Design, module: &Module, domain: DomainId) -> Model {
    let mut builder = Builder::new(design, module, domain);
    builder.inputs();
    builder.state();
    for &node in &module.order {
        builder.node(node);
    }
    builder.registers();
    for memory in 0..module.memories.len() {
        builder.memory(memory);
    }
    builder.properties();
    builder.reset_schedule(design.reset_cycles);
    Model {
        system: builder.system,
        ports: builder.ports,
        reset: builder.reset,
        values: builder.values,
        masks: builder.masks,
        words: builder.memories.iter().map(|memory| memory.words).collect(),
        overlays: builder
            .memories
            .iter()
            .map(|memory| memory.overlay)
            .collect(),
        failures: builder.failures,
        covers: builder.covers,
    }
}

/// A reset as the model sees it: whether the hardware sees it asserted,
/// and whether the simulator sees it poison.
#[derive(Clone, Copy)]
struct Reset {
    asserted: TermId,
    poisoned: TermId,
}

/// The array states of a memory: its words and their poison masks.
#[derive(Clone, Copy)]
struct MemoryState {
    words: TermId,
    masks: TermId,
    overlay: Option<Overlay>,
}

/// The contents of a memory that has them for its first words only. Until
/// something writes one of those words, a read sees it here instead of in
/// the memory's arrays.
#[derive(Debug, Clone, Copy)]
pub struct Overlay {
    /// An array that holds the contents, a constant.
    pub contents: TermId,
    /// How many words have contents.
    pub given: u32,
    /// The state of the array of flags that holds whether each word has been
    /// written.
    pub touched: TermId,
    /// The one-bit state that holds once a write has poisoned every word.
    pub poisoned: TermId,
}

/// Where an address points in a memory's arrays.
#[derive(Clone, Copy)]
struct Location {
    /// The address at the arrays' index width.
    index: TermId,
    /// Whether the address is a word's.
    inside: TermId,
}

struct Builder<'m> {
    design: &'m Design,
    module: &'m Module,
    domain: DomainId,
    system: System,
    ports: Vec<TermId>,
    reset: Option<TermId>,
    /// The level of each reset that is read and belongs to another domain.
    other_resets: HashMap<DomainId, TermId>,
    values: Vec<Option<TermId>>,
    masks: Vec<TermId>,
    /// The value and mask states of each register and sync read, by node id.
    registers: Vec<Option<(TermId, TermId)>>,
    memories: Vec<MemoryState>,
    /// The array states that hold one value in every word, by sort and value.
    constant_arrays: HashMap<(Sort, TermId), TermId>,
    /// The current reader's choice for each `Poison` node it reads.
    chosen: HashMap<NodeId, TermId>,
    failures: Vec<(Failure, TermId)>,
    covers: Vec<(usize, TermId)>,
}

impl<'m> Builder<'m> {
    fn new(design: &'m Design, module: &'m Module, domain: DomainId) -> Self {
        let count = module.nodes.len();
        let mut system = System::default();
        let placeholder = system.bool(false);
        Self {
            design,
            module,
            domain,
            system,
            ports: Vec::new(),
            reset: None,
            other_resets: HashMap::new(),
            values: vec![None; count],
            masks: vec![placeholder; count],
            registers: vec![None; count],
            memories: Vec::new(),
            constant_arrays: HashMap::new(),
            chosen: HashMap::new(),
            failures: Vec::new(),
            covers: Vec::new(),
        }
    }

    /// The top module's inputs, each limited to the values of its type, and the reset.
    fn inputs(&mut self) {
        for port in &self.module.inputs {
            let name = format!("port.{}", port.name);
            let input = self.system.input(Sort::Bits(port.width), Some(name));
            for limit in &port.limits {
                let holds = self.holds(limit, input);
                self.system.constraints.push(holds);
            }
            self.ports.push(input);
        }
        if let Some(reset) = &self.design.domain(self.domain).reset
            && self.module.driver(self.domain).is_none()
        {
            let name = format!("reset.{}", reset.name);
            self.reset = Some(self.system.input(Sort::Bits(1), Some(name)));
        }
    }

    /// Whether `value` keeps `limit`.
    fn holds(&mut self, limit: &Limit, value: TermId) -> TermId {
        match limit {
            Limit::Index { lo, width, bound } => {
                let s = &mut self.system;
                let part = s.slice(value, *lo, *width);
                let part = s.extend(part, width + 1, false);
                let bound = s.constant(Bits::from_u64(u64::from(*bound), width + 1));
                s.binary(Binary::Ult, part, bound)
            }
            Limit::Enum {
                lo,
                width,
                variants,
            } => {
                let tag = self.system.slice(value, *lo, *width);
                let mut cases = Vec::new();
                for (variant, limits) in variants {
                    let expected = self.system.constant(variant.clone());
                    let mut all = vec![self.system.eq(tag, expected)];
                    for limit in limits {
                        all.push(self.holds(limit, value));
                    }
                    cases.push(self.system.all_of(&all));
                }
                self.system.any_of(&cases)
            }
        }
    }

    /// An array state of `sort` that holds `value` in every word.
    fn constant_array(&mut self, sort: Sort, value: TermId) -> TermId {
        if let Some(&array) = self.constant_arrays.get(&(sort, value)) {
            return array;
        }
        let array = self.system.state(sort, None);
        self.system.set_init(array, value);
        self.system.set_next(array, array);
        self.constant_arrays.insert((sort, value), array);
        array
    }

    /// The states of registers, sync reads and memories, and the power-on
    /// contents of memories.
    fn state(&mut self) {
        for (index, node) in self.module.nodes.iter().enumerate() {
            let stateful = matches!(
                node.kind,
                NodeKind::Reg { .. }
                    | NodeKind::MemRead {
                        kind: ReadKind::Sync(_),
                        ..
                    }
            );
            if stateful {
                let value = self.system.state(Sort::Bits(node.width), None);
                let mask = self.system.state(Sort::Bits(node.width), None);
                self.registers[index] = Some((value, mask));
            }
        }

        for memory in &self.module.memories {
            let index = memory.address_width();
            let element = memory.width;
            let sort = Sort::Array { index, element };
            let words = self.system.state(sort, None);
            let masks = self.system.state(sort, None);
            let (zero, ones) = (self.system.zero(element), self.system.ones(element));
            let mut overlay = None;
            if memory.init.is_empty() {
                self.system.set_init(masks, ones);
            } else if memory.init.len() == memory.depth {
                // Every word has contents: an array of the most common word,
                // with the words that differ from it written over it. A
                // model checker's cost grows with the number of writes.
                let common = most_common(&memory.init);
                let fill = self.system.constant(common.clone());
                let contents = match memory.init.iter().all(|word| word == common) {
                    true => fill,
                    false => {
                        let base = self.constant_array(sort, fill);
                        self.write_words(base, &memory.init, &common)
                    }
                };
                self.system.set_init(words, contents);
                self.system.set_init(masks, zero);
            } else {
                // Only the first words have contents. The arrays start as
                // those of a memory without contents, and a read sees a word
                // of the contents instead until something writes it, so the
                // number of writes does not grow with the contents.
                self.system.set_init(masks, ones);
                let common = most_common(&memory.init);
                let fill = self.system.constant(common.clone());
                let base = self.constant_array(sort, fill);
                let contents = self.write_words(base, &memory.init, &common);
                let flags = Sort::Array { index, element: 1 };
                let touched = self.system.state(flags, None);
                let no = self.system.bool(false);
                self.system.set_init(touched, no);
                let poisoned = self.system.state(Sort::Bits(1), None);
                self.system.set_init(poisoned, no);
                overlay = Some(Overlay {
                    contents,
                    given: memory.init.len(),
                    touched,
                    poisoned,
                });
            }
            self.memories.push(MemoryState {
                words,
                masks,
                overlay,
            });
        }
    }

    /// `array` with each word of `contents` that is not `skip` written at
    /// its address.
    fn write_words(&mut self, mut array: TermId, contents: &Contents, skip: &Bits) -> TermId {
        let Sort::Array { index, .. } = self.system.sort(array) else {
            unreachable!("words are written to an array");
        };
        for (address, word) in contents.iter().enumerate() {
            if word != *skip {
                let s = &mut self.system;
                let address = s.constant(Bits::from_u64(address as u64, index));
                let word = s.constant(word);
                array = s.write(array, address, word);
            }
        }
        array
    }

    /// The word and mask a read of memory `memory` sees at `index`, from the
    /// arrays `words` and `masks` and, with an overlay, its flags `touched`.
    /// A word of the contents that nothing has written comes from the overlay.
    fn stored(
        &mut self,
        memory: usize,
        (words, masks, touched): (TermId, TermId, Option<TermId>),
        index: TermId,
    ) -> (TermId, TermId) {
        let s = &mut self.system;
        let (word, mask) = (s.read(words, index), s.read(masks, index));
        let (Some(overlay), Some(touched)) = (self.memories[memory].overlay, touched) else {
            return (word, mask);
        };
        let Sort::Array { index: width, .. } = s.sort(words) else {
            unreachable!("a memory is an array");
        };
        let given = s.constant(Bits::from_u64(u64::from(overlay.given), width));
        let inside = s.binary(Binary::Ult, index, given);
        let written = s.read(touched, index);
        let unwritten = s.not(written);
        let fresh = s.and(inside, unwritten);
        let content = s.read(overlay.contents, index);
        let element = s.width(word);
        let (zero, ones) = (s.zero(element), s.ones(element));
        let content_mask = s.ite(overlay.poisoned, ones, zero);
        (
            s.ite(fresh, content, word),
            s.ite(fresh, content_mask, mask),
        )
    }

    /// Starts a reader: a node, register, memory port or property. Each
    /// reader makes its own choice for each `Poison` node it reads.
    fn reader(&mut self) {
        self.chosen.clear();
    }

    /// The value of `node` as the current reader sees it.
    fn read(&mut self, node: NodeId) -> TermId {
        match self.values[node.0 as usize] {
            Some(value) => value,
            None => self.pass(node),
        }
    }

    /// The low bit of `node` as the current reader sees it.
    fn flag(&mut self, node: NodeId) -> TermId {
        let value = self.read(node);
        self.system.slice(value, 0, 1)
    }

    /// `node`, which passes on bits of `Poison` nodes, with the current
    /// reader's choice for each of them.
    fn pass(&mut self, node: NodeId) -> TermId {
        let definition = self.module.node(node);
        let width = definition.width;
        match definition.kind {
            NodeKind::Poison => {
                if let Some(&chosen) = self.chosen.get(&node) {
                    return chosen;
                }
                let chosen = self.system.input(Sort::Bits(width), None);
                self.chosen.insert(node, chosen);
                chosen
            }
            NodeKind::Wire { driver } => self.read(driver),
            NodeKind::Slice { value, lo } => {
                let value = self.read(value);
                self.system.slice(value, lo, width)
            }
            NodeKind::Concat { high, low } => {
                let (high, low) = (self.read(high), self.read(low));
                self.system.concat(high, low)
            }
            NodeKind::Repeat(value) => {
                let value = self.read(value);
                self.repeat(value, width)
            }
            NodeKind::Reverse(value) => {
                let value = self.read(value);
                self.reverse(value)
            }
            NodeKind::Extend { value, signed } => {
                let value = self.read(value);
                self.system.extend(value, width, signed)
            }
            kind => unreachable!("{kind:?} is read before it is built"),
        }
    }

    /// Whether `node` passes on bits of a `Poison` node.
    fn passes(&self, node: NodeId) -> bool {
        self.values[node.0 as usize].is_none()
    }

    fn mask(&self, node: NodeId) -> TermId {
        self.masks[node.0 as usize]
    }

    /// The bits of `value` in the opposite order.
    fn reverse(&mut self, value: TermId) -> TermId {
        let s = &mut self.system;
        let width = s.width(value);
        let mut reversed = s.slice(value, width - 1, 1);
        for bit in (0..width - 1).rev() {
            let next = s.slice(value, bit, 1);
            reversed = s.concat(next, reversed);
        }
        reversed
    }

    /// `value`, as many times as fill `width` bits, in a number of
    /// concatenations that grows with the logarithm of the count.
    fn repeat(&mut self, value: TermId, width: u32) -> TermId {
        let s = &mut self.system;
        let mut remaining = width / s.width(value);
        let mut power = value;
        let mut repeated = None;
        loop {
            if remaining & 1 == 1 {
                repeated = Some(match repeated {
                    Some(low) => s.concat(power, low),
                    None => power,
                });
            }
            remaining >>= 1;
            if remaining == 0 {
                break;
            }
            power = s.concat(power, power);
        }
        repeated.expect("a repeat holds its operand at least once")
    }

    /// The value and mask of `node`, from its operands'.
    fn node(&mut self, node: NodeId) {
        self.reader();
        let index = node.0 as usize;
        let definition = self.module.node(node);
        let (width, kind) = (definition.width, definition.kind);

        let passes = match kind {
            NodeKind::Poison => true,
            NodeKind::Wire { .. }
            | NodeKind::Slice { .. }
            | NodeKind::Concat { .. }
            | NodeKind::Repeat(_)
            | NodeKind::Extend { .. }
            | NodeKind::Reverse(_) => kind.operands().any(|operand| self.passes(operand)),
            _ => false,
        };

        let mask = match kind {
            NodeKind::Input(_) | NodeKind::Const(_) => self.system.zero(width),
            NodeKind::Poison => self.system.ones(width),
            NodeKind::Not(operand) | NodeKind::Wire { driver: operand } => self.mask(operand),
            NodeKind::Reduce(_, operand) => {
                let mask = self.mask(operand);
                self.system.any(mask)
            }
            NodeKind::Slice { value, lo } => {
                let mask = self.mask(value);
                self.system.slice(mask, lo, width)
            }
            NodeKind::Concat { high, low } => {
                let (high, low) = (self.mask(high), self.mask(low));
                self.system.concat(high, low)
            }
            NodeKind::Repeat(operand) => {
                let mask = self.mask(operand);
                self.repeat(mask, width)
            }
            NodeKind::Reverse(operand) => {
                let mask = self.mask(operand);
                self.reverse(mask)
            }
            NodeKind::Extend { value, signed } => {
                let mask = self.mask(value);
                self.system.extend(mask, width, signed)
            }
            // Computed with the value.
            _ => self.system.zero(width),
        };
        self.masks[index] = mask;
        if passes {
            return;
        }

        let (value, mask) = match kind {
            NodeKind::Input(port) => (self.ports[port], mask),
            NodeKind::Reset(domain) => (self.reset_level(domain), mask),
            NodeKind::Const(constant) => {
                let bits = self.module.constant(constant).clone();
                (self.system.constant(bits), mask)
            }
            NodeKind::Not(operand) => {
                let value = self.read(operand);
                (self.system.not(value), mask)
            }
            NodeKind::Reduce(op, operand) => {
                let value = self.read(operand);
                let op = match op {
                    ReduceOp::And => Unary::RedAnd,
                    ReduceOp::Or => Unary::RedOr,
                    ReduceOp::Xor => Unary::RedXor,
                };
                (self.system.unary(op, value), mask)
            }
            NodeKind::Binary(op, left, right) => self.binary(op, left, right, width),
            NodeKind::Shift {
                kind,
                value,
                amount,
            } => {
                let (bits, by) = (self.read(value), self.read(amount));
                let shifted = self.shift(kind, bits, by);
                let moved = self.mask(value);
                let moved = self.shift(kind, moved, by);
                let amount_mask = self.mask(amount);
                let s = &mut self.system;
                let unknown = s.any(amount_mask);
                let ones = s.ones(width);
                (shifted, s.ite(unknown, ones, moved))
            }
            NodeKind::Slice { value, lo } => {
                let value = self.read(value);
                (self.system.slice(value, lo, width), mask)
            }
            NodeKind::Concat { high, low } => {
                let (high, low) = (self.read(high), self.read(low));
                (self.system.concat(high, low), mask)
            }
            NodeKind::Repeat(operand) => {
                let value = self.read(operand);
                (self.repeat(value, width), mask)
            }
            NodeKind::Reverse(operand) => {
                let value = self.read(operand);
                (self.reverse(value), mask)
            }
            NodeKind::Extend { value, signed } => {
                let value = self.read(value);
                (self.system.extend(value, width, signed), mask)
            }
            NodeKind::Wire { driver } => (self.read(driver), mask),
            NodeKind::Mux {
                select,
                then,
                otherwise,
            } => {
                let select_value = self.read(select);
                let (yes, no) = (self.read(then), self.read(otherwise));
                let (yes_mask, no_mask, select_mask) =
                    (self.mask(then), self.mask(otherwise), self.mask(select));
                let s = &mut self.system;
                let condition = s.any(select_value);
                let value = s.ite(condition, yes, no);
                let chosen = s.ite(condition, yes_mask, no_mask);
                // With a poisoned select, a bit is poison unless both operands
                // have the same defined bit.
                let unknown = s.any(select_mask);
                let differ = s.binary(Binary::Xor, yes, no);
                let either = s.or(yes_mask, no_mask);
                let merged = s.or(either, differ);
                (value, s.ite(unknown, merged, chosen))
            }
            NodeKind::Reg {
                init: Some(init),
                reset,
                ..
            } => {
                let (value, mask) = self.registers[index].expect("every register has a state");
                let reset = match reset {
                    Some(own) => Some(self.own_reset(own)),
                    None => self.async_reset(),
                };
                match reset {
                    Some(reset) => {
                        let init = self.module.constant(init).clone();
                        let init = self.system.constant(init);
                        self.reset_to(reset, (init, value, mask))
                    }
                    None => (value, mask),
                }
            }
            NodeKind::Reg { .. } => self.registers[index].expect("every register has a state"),
            NodeKind::MemRead {
                memory,
                address,
                kind: ReadKind::Async,
            } => {
                let memory_index = memory.0 as usize;
                let MemoryState {
                    words,
                    masks,
                    overlay,
                } = self.memories[memory_index];
                let depth = self.module.memory(memory).depth;
                let address_value = self.read(address);
                let address_mask = self.mask(address);
                let at = self.locate(address_value, depth, words);
                let touched = overlay.map(|overlay| overlay.touched);
                let (word, word_mask) =
                    self.stored(memory_index, (words, masks, touched), at.index);
                let value = self.chosen_outside(word, at);
                let s = &mut self.system;
                let unknown = s.any(address_mask);
                let outside = s.not(at.inside);
                let poisoned = s.or(unknown, outside);
                let ones = s.ones(width);
                (value, s.ite(poisoned, ones, word_mask))
            }
            NodeKind::MemRead {
                kind: ReadKind::Sync(_),
                ..
            } => self.registers[index].expect("every sync read has a state"),
            NodeKind::Poison => unreachable!("a `Poison` node passes its bits on"),
            NodeKind::InstanceOutput { .. } => {
                unreachable!("a flattened design has no instance outputs")
            }
        };
        self.values[index] = Some(value);
        self.masks[index] = mask;
    }

    /// The value and mask of a `Binary` node.
    fn binary(
        &mut self,
        op: BinaryOp,
        left: NodeId,
        right: NodeId,
        width: u32,
    ) -> (TermId, TermId) {
        let (a, b) = (self.read(left), self.read(right));
        let (a_mask, b_mask) = (self.mask(left), self.mask(right));
        let s = &mut self.system;
        match op {
            BinaryOp::And => {
                // A bit is poison unless the other operand's bit is a defined 0.
                let a_open = s.or(a, a_mask);
                let b_open = s.or(b, b_mask);
                let from_a = s.and(a_mask, b_open);
                let from_b = s.and(b_mask, a_open);
                (s.and(a, b), s.or(from_a, from_b))
            }
            BinaryOp::Or => {
                // A bit is poison unless the other operand's bit is a defined 1.
                let (not_a, not_b) = (s.not(a), s.not(b));
                let a_open = s.or(not_a, a_mask);
                let b_open = s.or(not_b, b_mask);
                let from_a = s.and(a_mask, b_open);
                let from_b = s.and(b_mask, a_open);
                (s.or(a, b), s.or(from_a, from_b))
            }
            BinaryOp::Xor => (s.binary(Binary::Xor, a, b), s.or(a_mask, b_mask)),
            _ => {
                let any_a = s.any(a_mask);
                let any_b = s.any(b_mask);
                let poisoned = s.or(any_a, any_b);
                let operator = match op {
                    BinaryOp::Add => Binary::Add,
                    BinaryOp::Sub => Binary::Sub,
                    BinaryOp::Mul => Binary::Mul,
                    BinaryOp::DivU => Binary::Udiv,
                    BinaryOp::DivS => Binary::Sdiv,
                    BinaryOp::RemU => Binary::Urem,
                    BinaryOp::RemS => Binary::Srem,
                    BinaryOp::Eq => Binary::Eq,
                    BinaryOp::Ne => Binary::Neq,
                    BinaryOp::LtU => Binary::Ult,
                    BinaryOp::LeU => Binary::Ulte,
                    BinaryOp::LtS => Binary::Slt,
                    BinaryOp::LeS => Binary::Slte,
                    BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => unreachable!("bitwise"),
                };
                let result = s.binary(operator, a, b);
                let divides = matches!(
                    op,
                    BinaryOp::DivU | BinaryOp::DivS | BinaryOp::RemU | BinaryOp::RemS
                );
                if !divides {
                    return (result, s.replicate(poisoned, width));
                }
                // A zero divisor gives any value, and poison.
                let zero = s.zero(width);
                let by_zero = s.eq(b, zero);
                let chosen = s.input(Sort::Bits(width), None);
                let value = s.ite(by_zero, chosen, result);
                let poisoned = s.or(poisoned, by_zero);
                (value, s.replicate(poisoned, width))
            }
        }
    }

    /// `value` shifted by `amount`, of any width. An amount of at least the
    /// width shifts every bit out.
    fn shift(&mut self, kind: ShiftKind, value: TermId, amount: TermId) -> TermId {
        let s = &mut self.system;
        let (width, amount_width) = (s.width(value), s.width(amount));
        let op = match kind {
            ShiftKind::Left => Binary::Sll,
            ShiftKind::RightLogical => Binary::Srl,
            ShiftKind::RightArithmetic => Binary::Sra,
        };
        if amount_width <= width {
            let amount = s.extend(amount, width, false);
            return s.binary(op, value, amount);
        }
        let limit = s.constant(Bits::from_u64(u64::from(width), amount_width));
        let out = s.binary(Binary::Ulte, limit, amount);
        let low = s.slice(amount, 0, width);
        let shifted = s.binary(op, value, low);
        let emptied = match kind {
            ShiftKind::RightArithmetic => {
                let sign = s.slice(value, width - 1, 1);
                s.replicate(sign, width)
            }
            ShiftKind::Left | ShiftKind::RightLogical => s.zero(width),
        };
        s.ite(out, emptied, shifted)
    }

    /// Where `address` points in `array`, the words of a memory `depth` words deep.
    fn locate(&mut self, address: TermId, depth: u32, array: TermId) -> Location {
        let s = &mut self.system;
        let Sort::Array {
            index: index_width, ..
        } = s.sort(array)
        else {
            unreachable!("a memory is an array");
        };
        let width = s.width(address);
        let inside = match width <= 32 && u64::from(depth) >= 1 << width {
            true => s.bool(true),
            false => {
                let depth = s.constant(Bits::from_u64(u64::from(depth), width));
                s.binary(Binary::Ult, address, depth)
            }
        };
        let index = match width >= index_width {
            true => s.slice(address, 0, index_width),
            false => s.extend(address, index_width, false),
        };
        Location { index, inside }
    }

    /// `word`, read at `at`. Past the last word, the value is chosen.
    fn chosen_outside(&mut self, word: TermId, at: Location) -> TermId {
        let s = &mut self.system;
        if at.inside == s.bool(true) {
            return word;
        }
        let chosen = s.input(Sort::Bits(s.width(word)), None);
        s.ite(at.inside, word, chosen)
    }

    /// The level of the reset of `domain`, which the design doesn't drive.
    /// The reset of a domain the design doesn't use takes any level.
    fn reset_level(&mut self, domain: DomainId) -> TermId {
        if domain != self.domain {
            if let Some(&level) = self.other_resets.get(&domain) {
                return level;
            }
            let level = self.system.input(Sort::Bits(1), None);
            self.other_resets.insert(domain, level);
            return level;
        }
        let asserted = self
            .reset
            .expect("a reset the design doesn't drive is an input");
        let reset = self.design.domain(domain).reset.as_ref();
        match reset.map(|reset| reset.polarity) {
            Some(ResetPolarity::Low) => self.system.not(asserted),
            _ => asserted,
        }
    }

    /// The domain's reset, if it has one and it is async: see `domain_reset`.
    fn async_reset(&mut self) -> Option<Reset> {
        let reset = self.design.domain(self.domain).reset.as_ref()?;
        match reset.kind {
            ResetKind::Async => self.domain_reset(),
            ResetKind::Sync => None,
        }
    }

    /// Whether the domain's reset is asserted, as the hardware sees it, and
    /// whether it is poison, if the domain has a reset. A reset the design
    /// drives is read from its driver by the current reader.
    fn domain_reset(&mut self) -> Option<Reset> {
        let reset = self.design.domain(self.domain).reset.as_ref()?;
        match self.module.driver(self.domain) {
            Some(driver) => {
                let level = self.flag(driver);
                let mask = self.mask(driver);
                let s = &mut self.system;
                let asserted = match reset.polarity {
                    ResetPolarity::High => level,
                    ResetPolarity::Low => s.not(level),
                };
                let poisoned = s.any(mask);
                Some(Reset { asserted, poisoned })
            }
            None => {
                let asserted = self
                    .reset
                    .expect("a reset the design doesn't drive is an input");
                let poisoned = self.system.bool(false);
                Some(Reset { asserted, poisoned })
            }
        }
    }

    /// The register's own reset `node`, as the current reader sees it.
    fn own_reset(&mut self, node: NodeId) -> Reset {
        let asserted = self.flag(node);
        let mask = self.mask(node);
        let poisoned = self.system.any(mask);
        Reset { asserted, poisoned }
    }

    /// A register's `value` and `mask` where `reset` loads it with `init`:
    /// `init` while it is asserted, and all poison while it is poison.
    fn reset_to(
        &mut self,
        reset: Reset,
        (init, value, mask): (TermId, TermId, TermId),
    ) -> (TermId, TermId) {
        let s = &mut self.system;
        let width = s.width(value);
        let (zero, ones) = (s.zero(width), s.ones(width));
        let value = s.ite(reset.asserted, init, value);
        let mask = s.ite(reset.asserted, zero, mask);
        (value, s.ite(reset.poisoned, ones, mask))
    }

    /// The power-on and next values of every register.
    fn registers(&mut self) {
        let init_defined = self.design.domain(self.domain).init == Init::Defined;
        for (index, node) in self.module.nodes.iter().enumerate() {
            let NodeKind::Reg {
                init, next, reset, ..
            } = node.kind
            else {
                continue;
            };
            self.reader();
            let (value, mask) = self.registers[index].expect("every register has a state");
            let width = node.width;
            let init = init.map(|init| {
                let bits = self.module.constant(init).clone();
                self.system.constant(bits)
            });
            let zero = self.system.zero(width);
            match init {
                Some(init) if init_defined => {
                    self.system.set_init(value, init);
                    self.system.set_init(mask, zero);
                }
                _ => {
                    let ones = self.system.ones(width);
                    self.system.set_init(mask, ones);
                }
            }

            let (mut loaded, mut loaded_mask) = (self.read(next), self.mask(next));
            if let Some(init) = init {
                let reset = match reset {
                    Some(own) => Some(self.own_reset(own)),
                    None => self.domain_reset(),
                };
                if let Some(reset) = reset {
                    (loaded, loaded_mask) = self.reset_to(reset, (init, loaded, loaded_mask));
                }
            }
            self.system.set_next(value, loaded);
            self.system.set_next(mask, loaded_mask);
        }
    }

    /// The next contents of memory `index`, and of its sync reads. Write
    /// ports write in order, and a bit two of them write takes any value.
    fn memory(&mut self, index: usize) {
        let memory = &self.module.memories[index];
        let MemoryState {
            words,
            masks,
            overlay,
        } = self.memories[index];
        let (depth, width) = (memory.depth, memory.width);
        let sort = self.system.sort(words);

        let mut contents = words;
        let mut defined = masks;
        let mut touched = overlay.map(|overlay| overlay.touched);
        // Whether a port poisons every word.
        let mut everything = Vec::new();
        // Each earlier port's enable, location, whether the simulator sees
        // it write the word there, and the bits of the word it writes.
        let mut earlier: Vec<(TermId, Location, TermId, (u32, u32))> = Vec::new();
        for port in &memory.writes {
            self.reader();
            let (enable, address, data) = (
                self.flag(port.enable),
                self.read(port.address),
                self.read(port.data),
            );
            let (enable_mask, address_mask, data_mask) = (
                self.mask(port.enable),
                self.mask(port.address),
                self.mask(port.data),
            );
            let at = self.locate(address, depth, words);
            let (old, old_mask) = self.stored(index, (contents, defined, touched), at.index);
            let s = &mut self.system;
            let (lo, part) = (port.lo, s.width(data));

            // The bits this port shares with each earlier one, in its data.
            let mut clashes = Vec::new();
            let mut mask_clashes = Vec::new();
            for &(other, other_at, other_writes, (other_lo, other_part)) in &earlier {
                let from = lo.max(other_lo);
                let to = (lo + part).min(other_lo + other_part);
                if from >= to {
                    continue;
                }
                let mut shared = Bits::zero(part);
                shared.set_slice(from - lo, &Bits::zero(to - from).not());
                let shared = s.constant(shared);
                let same = s.eq(other_at.index, at.index);
                let both = s.and(other_at.inside, same);
                clashes.push((s.and(other, both), shared));
                mask_clashes.push((s.and(other_writes, same), shared));
            }
            let mut data = data;
            if !clashes.is_empty() {
                let chosen = s.input(Sort::Bits(part), None);
                for &(clash, shared) in &clashes {
                    let kept = s.not(shared);
                    let kept = s.and(data, kept);
                    let replaced = s.and(chosen, shared);
                    let mixed = s.or(kept, replaced);
                    data = s.ite(clash, mixed, data);
                }
            }
            let word = place(s, old, data, lo);
            let writes = s.and(enable, at.inside);
            if touched.is_none() {
                let written = s.write(contents, at.index, word);
                contents = s.ite(writes, written, contents);
            }

            // A poisoned or outside address with an enable that is not a
            // defined 0 poisons every word. A poisoned enable poisons the
            // bits the port writes, and a clash the bits two ports write.
            let enable_unknown = s.any(enable_mask);
            let may_write = s.or(enable_unknown, enable);
            let address_known = s.none(address_mask);
            let valid = s.and(address_known, at.inside);
            let invalid = s.not(valid);
            everything.push(s.and(may_write, invalid));
            let writes_word = s.and(may_write, valid);
            let ones = s.ones(part);
            let mut part_mask = s.ite(enable_unknown, ones, data_mask);
            for &(clash, shared) in &mask_clashes {
                let marked = s.or(part_mask, shared);
                part_mask = s.ite(clash, marked, part_mask);
            }
            let word_mask = place(s, old_mask, part_mask, lo);
            match touched {
                None => {
                    let marked = s.write(defined, at.index, word_mask);
                    defined = s.ite(writes_word, marked, defined);
                }
                Some(flags) => {
                    // A word that changes moves out of the overlay whole,
                    // its value and its mask together.
                    let changes = s.or(writes, writes_word);
                    let word = s.ite(writes, word, old);
                    let word_mask = s.ite(writes_word, word_mask, old_mask);
                    let written = s.write(contents, at.index, word);
                    contents = s.ite(changes, written, contents);
                    let marked = s.write(defined, at.index, word_mask);
                    defined = s.ite(changes, marked, defined);
                    let yes = s.bool(true);
                    let flagged = s.write(flags, at.index, yes);
                    touched = Some(s.ite(changes, flagged, flags));
                }
            }

            earlier.push((enable, at, writes_word, (lo, part)));
        }
        let everything = self.system.any_of(&everything);
        let ones = self.system.ones(width);
        let poisoned = match memory.writes.is_empty() {
            true => defined,
            false => self.constant_array(sort, ones),
        };
        let after = self.system.ite(everything, poisoned, defined);
        self.system.set_next(words, contents);
        self.system.set_next(masks, after);
        if let (Some(overlay), Some(touched)) = (overlay, touched) {
            self.system.set_next(overlay.touched, touched);
            let poisoned = self.system.or(overlay.poisoned, everything);
            self.system.set_next(overlay.poisoned, poisoned);
        }

        for (node, definition) in self.module.nodes.iter().enumerate() {
            let NodeKind::MemRead {
                memory: read_memory,
                address,
                kind: ReadKind::Sync(policy),
            } = definition.kind
            else {
                continue;
            };
            if read_memory.0 as usize != index {
                continue;
            }
            self.reader();
            let (value, mask) = self.registers[node].expect("every sync read has a state");
            let (address_value, address_mask) = (self.read(address), self.mask(address));
            let at = self.locate(address_value, depth, words);
            let from = match policy {
                ReadDuringWrite::Old => (words, masks, overlay.map(|overlay| overlay.touched)),
                ReadDuringWrite::New => (contents, defined, touched),
            };
            let (word, word_mask) = self.stored(index, from, at.index);
            let word = self.chosen_outside(word, at);
            let s = &mut self.system;
            s.set_init(mask, ones);
            let address_known = s.none(address_mask);
            let mut valid = s.and(address_known, at.inside);
            if policy == ReadDuringWrite::New {
                let untouched = s.not(everything);
                valid = s.and(valid, untouched);
            }
            let loaded_mask = s.ite(valid, word_mask, ones);
            s.set_next(value, word);
            s.set_next(mask, loaded_mask);
        }
    }

    /// Whether no node of `path` is defined and holds another value, so
    /// that nothing but poison keeps what it guards from running.
    fn path_open(&mut self, path: &[(NodeId, bool)]) -> TermId {
        let mut all = Vec::new();
        for &(node, required) in path {
            let value = self.flag(node);
            let mask = self.mask(node);
            let s = &mut self.system;
            let unknown = s.any(mask);
            let holds = match required {
                true => value,
                false => s.not(value),
            };
            all.push(s.or(unknown, holds));
        }
        self.system.all_of(&all)
    }

    /// The failures of the `assert` or `assume` of this index at a step that
    /// is `checked`: poison that decides it, in what encloses it and in its
    /// condition, and, for an `assert`, a condition that is a defined false.
    fn assertion_failures(&mut self, index: usize, checked: TermId) {
        let assertion = &self.module.assertions[index];
        let (kind, condition, path) = (assertion.kind, assertion.condition, &assertion.path);
        let open = self.path_open(path);
        let runs = self.path_runs(path);
        let mask = self.mask(condition);
        let condition = self.flag(condition);
        let s = &mut self.system;

        let defined = s.none(mask);
        let holds = s.and(defined, condition);
        let unsure = s.not(runs);
        let unheld = s.not(holds);
        let enclosing = s.all_of(&[checked, open, unsure, unheld]);
        let unknown = s.not(defined);
        let poisoned = s.all_of(&[checked, runs, unknown]);
        let broken = s.not(condition);
        let fails = s.all_of(&[checked, runs, defined, broken]);

        let poison = |poison| Failure::Poisoned(index, poison);
        self.failures
            .push((poison(AssertionPoison::Enclosing), enclosing));
        self.failures
            .push((poison(AssertionPoison::Condition), poisoned));
        if kind == AssertionKind::Assert {
            self.failures.push((Failure::Assert(index), fails));
        }
    }

    /// Whether every node of `path` is defined and holds its value, so that
    /// the simulator runs what it guards.
    fn path_runs(&mut self, path: &[(NodeId, bool)]) -> TermId {
        let mut all = Vec::new();
        for &(node, required) in path {
            let value = self.flag(node);
            let mask = self.mask(node);
            all.push(self.system.none(mask));
            all.push(match required {
                true => value,
                false => self.system.not(value),
            });
        }
        self.system.all_of(&all)
    }

    /// The failures, constraints and covers, checked while the reset is deasserted.
    fn properties(&mut self) {
        self.reader();
        let checked = match self.domain_reset() {
            Some(reset) => {
                let s = &mut self.system;
                let either = s.or(reset.asserted, reset.poisoned);
                s.not(either)
            }
            None => self.system.bool(true),
        };

        for (memory, definition) in self.module.memories.iter().enumerate() {
            for (port, write) in definition.writes.iter().enumerate() {
                self.reader();
                let enable = self.flag(write.enable);
                let (enable_mask, address_mask) =
                    (self.mask(write.enable), self.mask(write.address));
                let s = &mut self.system;
                let enable_unknown = s.any(enable_mask);
                let enable_known = s.not(enable_unknown);
                let address_unknown = s.any(address_mask);
                let fails = s.and(checked, enable_unknown);
                self.failures
                    .push((Failure::WriteEnable { memory, port }, fails));
                let fails = s.all_of(&[checked, enable_known, enable, address_unknown]);
                self.failures
                    .push((Failure::WriteAddress { memory, port }, fails));
            }
        }

        for (index, assertion) in self.module.assertions.iter().enumerate() {
            self.reader();
            match assertion.kind {
                AssertionKind::Assert => self.assertion_failures(index, checked),
                AssertionKind::Assume => {
                    self.assertion_failures(index, checked);
                    let assertion = &self.module.assertions[index];
                    let runs = self.path_runs(&assertion.path);
                    let condition = self.flag(assertion.condition);
                    let mask = self.mask(assertion.condition);
                    let s = &mut self.system;
                    let defined = s.none(mask);
                    let broken = s.not(condition);
                    let fails = s.all_of(&[checked, runs, defined, broken]);
                    let holds = s.not(fails);
                    s.constraints.push(holds);
                }
                AssertionKind::Cover => {
                    let runs = self.path_runs(&assertion.path);
                    let condition = self.flag(assertion.condition);
                    let mask = self.mask(assertion.condition);
                    let s = &mut self.system;
                    let defined = s.none(mask);
                    let hit = s.all_of(&[checked, runs, defined, condition]);
                    self.covers.push((index, hit));
                }
            }
        }

        let failures: Vec<TermId> = self.failures.iter().map(|&(_, term)| term).collect();
        let safety = self.system.any_of(&failures);
        self.system.bads.push(safety);
        for &(_, hit) in &self.covers {
            self.system.bads.push(hit);
        }
    }

    /// Holds the reset asserted for the first `cycles` steps, and each
    /// later assertion for at least `cycles` steps.
    fn reset_schedule(&mut self, cycles: u64) {
        let Some(asserted) = self.reset else {
            return;
        };
        if cycles == 0 {
            return;
        }
        let s = &mut self.system;
        let width = u64::BITS - cycles.leading_zeros();
        // The steps from this one on that the reset must stay asserted for.
        let pending = s.state(Sort::Bits(width), None);
        let initial = s.constant(Bits::from_u64(cycles, width));
        s.set_init(pending, initial);
        // Whether the reset was asserted at the step before. Before the
        // first step it counts as asserted, so the first pulse is no rise.
        let before = s.state(Sort::Bits(1), None);
        let yes = s.bool(true);
        s.set_init(before, yes);
        s.set_next(before, asserted);

        let zero = s.zero(width);
        let free = s.eq(pending, zero);
        let holds = s.or(free, asserted);
        s.constraints.push(holds);

        let one = s.constant(Bits::from_u64(1, width));
        let less = s.binary(Binary::Sub, pending, one);
        let counted = s.ite(free, zero, less);
        let released = s.not(before);
        let rises = s.and(asserted, released);
        let full = s.constant(Bits::from_u64(cycles - 1, width));
        let asserted_next = s.ite(rises, full, counted);
        let next = s.ite(asserted, asserted_next, zero);
        s.set_next(pending, next);
    }
}

/// `word` with bits `lo .. lo + width(part)` replaced by `part`.
fn place(s: &mut System, word: TermId, part: TermId, lo: u32) -> TermId {
    let (width, part_width) = (s.width(word), s.width(part));
    if part_width == width {
        return part;
    }
    let mut placed = part;
    if lo > 0 {
        let low = s.slice(word, 0, lo);
        placed = s.concat(placed, low);
    }
    let hi = lo + part_width;
    if hi < width {
        let high = s.slice(word, hi, width - hi);
        placed = s.concat(high, placed);
    }
    placed
}

/// The word that occurs most often in `contents`, the lowest-addressed of
/// those that tie.
fn most_common(contents: &Contents) -> Bits {
    let mut counts: HashMap<Bits, (usize, usize)> = HashMap::new();
    for (address, word) in contents.iter().enumerate() {
        counts.entry(word).or_insert((0, address)).0 += 1;
    }
    counts
        .into_iter()
        .max_by_key(|&(_, (count, first))| (count, std::cmp::Reverse(first)))
        .map(|(word, _)| word)
        .expect("a memory has a word")
}
