//! Pono's answers, and the btor2 witnesses of the runs it finds.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use crate::bits::Bits;

use super::btor2::{Declared, Layout};
use super::eval::{Array, Data, key};
use super::system::Sort;

/// Pono's answer for one bad-state property.
#[derive(Debug)]
pub enum Answer {
    /// A run that reaches the bad state at its last step.
    Reached(Witness),
    /// No run within the bound reaches it.
    Unreached,
}

/// The values Pono gives a run: the states at step 0, the states without a
/// next value at later steps, and the inputs at every step. Each is indexed
/// by its position among the system's states or inputs. A value not given
/// is 0, and an array given as a bit-vector holds it in every word.
#[derive(Debug, Default)]
pub struct Witness {
    states: Vec<HashMap<usize, Data>>,
    inputs: Vec<HashMap<usize, Data>>,
}

impl Witness {
    /// The number of steps of the run.
    pub fn steps(&self) -> usize {
        self.inputs.len()
    }

    /// The value of state `index`, of `sort`, at `step`.
    pub fn state(&self, step: usize, index: usize, sort: Sort) -> Data {
        given(&self.states, step, index, sort)
    }

    /// The value of input `index`, of `sort`, at `step`.
    pub fn input(&self, step: usize, index: usize, sort: Sort) -> Data {
        given(&self.inputs, step, index, sort)
    }

    #[cfg(test)]
    pub fn set_input(&mut self, step: usize, index: usize, value: Data) {
        at(&mut self.inputs, step).insert(index, value);
    }

    #[cfg(test)]
    pub fn set_state(&mut self, step: usize, index: usize, value: Data) {
        at(&mut self.states, step).insert(index, value);
    }
}

fn given(values: &[HashMap<usize, Data>], step: usize, index: usize, sort: Sort) -> Data {
    let value = values.get(step).and_then(|values| values.get(&index));
    match (value, sort) {
        (None, _) => Data::zero(sort),
        (Some(Data::Bits(bits)), Sort::Array { .. }) => {
            Data::Array(Rc::new(Array::filled(bits.clone())))
        }
        (Some(value), _) => value.clone(),
    }
}

/// The values at `step`, which are added if there are none yet.
fn at(values: &mut Vec<HashMap<usize, Data>>, step: usize) -> &mut HashMap<usize, Data> {
    if values.len() <= step {
        values.resize_with(step + 1, HashMap::new);
    }
    &mut values[step]
}

/// The answer in Pono's standard output: `sat`, the property, and the
/// witness, or `unknown` when bounded model checking finds no run. The
/// witness numbers states by their lines in `layout`, and it gives the
/// inputs in its state sections, since `layout` declares them as states.
pub fn parse(output: &str, layout: &Layout) -> Result<Answer, String> {
    let mut lines = output.lines().map(str::trim);
    let verdict = lines
        .by_ref()
        .find(|line| matches!(*line, "sat" | "unsat" | "unknown" | "error"))
        .ok_or("no answer")?;
    match verdict {
        "sat" => {}
        "unsat" | "unknown" => return Ok(Answer::Unreached),
        _ => return Err("an error".to_string()),
    }

    lines
        .next()
        .filter(|line| line.starts_with('b'))
        .ok_or("no property after `sat`")?;

    let mut witness = Witness::default();
    // The step of the current section if it gives states. An input section
    // gives nothing, but there is one for each step.
    let mut section: Option<usize> = None;
    for line in lines {
        if line == "." {
            return Ok(Answer::Reached(witness));
        }
        if let Some(step) = line.strip_prefix('#') {
            section = Some(number(step)?);
            continue;
        }
        if let Some(step) = line.strip_prefix('@') {
            at(&mut witness.inputs, number(step)?);
            section = None;
            continue;
        }
        let step = section.ok_or_else(|| format!("`{line}` outside a state section"))?;
        assign(&mut witness, step, layout, line)?;
    }
    Err("no `.` after the witness".to_string())
}

/// Records the value a witness line gives at `step`, where `<line>` is a
/// position in `layout`:
/// - `<line> <bits> <name>`: a bit-vector, or the value of every word of an
///   array that no other line gives.
/// - `<line> [<index bits>] <bits> <name>`: a word of an array.
fn assign(witness: &mut Witness, step: usize, layout: &Layout, line: &str) -> Result<(), String> {
    let malformed = || format!("malformed line `{line}`");
    let mut fields = line.split_whitespace();
    let position = number(fields.next().ok_or_else(malformed)?)?;
    let values = match layout.states.get(position).ok_or_else(malformed)? {
        Declared::State(index) => at(&mut witness.states, step).entry(*index),
        Declared::Input(index) => at(&mut witness.inputs, step).entry(*index),
    };
    let value = fields.next().ok_or_else(malformed)?;
    let Some(address) = value
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    else {
        let bits = binary(value).ok_or_else(malformed)?;
        match values {
            Entry::Occupied(mut entry) => match entry.get_mut() {
                Data::Array(array) => Rc::make_mut(array).default = bits,
                data => *data = Data::Bits(bits),
            },
            Entry::Vacant(entry) => {
                entry.insert(Data::Bits(bits));
            }
        }
        return Ok(());
    };
    let address = binary(address).ok_or_else(malformed)?;
    let word = binary(fields.next().ok_or_else(malformed)?).ok_or_else(malformed)?;
    let entry = values.or_insert_with(|| Data::Bits(Bits::zero(word.width())));
    if let Data::Bits(default) = entry {
        *entry = Data::Array(Rc::new(Array::filled(default.clone())));
    }
    let Data::Array(array) = entry else {
        unreachable!("the entry is an array");
    };
    Rc::make_mut(array).words.insert(key(&address), word);
    Ok(())
}

