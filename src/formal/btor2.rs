//! The btor2 text of a transition system.

use std::collections::HashMap;
use std::fmt::Write;

use crate::bits::Bits;

use super::system::{Binary, Sort, System, Term, TermId, Unary};

/// What a btor2 `state` line declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Declared {
    State(usize),
    Input(usize),
}

/// What each btor2 `state` line declares, in line order. A witness numbers
/// them by line.
#[derive(Debug, Default)]
pub struct Layout {
    pub states: Vec<Declared>,
}

/// `system` as btor2, and the order of its state lines. Its bad-state
/// properties keep their order.
///
/// Each input is a state without a next value, which takes any value at
/// each step. Pono delays a bad-state property that reads a btor2 `input`
/// by one step, and does not delay one that reads only states.
pub fn write(system: &System) -> (String, Layout) {
    let mut writer = Writer::default();
    let mut layout = Layout::default();
    let mut lines = vec![0u32; system.terms.len()];
    for id in order(system) {
        let index = id.0 as usize;
        let sort = writer.sort(system.sorts[index]);
        let at = |id: TermId| lines[id.0 as usize];
        let body = match &system.terms[index] {
            Term::Const(bits) => format!("const {sort} {}", binary(bits)),
            Term::State(state) => {
                layout.states.push(Declared::State(*state));
                named(format!("state {sort}"), &system.states[*state].name)
            }
            Term::Input(input) => {
                layout.states.push(Declared::Input(*input));
                named(format!("state {sort}"), &system.inputs[*input].name)
            }
            Term::Unary(op, value) => format!("{} {sort} {}", unary(*op), at(*value)),
            Term::Binary(op, left, right) => {
                format!("{} {sort} {} {}", binary_op(*op), at(*left), at(*right))
            }
            Term::Ite(condition, then, otherwise) => {
                format!(
                    "ite {sort} {} {} {}",
                    at(*condition),
                    at(*then),
                    at(*otherwise)
                )
            }
            Term::Slice { value, hi, lo } => format!("slice {sort} {} {hi} {lo}", at(*value)),
            Term::Extend { value, signed, by } => {
                let op = if *signed { "sext" } else { "uext" };
                format!("{op} {sort} {} {by}", at(*value))
            }
            Term::Read { array, index } => format!("read {sort} {} {}", at(*array), at(*index)),
            Term::Write {
                array,
                index,
                value,
            } => format!("write {sort} {} {} {}", at(*array), at(*index), at(*value)),
        };
        lines[index] = writer.line(&body);
    }

    let at = |id: TermId| lines[id.0 as usize];
    for state in &system.states {
        let sort = writer.sort(state.sort);
        if let Some(init) = state.init {
            writer.line(&format!("init {sort} {} {}", at(state.term), at(init)));
        }
        if let Some(next) = state.next {
            writer.line(&format!("next {sort} {} {}", at(state.term), at(next)));
        }
    }
    for &constraint in &system.constraints {
        writer.line(&format!("constraint {}", at(constraint)));
    }
    for &bad in &system.bads {
        writer.line(&format!("bad {}", at(bad)));
    }
    (writer.text, layout)
}

/// The terms of `system`, each after its operands and each state after its
/// initial value, as btor2 requires. Otherwise they keep their order.
fn order(system: &System) -> Vec<TermId> {
    let count = system.terms.len();
    let mut placed = vec![false; count];
    let mut open = vec![false; count];
    let mut order = Vec::with_capacity(count);
    // Each entry is a term, and whether the terms it needs are placed.
    let mut stack: Vec<(TermId, bool)> = Vec::new();
    for root in 0..count {
        stack.push((TermId(root as u32), false));
        while let Some((id, ready)) = stack.pop() {
            let index = id.0 as usize;
            if placed[index] {
                continue;
            }
            if ready {
                placed[index] = true;
                order.push(id);
                continue;
            }
            assert!(!open[index], "initial values that depend on each other");
            open[index] = true;
            stack.push((id, true));
            let term = &system.terms[index];
            let init = match term {
                Term::State(state) => system.states[*state].init,
                _ => None,
            };
            let needed = term.operands().chain(init);
            stack.extend(
                needed
                    .filter(|needed| !placed[needed.0 as usize])
                    .map(|needed| (needed, false)),
            );
        }
    }
    order
}

#[derive(Default)]
struct Writer {
    text: String,
    /// The id of the last line written.
    last: u32,
    sorts: HashMap<Sort, u32>,
}

impl Writer {
    /// Writes a line with the next id and returns the id.
    fn line(&mut self, body: &str) -> u32 {
        self.last += 1;
        writeln!(self.text, "{} {body}", self.last).unwrap();
        self.last
    }

