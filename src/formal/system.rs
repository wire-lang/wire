//! A word-level transition system: the terms btor2 describes.

use std::collections::HashMap;

use crate::bits::Bits;

use super::eval;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TermId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sort {
    Bits(u32),
    /// An array with `index`-bit addresses and `element`-bit words.
    Array {
        index: u32,
        element: u32,
    },
}

impl Sort {
    /// The width of a bit-vector sort.
    pub fn width(self) -> u32 {
        match self {
            Sort::Bits(width) => width,
            Sort::Array { .. } => panic!("an array has no width"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unary {
    Not,
    RedAnd,
    RedOr,
    RedXor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binary {
    And,
    Or,
    Xor,
    Add,
    Sub,
    Mul,
    Udiv,
    Sdiv,
    Urem,
    Srem,
    Eq,
    Neq,
    Ult,
    Ulte,
    Slt,
    Slte,
    Sll,
    Srl,
    Sra,
    Concat,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Term {
    Const(Bits),
    State(usize),
    Input(usize),
    Unary(Unary, TermId),
    Binary(Binary, TermId, TermId),
    Ite(TermId, TermId, TermId),
    /// Bits `lo ..= hi`.
    Slice {
        value: TermId,
        hi: u32,
        lo: u32,
    },
    /// Zero or sign extension by `by` bits.
    Extend {
        value: TermId,
        signed: bool,
        by: u32,
    },
    Read {
        array: TermId,
        index: TermId,
    },
    Write {
        array: TermId,
        index: TermId,
        value: TermId,
    },
}

impl Term {
    /// The terms this one is computed from.
    pub fn operands(&self) -> impl Iterator<Item = TermId> {
        let operands = match *self {
            Term::Const(_) | Term::State(_) | Term::Input(_) => [None, None, None],
            Term::Unary(_, value) | Term::Slice { value, .. } | Term::Extend { value, .. } => {
                [Some(value), None, None]
            }
            Term::Binary(_, left, right) => [Some(left), Some(right), None],
            Term::Read { array, index } => [Some(array), Some(index), None],
            Term::Ite(condition, then, otherwise) => [Some(condition), Some(then), Some(otherwise)],
            Term::Write {
                array,
                index,
                value,
            } => [Some(array), Some(index), Some(value)],
        };
        operands.into_iter().flatten()
    }
}

#[derive(Debug, Clone)]
pub struct State {
    pub name: Option<String>,
    pub sort: Sort,
    pub term: TermId,
    /// For an array, a bit-vector term gives every word.
    pub init: Option<TermId>,
    pub next: Option<TermId>,
}

#[derive(Debug, Clone)]
pub struct Input {
    pub name: Option<String>,
}

/// Terms are shared: building the same term twice gives the same id.
/// Operations on constants are folded.
#[derive(Debug, Default)]
pub struct System {
    pub terms: Vec<Term>,
    pub sorts: Vec<Sort>,
    pub states: Vec<State>,
    pub inputs: Vec<Input>,
    pub constraints: Vec<TermId>,
    /// The bad-state properties, by index.
    pub bads: Vec<TermId>,
    shared: HashMap<Term, TermId>,
}

impl System {
    pub fn sort(&self, term: TermId) -> Sort {
        self.sorts[term.0 as usize]
    }

    pub fn width(&self, term: TermId) -> u32 {
        self.sort(term).width()
    }

    fn add(&mut self, term: Term, sort: Sort) -> TermId {
        if let Some(&id) = self.shared.get(&term) {
            return id;
        }
        let id = TermId(self.terms.len() as u32);
        self.terms.push(term.clone());
        self.sorts.push(sort);
        self.shared.insert(term, id);
        id
    }

    /// A new state, without init or next yet.
    pub fn state(&mut self, sort: Sort, name: Option<String>) -> TermId {
        let index = self.states.len();
        let term = self.add(Term::State(index), sort);
        self.states.push(State {
            name,
            sort,
            term,
            init: None,
            next: None,
        });
        term
    }

    /// A new input: a free value at each step.
    pub fn input(&mut self, sort: Sort, name: Option<String>) -> TermId {
        let index = self.inputs.len();
        let term = self.add(Term::Input(index), sort);
        self.inputs.push(Input { name });
        term
    }

    /// The state `term` is.
    fn state_mut(&mut self, term: TermId) -> &mut State {
        let Term::State(index) = self.terms[term.0 as usize] else {
            panic!("{term:?} is not a state");
        };
        &mut self.states[index]
    }

    pub fn set_init(&mut self, state: TermId, init: TermId) {
        self.state_mut(state).init = Some(init);
    }

    pub fn set_next(&mut self, state: TermId, next: TermId) {
        self.state_mut(state).next = Some(next);
    }

    pub fn constant(&mut self, bits: Bits) -> TermId {
        let sort = Sort::Bits(bits.width());
        self.add(Term::Const(bits), sort)
    }

    pub fn zero(&mut self, width: u32) -> TermId {
        self.constant(Bits::zero(width))
    }

    pub fn ones(&mut self, width: u32) -> TermId {
        self.constant(Bits::zero(width).not())
    }

    pub fn bool(&mut self, value: bool) -> TermId {
        self.constant(Bits::from_bool(value))
    }

    /// The value of `term`, if it is a constant.
    fn known(&self, term: TermId) -> Option<&Bits> {
        match &self.terms[term.0 as usize] {
            Term::Const(bits) => Some(bits),
            _ => None,
        }
    }

    pub fn unary(&mut self, op: Unary, value: TermId) -> TermId {
        if let Some(bits) = self.known(value) {
            return self.constant(eval::unary(op, bits));
        }
        let width = match op {
            Unary::Not => self.width(value),
            Unary::RedAnd | Unary::RedOr | Unary::RedXor => 1,
        };
        self.add(Term::Unary(op, value), Sort::Bits(width))
    }

    pub fn binary(&mut self, op: Binary, left: TermId, right: TermId) -> TermId {
        let (left_width, right_width) = (self.width(left), self.width(right));
        let width = match op {
            Binary::Concat => left_width + right_width,
            Binary::Eq | Binary::Neq | Binary::Ult | Binary::Ulte | Binary::Slt | Binary::Slte => 1,
            _ => left_width,
        };
        if op != Binary::Concat {
            assert_eq!(left_width, right_width, "{op:?} on unequal widths");
        }
        if let (Some(a), Some(b)) = (self.known(left), self.known(right)) {
            return self.constant(eval::binary(op, a, b));
        }
        // An AND with all zeros or all ones, or an OR, is one of its operands.
        let zero = Bits::zero(width);
        let ones = zero.not();
        for (known, other) in [(left, right), (right, left)] {
            match (op, self.known(known)) {
                (Binary::And, Some(bits)) if *bits == zero => return known,
                (Binary::And, Some(bits)) if *bits == ones => return other,
                (Binary::Or, Some(bits)) if *bits == zero => return other,
                (Binary::Or, Some(bits)) if *bits == ones => return known,
                _ => {}
            }
        }
        if matches!(op, Binary::And | Binary::Or) && left == right {
            return left;
        }
        self.add(Term::Binary(op, left, right), Sort::Bits(width))
    }

    pub fn not(&mut self, value: TermId) -> TermId {
        self.unary(Unary::Not, value)
    }

    pub fn and(&mut self, left: TermId, right: TermId) -> TermId {
        self.binary(Binary::And, left, right)
    }

    pub fn or(&mut self, left: TermId, right: TermId) -> TermId {
        self.binary(Binary::Or, left, right)
    }

    pub fn eq(&mut self, left: TermId, right: TermId) -> TermId {
        self.binary(Binary::Eq, left, right)
    }

    /// Whether `value` is not all zeros.
    pub fn any(&mut self, value: TermId) -> TermId {
        match self.width(value) {
            1 => value,
            _ => self.unary(Unary::RedOr, value),
        }
    }

    /// Whether `value` is all zeros.
    pub fn none(&mut self, value: TermId) -> TermId {
        let any = self.any(value);
        self.not(any)
    }

    /// The AND of the one-bit `terms`, which is true if there are none.
    pub fn all_of(&mut self, terms: &[TermId]) -> TermId {
        let mut terms = terms.iter().copied();
        match terms.next() {
            Some(first) => terms.fold(first, |all, term| self.and(all, term)),
            None => self.bool(true),
        }
    }

    /// The OR of the one-bit `terms`, which is false if there are none.
    pub fn any_of(&mut self, terms: &[TermId]) -> TermId {
        let mut terms = terms.iter().copied();
        match terms.next() {
            Some(first) => terms.fold(first, |any, term| self.or(any, term)),
            None => self.bool(false),
        }
    }

    pub fn ite(&mut self, condition: TermId, then: TermId, otherwise: TermId) -> TermId {
        assert_eq!(self.width(condition), 1, "an ite condition is one bit");
        let sort = self.sort(then);
        assert_eq!(sort, self.sort(otherwise), "ite branches of unequal sorts");
        if then == otherwise {
            return then;
        }
        if let Some(condition) = self.known(condition) {
            return match condition.bit(0) {
                true => then,
                false => otherwise,
            };
        }
        self.add(Term::Ite(condition, then, otherwise), sort)
    }

    /// `width` bits of `value` from `lo`.
    pub fn slice(&mut self, value: TermId, lo: u32, width: u32) -> TermId {
        if lo == 0 && width == self.width(value) {
            return value;
        }
        if let Some(bits) = self.known(value) {
            return self.constant(bits.slice(lo, width));
        }
        let hi = lo + width - 1;
        self.add(Term::Slice { value, hi, lo }, Sort::Bits(width))
    }

    /// `value` zero- or sign-extended to `width`, at least its own width.
    pub fn extend(&mut self, value: TermId, width: u32, signed: bool) -> TermId {
        let by = width - self.width(value);
        if by == 0 {
            return value;
        }
        if let Some(bits) = self.known(value) {
            return self.constant(bits.extend(width, signed));
        }
        self.add(Term::Extend { value, signed, by }, Sort::Bits(width))
    }

    pub fn concat(&mut self, high: TermId, low: TermId) -> TermId {
        self.binary(Binary::Concat, high, low)
    }

    /// `width` copies of the one-bit `bit`.
    pub fn replicate(&mut self, bit: TermId, width: u32) -> TermId {
        self.extend(bit, width, true)
    }

    pub fn read(&mut self, array: TermId, index: TermId) -> TermId {
        let Sort::Array { element, .. } = self.sort(array) else {
            panic!("a read of a bit-vector");
        };
        self.add(Term::Read { array, index }, Sort::Bits(element))
    }

    pub fn write(&mut self, array: TermId, index: TermId, value: TermId) -> TermId {
        let sort = self.sort(array);
        self.add(
            Term::Write {
                array,
                index,
                value,
            },
            sort,
        )
    }
}
