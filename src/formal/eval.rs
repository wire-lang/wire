//! Runs of a transition system, replayed step by step from a witness.

use std::collections::HashMap;
use std::rc::Rc;

use crate::bits::Bits;

use super::system::{Binary, Sort, System, Term, TermId, Unary};
use super::witness::Witness;

/// The value of a term at a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Bits(Bits),
    Array(Rc<Array>),
}

impl Data {
    /// The value of a bit-vector term.
    pub fn bits(&self) -> &Bits {
        match self {
            Data::Bits(bits) => bits,
            Data::Array(_) => panic!("an array is not a bit-vector"),
        }
    }

    fn array(&self) -> &Array {
        match self {
            Data::Array(array) => array,
            Data::Bits(_) => panic!("a bit-vector is not an array"),
        }
    }

    /// Zero, or an array of zeros, of `sort`.
    pub fn zero(sort: Sort) -> Self {
        match sort {
            Sort::Bits(width) => Data::Bits(Bits::zero(width)),
            Sort::Array { element, .. } => Data::Array(Rc::new(Array::filled(Bits::zero(element)))),
        }
    }
}

/// An array value: the words written, by index, and the value of every other word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Array {
    pub default: Bits,
    pub words: HashMap<u64, Bits>,
}

impl Array {
    pub fn filled(default: Bits) -> Self {
        Self {
            default,
            words: HashMap::new(),
        }
    }

    fn get(&self, index: &Bits) -> Bits {
        self.words
            .get(&key(index))
            .cloned()
            .unwrap_or_else(|| self.default.clone())
    }
}

/// The key of an array index, which is at most 64 bits wide.
pub fn key(index: &Bits) -> u64 {
    index.words()[0]
}

/// A run of `system` at one of its steps.
pub struct Replay<'s> {
    system: &'s System,
    witness: &'s Witness,
    step: usize,
    /// Each term's value at the step.
    values: Vec<Data>,
}

impl<'s> Replay<'s> {
    /// The run `witness` gives, at step 0.
    pub fn start(system: &'s System, witness: &'s Witness) -> Self {
        let mut states: Vec<Option<Data>> = system
            .states
            .iter()
            .enumerate()
            .map(|(index, state)| match state.init {
                Some(_) => None,
                None => Some(witness.state(0, index, state.sort)),
            })
            .collect();

        // An initial value may depend on other states' initial values.
        loop {
            let values = evaluate(system, witness, 0, &states);
            let mut missing = false;
            let mut found = false;
            for (index, state) in system.states.iter().enumerate() {
                if states[index].is_some() {
                    continue;
                }
                let init = state.init.expect("only initialized states are missing");
                match &values[init.0 as usize] {
                    Some(value) => {
                        states[index] = Some(initial(value, state.sort));
                        found = true;
                    }
                    None => missing = true,
                }
            }
            if !missing {
                let values = evaluate(system, witness, 0, &states);
                return Self {
                    system,
                    witness,
                    step: 0,
                    values: complete(values),
                };
            }
            assert!(found, "initial values that depend on each other");
        }
    }

    /// Moves the run to its next step.
    pub fn advance(&mut self) {
        let step = self.step + 1;
        let states: Vec<Option<Data>> = self
            .system
            .states
            .iter()
            .enumerate()
            .map(|(index, state)| {
                Some(match state.next {
                    Some(next) => self.values[next.0 as usize].clone(),
                    None => self.witness.state(step, index, state.sort),
                })
            })
            .collect();
        self.values = complete(evaluate(self.system, self.witness, step, &states));
        self.step = step;
    }

    pub fn step(&self) -> usize {
        self.step
    }

    /// The value of the bit-vector `term` at this step.
    pub fn bits(&self, term: TermId) -> &Bits {
        self.values[term.0 as usize].bits()
    }

    /// Word `index` of the array `term` at this step.
    pub fn word(&self, term: TermId, index: u64) -> &Bits {
        let array = self.values[term.0 as usize].array();
        array.words.get(&index).unwrap_or(&array.default)
    }

    /// Whether the one-bit `term` holds at this step.
    pub fn holds(&self, term: TermId) -> bool {
        self.bits(term).bit(0)
    }
}