    /// The line declaring `sort`, written the first time it is needed.
    fn sort(&mut self, sort: Sort) -> u32 {
        if let Some(&id) = self.sorts.get(&sort) {
            return id;
        }
        let id = match sort {
            Sort::Bits(width) => self.line(&format!("sort bitvec {width}")),
            Sort::Array { index, element } => {
                let index = self.sort(Sort::Bits(index));
                let element = self.sort(Sort::Bits(element));
                self.line(&format!("sort array {index} {element}"))
            }
        };
        self.sorts.insert(sort, id);
        id
    }
}

fn named(line: String, name: &Option<String>) -> String {
    match name {
        Some(name) => format!("{line} {name}"),
        None => line,
    }
}

/// The bits of `bits`, most significant first.
fn binary(bits: &Bits) -> String {
    (0..bits.width())
        .rev()
        .map(|index| if bits.bit(index) { '1' } else { '0' })
        .collect()
}

fn unary(op: Unary) -> &'static str {
    match op {
        Unary::Not => "not",
        Unary::RedAnd => "redand",
        Unary::RedOr => "redor",
        Unary::RedXor => "redxor",
    }
}

fn binary_op(op: Binary) -> &'static str {
    match op {
        Binary::And => "and",
        Binary::Or => "or",
        Binary::Xor => "xor",
        Binary::Add => "add",
        Binary::Sub => "sub",
        Binary::Mul => "mul",
        Binary::Udiv => "udiv",
        Binary::Sdiv => "sdiv",
        Binary::Urem => "urem",
        Binary::Srem => "srem",
        Binary::Eq => "eq",
        Binary::Neq => "neq",
        Binary::Ult => "ult",
        Binary::Ulte => "ulte",
        Binary::Slt => "slt",
        Binary::Slte => "slte",
        Binary::Sll => "sll",
        Binary::Srl => "srl",
        Binary::Sra => "sra",
        Binary::Concat => "concat",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_follows_its_initial_value() {
        let mut system = System::default();
        let enable = system.input(Sort::Bits(1), Some("port.enable".to_string()));
        let count = system.state(Sort::Bits(4), None);
        let zero = system.zero(4);
        let one = system.constant(Bits::from_u64(1, 4));
        let more = system.binary(Binary::Add, count, one);
        let next = system.ite(enable, more, count);
        system.set_init(count, zero);
        system.set_next(count, next);
        let full = system.ones(4);
        let bad = system.eq(count, full);
        system.bads.push(bad);

        assert_eq!(
            write(&system).0,
            "1 sort bitvec 1\n\
             2 state 1 port.enable\n\
             3 sort bitvec 4\n\
             4 const 3 0000\n\
             5 state 3\n\
             6 const 3 0001\n\
             7 add 3 5 6\n\
             8 ite 3 2 7 5\n\
             9 const 3 1111\n\
             10 eq 1 5 9\n\
             11 init 3 5 4\n\
             12 next 3 5 8\n\
             13 bad 10\n"
        );
    }

    #[test]
    fn arrays_declare_their_index_and_element_sorts() {
        let mut system = System::default();
        let sort = Sort::Array {
            index: 2,
            element: 8,
        };
        let words = system.state(sort, None);
        let zero = system.zero(8);
        system.set_init(words, zero);
        system.set_next(words, words);

        assert_eq!(
            write(&system).0,
            "1 sort bitvec 8\n\
             2 const 1 00000000\n\
             3 sort bitvec 2\n\
             4 sort array 3 1\n\
             5 state 4\n\
             6 init 4 5 2\n\
             7 next 4 5 5\n"
        );
    }

    #[test]
    fn the_layout_follows_states_moved_after_their_initial_values() {
        let mut system = System::default();
        let sort = Sort::Array {
            index: 1,
            element: 1,
        };
        let words = system.state(sort, None);
        let free = system.state(Sort::Bits(1), None);
        let base = system.state(sort, None);
        let one = system.ones(1);
        system.set_init(base, one);
        let written = system.write(base, free, one);
        system.set_init(words, written);

        let (text, layout) = write(&system);
        let declared = [1, 2, 0].map(Declared::State);
        assert_eq!(layout.states, declared);
        assert_eq!(
            text,
            "1 sort bitvec 1\n\
             2 const 1 1\n\
             3 state 1\n\
             4 sort array 1 1\n\
             5 state 4\n\
             6 write 4 5 3 2\n\
             7 state 4\n\
             8 init 4 7 6\n\
             9 init 4 5 2\n"
        );
    }
}