fn number(text: &str) -> Result<usize, String> {
    text.parse()
        .map_err(|_| format!("`{text}` is not a number"))
}

/// The bits `text` gives, most significant first.
fn binary(text: &str) -> Option<Bits> {
    let width = u32::try_from(text.len()).ok().filter(|&width| width > 0)?;
    let mut words = vec![0u64; width.div_ceil(64) as usize];
    for (index, digit) in text.bytes().rev().enumerate() {
        match digit {
            b'0' => {}
            b'1' => words[index / 64] |= 1 << (index % 64),
            _ => return None,
        }
    }
    Some(Bits::from_words(width, &words))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(value: u64, width: u32) -> Data {
        Data::Bits(Bits::from_u64(value, width))
    }

    /// A layout that declares `states` states, then `inputs` inputs.
    fn lines(states: usize, inputs: usize) -> Layout {
        let states = (0..states).map(Declared::State);
        let inputs = (0..inputs).map(Declared::Input);
        Layout {
            states: states.chain(inputs).collect(),
        }
    }

    #[test]
    fn a_witness_gives_states_inputs_and_array_words() {
        let output = "sat\n\
                      b0\n\
                      #0\n\
                      0 0101 count@0\n\
                      2 [01] 11110000 mem@0\n\
                      2 [11] 00000001 mem@0\n\
                      3 1 port.enable@0\n\
                      @0\n\
                      #1\n\
                      3 0 port.enable@1\n\
                      4 101 @1\n\
                      @1\n\
                      .\n";
        let Ok(Answer::Reached(witness)) = parse(output, &lines(3, 2)) else {
            panic!("a run");
        };
        assert_eq!(witness.steps(), 2);
        assert_eq!(witness.state(0, 0, Sort::Bits(4)), bits(5, 4));
        assert_eq!(witness.state(0, 1, Sort::Bits(4)), bits(0, 4));
        assert_eq!(witness.input(0, 0, Sort::Bits(1)), bits(1, 1));
        assert_eq!(witness.input(1, 0, Sort::Bits(1)), bits(0, 1));
        assert_eq!(witness.input(1, 1, Sort::Bits(3)), bits(5, 3));

        let sort = Sort::Array {
            index: 2,
            element: 8,
        };
        let Data::Array(memory) = witness.state(0, 2, sort) else {
            panic!("an array");
        };
        assert_eq!(memory.default, Bits::zero(8));
        assert_eq!(memory.words[&1], Bits::from_u64(0b1111_0000, 8));
        assert_eq!(memory.words[&3], Bits::from_u64(1, 8));
    }

    #[test]
    fn a_plain_line_gives_every_other_word_of_an_array() {
        let output = "sat\n\
                      b0\n\
                      #0\n\
                      0 [10] 0101 stores@0\n\
                      0 [11] 0110 stores@0\n\
                      0 0011 stores@0\n\
                      1 1111 constant@0\n\
                      2 0001 first@0\n\
                      2 [00] 1000 first@0\n\
                      @0\n\
                      .\n";
        let Ok(Answer::Reached(witness)) = parse(output, &lines(3, 0)) else {
            panic!("a run");
        };
        let sort = Sort::Array {
            index: 2,
            element: 4,
        };
        let array = |index| match witness.state(0, index, sort) {
            Data::Array(array) => array,
            Data::Bits(_) => panic!("state {index} is an array"),
        };

        let stores = array(0);
        assert_eq!(stores.default, Bits::from_u64(0b0011, 4));
        assert_eq!(stores.words.len(), 2);
        assert_eq!(stores.words[&2], Bits::from_u64(0b0101, 4));
        assert_eq!(stores.words[&3], Bits::from_u64(0b0110, 4));

        let constant = array(1);
        assert_eq!(constant.default, Bits::from_u64(0b1111, 4));
        assert!(constant.words.is_empty());

        let first = array(2);
        assert_eq!(first.default, Bits::from_u64(0b0001, 4));
        assert_eq!(first.words[&0], Bits::from_u64(0b1000, 4));
    }

    #[test]
    fn positions_are_lines_of_the_layout() {
        let output = "sat\nb0\n#0\n0 01 a@0\n1 10 b@0\n2 1 c@0\n@0\n.\n";
        let layout = Layout {
            states: vec![Declared::State(1), Declared::Input(0), Declared::State(0)],
        };
        let Ok(Answer::Reached(witness)) = parse(output, &layout) else {
            panic!("a run");
        };
        assert_eq!(witness.state(0, 1, Sort::Bits(2)), bits(1, 2));
        assert_eq!(witness.input(0, 0, Sort::Bits(2)), bits(2, 2));
        assert_eq!(witness.state(0, 0, Sort::Bits(1)), bits(1, 1));
        assert!(parse(output, &lines(2, 0)).is_err());
    }

    #[test]
    fn bounded_model_checking_without_a_run_is_unreached() {
        assert!(matches!(
            parse("unknown\nb0\n", &lines(0, 0)),
            Ok(Answer::Unreached)
        ));
    }

    #[test]
    fn output_without_an_answer_is_an_error() {
        assert!(parse("Segmentation fault\n", &lines(0, 0)).is_err());
        assert!(parse("sat\nb0\n#0\n0 1 x@0\n", &lines(1, 0)).is_err());
        assert!(parse("sat\nb0\n@0\n0 1 x@0\n.\n", &lines(0, 1)).is_err());
    }
}