/// The initial value of a state of `sort`: an array state initialized by a
/// bit-vector holds it in every word.
fn initial(value: &Data, sort: Sort) -> Data {
    match (sort, value) {
        (Sort::Array { .. }, Data::Bits(bits)) => Data::Array(Rc::new(Array::filled(bits.clone()))),
        _ => value.clone(),
    }
}

fn complete(values: Vec<Option<Data>>) -> Vec<Data> {
    values
        .into_iter()
        .map(|value| value.expect("every state has a value"))
        .collect()
}

/// Every term of `system` at `step`, with the states' values `states`. A
/// term that reads a state without a value has none.
fn evaluate(
    system: &System,
    witness: &Witness,
    step: usize,
    states: &[Option<Data>],
) -> Vec<Option<Data>> {
    let mut values: Vec<Option<Data>> = Vec::with_capacity(system.terms.len());
    for (index, term) in system.terms.iter().enumerate() {
        let value = match term {
            Term::State(state) => states[*state].clone(),
            Term::Input(input) => Some(witness.input(step, *input, system.sorts[index])),
            term => compute(term, |id| values[id.0 as usize].as_ref()),
        };
        values.push(value);
    }
    values
}

/// The value of `term`, which is neither a state nor an input, with each
/// operand's value from `get`. Division by zero follows SMT-LIB, as btor2 does.
fn compute<'v>(term: &Term, get: impl Fn(TermId) -> Option<&'v Data>) -> Option<Data> {
    let bits = |id: TermId| get(id).map(Data::bits);
    let value = match term {
        Term::Const(bits) => bits.clone(),
        Term::State(_) | Term::Input(_) => unreachable!("states and inputs are given"),
        Term::Unary(op, value) => unary(*op, bits(*value)?),
        Term::Binary(op, left, right) => binary(*op, bits(*left)?, bits(*right)?),
        Term::Ite(condition, then, otherwise) => {
            let chosen = match bits(*condition)?.bit(0) {
                true => then,
                false => otherwise,
            };
            return get(*chosen).cloned();
        }
        Term::Slice { value, hi, lo } => bits(*value)?.slice(*lo, hi - lo + 1),
        Term::Extend { value, signed, by } => {
            let value = bits(*value)?;
            value.extend(value.width() + by, *signed)
        }
        Term::Read { array, index } => get(*array)?.array().get(bits(*index)?),
        Term::Write {
            array,
            index,
            value,
        } => {
            let mut array = get(*array)?.array().clone();
            array
                .words
                .insert(key(bits(*index)?), bits(*value)?.clone());
            return Some(Data::Array(Rc::new(array)));
        }
    };
    Some(Data::Bits(value))
}

pub(super) fn unary(op: Unary, value: &Bits) -> Bits {
    match op {
        Unary::Not => value.not(),
        Unary::RedAnd => Bits::from_bool(value.not().is_zero()),
        Unary::RedOr => Bits::from_bool(!value.is_zero()),
        Unary::RedXor => Bits::from_bool(value.count_ones() % 2 == 1),
    }
}

pub(super) fn binary(op: Binary, a: &Bits, b: &Bits) -> Bits {
    let width = a.width();
    let negative = |value: &Bits| value.bit(value.width() - 1);
    match op {
        Binary::And => a.and(b),
        Binary::Or => a.or(b),
        Binary::Xor => a.xor(b),
        Binary::Add => a.add(b),
        Binary::Sub => a.sub(b),
        Binary::Mul => a.mul(b),
        Binary::Udiv if b.is_zero() => Bits::zero(width).not(),
        Binary::Udiv => a.div(b, false),
        Binary::Sdiv if b.is_zero() && negative(a) => Bits::from_u64(1, width),
        Binary::Sdiv if b.is_zero() => Bits::zero(width).not(),
        Binary::Sdiv => a.div(b, true),
        Binary::Urem | Binary::Srem if b.is_zero() => a.clone(),
        Binary::Urem => a.rem(b, false),
        Binary::Srem => a.rem(b, true),
        Binary::Eq => Bits::from_bool(a == b),
        Binary::Neq => Bits::from_bool(a != b),
        Binary::Ult => Bits::from_bool(a.lt_unsigned(b)),
        Binary::Ulte => Bits::from_bool(!b.lt_unsigned(a)),
        Binary::Slt => Bits::from_bool(a.lt_signed(b)),
        Binary::Slte => Bits::from_bool(!b.lt_signed(a)),
        Binary::Sll | Binary::Srl | Binary::Sra => {
            let amount = b.to_u32().filter(|&amount| amount < width);
            match (op, amount) {
                (Binary::Sll, Some(amount)) => a.shl(amount),
                (Binary::Srl, Some(amount)) => a.lshr(amount),
                (Binary::Sra, Some(amount)) => a.ashr(amount),
                (Binary::Sra, None) => a.ashr(width - 1),
                _ => Bits::zero(width),
            }
        }
        Binary::Concat => Bits::concat(a, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system with one 4-bit input and the term `build` makes from it.
    fn single(build: impl FnOnce(&mut System, TermId) -> TermId) -> (System, TermId) {
        let mut system = System::default();
        let input = system.input(Sort::Bits(4), None);
        let term = build(&mut system, input);
        (system, term)
    }

    fn at(system: &System, term: TermId, input: u64) -> u64 {
        let mut witness = Witness::default();
        witness.set_input(0, 0, Data::Bits(Bits::from_u64(input, 4)));
        let replay = Replay::start(system, &witness);
        replay.bits(term).words()[0]
    }

    #[test]
    fn division_by_zero_follows_smt_lib() {
        let divide = |op| {
            single(|s, x| {
                let zero = s.zero(4);
                s.binary(op, x, zero)
            })
        };
        let (system, term) = divide(Binary::Udiv);
        assert_eq!(at(&system, term, 5), 0b1111);
        let (system, term) = divide(Binary::Sdiv);
        assert_eq!(at(&system, term, 5), 0b1111);
        assert_eq!(at(&system, term, 0b1011), 1);
        let (system, term) = divide(Binary::Urem);
        assert_eq!(at(&system, term, 5), 5);
        let (system, term) = divide(Binary::Srem);
        assert_eq!(at(&system, term, 0b1011), 0b1011);
    }

    #[test]
    fn shifts_past_the_width_empty_the_value() {
        let shift = |op| {
            single(|s, x| {
                let amount = s.constant(Bits::from_u64(9, 4));
                s.binary(op, x, amount)
            })
        };
        let (system, term) = shift(Binary::Sll);
        assert_eq!(at(&system, term, 0b0110), 0);
        let (system, term) = shift(Binary::Sra);
        assert_eq!(at(&system, term, 0b1010), 0b1111);
        assert_eq!(at(&system, term, 0b0110), 0);
    }

    #[test]
    fn a_counter_steps_from_its_initial_value() {
        let mut system = System::default();
        let count = system.state(Sort::Bits(4), None);
        let start = system.constant(Bits::from_u64(14, 4));
        let one = system.constant(Bits::from_u64(1, 4));
        let more = system.binary(Binary::Add, count, one);
        system.set_init(count, start);
        system.set_next(count, more);

        let witness = Witness::default();
        let mut replay = Replay::start(&system, &witness);
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(replay.bits(count).words()[0]);
            replay.advance();
        }
        assert_eq!(seen, [14, 15, 0]);
    }

    #[test]
    fn arrays_start_from_states_initialized_by_others() {
        let mut system = System::default();
        let sort = Sort::Array {
            index: 2,
            element: 4,
        };
        let words = system.state(sort, None);
        let base = system.state(sort, None);
        let seven = system.constant(Bits::from_u64(7, 4));
        system.set_init(base, seven);
        system.set_next(base, base);
        let one = system.constant(Bits::from_u64(1, 2));
        let three = system.constant(Bits::from_u64(3, 4));
        let written = system.write(base, one, three);
        system.set_init(words, written);
        system.set_next(words, words);
        let zero = system.zero(2);
        let first = system.read(words, zero);
        let second = system.read(words, one);

        let witness = Witness::default();
        let replay = Replay::start(&system, &witness);
        assert_eq!(replay.bits(first).words()[0], 7);
        assert_eq!(replay.bits(second).words()[0], 3);
    }
}
