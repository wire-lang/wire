use super::*;
use crate::sim::{Observation, SimError, Simulator, Value};

/// A module whose memory `m` holds words of two `u<4>` elements, with
/// inputs `we`, `wa`, `wd`, `wm` (the mask's bits) and `ra`, output
/// `y: u<8>`, and `body`.
fn program(body: &str) -> String {
    format!(
        "type W = [u<4>; 2];
        type K = [bool; 2];
        module M(we: in bool, wa: in u<2>, wd: in u<8>, wm: in u<2>, ra: in u<2>) -> (y: out u<8>) {{
            {body}
        }}"
    )
}

/// `y` before each of the edges, with the inputs `[we, wa, wd, wm, ra]` of
/// each step held for its edge.
fn run(source: &str, steps: &[[u64; 5]]) -> Vec<Value> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];
    steps
        .iter()
        .map(|step| {
            set(&mut simulator, *step);
            let y = simulator.peek("y").unwrap();
            simulator.step(domain).unwrap();
            y
        })
        .collect()
}

fn set(simulator: &mut Simulator, [we, wa, wd, wm, ra]: [u64; 5]) {
    let inputs = [("we", we, 1), ("wa", wa, 2), ("wd", wd, 8), ("wm", wm, 2)];
    for (name, value, width) in inputs.into_iter().chain([("ra", ra, 2)]) {
        simulator.set(name, Bits::from_u64(value, width)).unwrap();
    }
}

fn defined(value: u64) -> Value {
    Value::defined(Bits::from_u64(value, 8))
}

/// `y` with its low element poison and its high element `high`.
fn low_poison(high: u64) -> Value {
    Value {
        bits: Bits::from_u64(high << 4, 8),
        poison: Bits::from_u64(0x0f, 8),
    }
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

const ASYNC: &str = "#[read(async)] mem m: [W; 4] = [[1, 2], [3, 4], [5, 6], [7, 8]];";

#[test]
fn a_masked_write_writes_the_elements_its_mask_selects() {
    let source = program(&format!(
        "{ASYNC}
        comb {{ if we {{ m.write(wa, W::from_bits(wd), K::from_bits(wm)); }} }}
        y = m.read(ra).bits();"
    ));
    let steps = [
        [1, 0, 0xab, 0b01, 0],
        [1, 0, 0xcd, 0b10, 0],
        [1, 0, 0xef, 0b00, 0],
        [0, 0, 0x99, 0b11, 0],
        [1, 1, 0x99, 0b11, 1],
        [0, 0, 0, 0, 1],
    ];
    let values = run(&source, &steps);
    let expected = [0x21, 0x2b, 0xcb, 0xcb, 0x43, 0x99];
    assert_eq!(values, expected.map(defined));
}

#[test]
fn a_masked_write_at_module_level_writes_every_cycle() {
    let source = program(&format!(
        "{ASYNC}
        m.write(wa, W::from_bits(wd), K::from_bits(wm));
        y = m.read(ra).bits();"
    ));
    let steps = [
        [0, 2, 0xab, 0b10, 2],
        [0, 2, 0xcd, 0b01, 2],
        [0, 0, 0, 0, 2],
    ];
    assert_eq!(run(&source, &steps), [0x65, 0xa5, 0xad].map(defined));

    // A constant mask is a constant enable for each element.
    let constant = program(&format!(
        "{ASYNC}
        m.write(wa, W::from_bits(wd), [false, true]);
        y = m.read(ra).bits();"
    ));
    let steps = [[0, 3, 0xab, 0, 3], [0, 3, 0, 0, 3]];
    assert_eq!(run(&constant, &steps), [0x87, 0xa7].map(defined));
}

#[test]
fn a_masked_write_is_one_port_per_element() {
    let source = program(&format!(
        "{ASYNC}
        comb {{ if we {{ m.write(wa, W::from_bits(wd), K::from_bits(wm)); }} }}
        m.write(ra, W::from_bits(wd));
        y = m.read(ra).bits();"
    ));
    let design = lower_source(&source).unwrap();
    let top = design.top();
    let writes = &top.memories[0].writes;
    let parts: Vec<(u32, u32)> = writes
        .iter()
        .map(|port| (port.lo, top.node(port.data).width))
        .collect();
    assert_eq!(parts, [(0, 4), (4, 4), (0, 8)]);
    assert_ne!(writes[0].enable, writes[1].enable);
}

#[test]
fn elements_may_be_arrays_and_structs() {
    let nested = "type E = [u<2>; 2];
        type EE = [E; 2];
        type K = [bool; 2];
        module M(wd: in u<8>, wm: in u<2>, ra: in u<1>) -> (y: out u<8>) {
            #[read(async)] mem m: [[E; 2]; 2] = [[[0, 0], [0, 0]], [[0, 0], [0, 0]]];
            m.write(0, EE::from_bits(wd), K::from_bits(wm));
            y = m.read(ra).bits();
        }";
    let design = lower_source(nested).unwrap();
    let writes = &design.top().memories[0].writes;
    assert_eq!(
        writes.iter().map(|port| port.lo).collect::<Vec<_>>(),
        [0, 4]
    );

    let structs = "struct P { a: u<3>, b: bool }
        type Two = [P; 2];
        type K = [bool; 2];
        module M(we: in bool, wm: in u<2>) -> (y: out u<8>) {
            #[read(async)] mem m: [Two; 1] = [[P { a: 1, b: false }, P { a: 2, b: true }]];
            m.write(0, [P { a: 7, b: true }, P { a: 5, b: false }], K::from_bits(wm));
            y = m.read(0).bits();
        }";
    let design = lower_source(structs).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];
    simulator.set("wm", Bits::from_u64(0b10, 2)).unwrap();
    simulator.step(domain).unwrap();
    // Element 1, `P { a: 5, b: false }`, is `1010`, above element 0, `0010`.
    assert_eq!(simulator.peek("y").unwrap(), defined(0b1010_0010));
}

#[test]
fn a_memory_of_one_word_takes_masked_writes() {
    let source = program(
        "#[read(async)] mem m: [W; 1] = [[1, 2]];
        m.write(0, W::from_bits(wd), K::from_bits(wm));
        y = m.read(0).bits();",
    );
    let steps = [[0, 0, 0xab, 0b10, 0], [0, 0, 0, 0, 0]];
    assert_eq!(run(&source, &steps), [0x21, 0xa1].map(defined));
}

#[test]
fn writes_conflict_only_on_the_elements_both_write() {
    let source = program(&format!(
        "{ASYNC}
        m.write(wa, W::from_bits(wd), [true, false]);
        comb {{ if we {{ m.write(0, W::from_bits(0x5a), K::from_bits(wm)); }} }}
        y = m.read(ra).bits();"
    ));
    // The first write runs every cycle, so the low element follows `wd`. The
    // second writes the high element, then both, which poisons the low one.
    let steps = [
        [1, 0, 0x33, 0b10, 0],
        [0, 0, 0x34, 0, 0],
        [1, 0, 0x35, 0b11, 0],
        [0, 0, 0, 0, 0],
    ];
    let values = run(&source, &steps);
    assert_eq!(
        values,
        [defined(0x21), defined(0x53), defined(0x54), low_poison(5)]
    );
}

#[test]
fn a_sync_read_with_new_sees_the_word_after_the_write() {
    for (policy, expected) in [("old", 0x21), ("new", 0x2b)] {
        let source = program(&format!(
            "#[read(sync), read_during_write({policy})] mem m: [W; 4] = [[1, 2], [3, 4], [5, 6], [7, 8]];
            comb {{ if we {{ m.write(wa, W::from_bits(wd), K::from_bits(wm)); }} }}
            y = m.read(ra).bits();"
        ));
        let values = run(&source, &[[1, 0, 0xab, 0b01, 0], [0, 0, 0, 0, 0]]);
        assert_eq!(values[1], defined(expected), "{policy}");
    }
}

/// What stops `source` within three edges with the inputs held, and the
/// text its span covers.
fn observation(source: &str, inputs: [u64; 5]) -> Option<(Observation, &str)> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    set(&mut simulator, inputs);
    let domain = design.top().clocked_domains()[0];
    for _ in 0..3 {
        if let Err(SimError::PoisonObserved { what, span, .. }) = simulator.step(domain) {
            return Some((what, &source[span.start as usize..span.end as usize]));
        }
    }
    None
}

#[test]
fn a_poisoned_mask_bit_is_a_poisoned_enable_where_the_write_runs() {
    // `r` holds poison: it has no reset value and is never written.
    let source = program(&format!(
        "reg r: bool; r.next = r; {ASYNC}
        comb {{ if we {{ m.write(wa, W::from_bits(wd), [r, true]); }} }}
        y = m.read(ra).bits();"
    ));
    assert_eq!(observation(&source, [0, 0, 0, 0, 0]), None);
    assert_eq!(
        observation(&source, [1, 0, 0, 0, 0]),
        Some((
            Observation::WriteEnable,
            "m.write(wa, W::from_bits(wd), [r, true])"
        ))
    );
}

#[test]
fn a_poisoned_mask_bit_in_reset_poisons_its_element() {
    let source = "type W = [u<4>; 2];
        domain D { clock: clk, reset: rst sync high }
        module M(wd: in u<8>) -> (y: out u<8>) @D {
            reg r: bool; r.next = r;
            #[read(async)] mem m: [W; 1] = [[1, 2]];
            m.write(0, W::from_bits(wd), [r, true]);
            y = m.read(0).bits();
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("wd", Bits::from_u64(0xab, 8)).unwrap();
    simulator
        .reset(design.top().clocked_domains()[0], 1)
        .unwrap();
    assert_eq!(simulator.peek("y").unwrap(), low_poison(0xa));
}

#[test]
fn masked_writes_are_checked() {
    let scalar = "module M(wd: in u<8>, wm: in u<2>) -> (y: out u<8>) {
            mem m: [u<8>; 4];
            m.write(0, wd, [true, false]);
            y = m.read(0);
        }";
    let error = lower_source(scalar).unwrap_err();
    assert_eq!(
        error.kind,
        ElabErrorKind::InvalidMemoryType {
            ty: Ty::U(8),
            masked: true
        }
    );
    assert_eq!(
        error.message,
        "a masked write needs words that are arrays `[T; K]`, found u<8>"
    );
    assert_eq!(error_text(scalar), "[true, false]");
    let labels: Vec<(&str, &str)> = error
        .labels
        .iter()
        .map(|(span, text)| {
            (
                &scalar[span.start as usize..span.end as usize],
                text.as_str(),
            )
        })
        .collect();
    assert_eq!(labels, [("[u<8>; 4]", "the words of `m`")]);

    let integer = program(&format!(
        "{ASYNC} m.write(wa, W::from_bits(wd), wm); y = m.read(ra).bits();"
    ));
    let error = lower_source(&integer).unwrap_err();
    assert!(matches!(error.kind, ElabErrorKind::TypeMismatch { .. }));
    assert_eq!(error.message, "expected [bool; 2], found u<2>");
    assert_eq!(error_text(&integer), "wm");

    let short = program(&format!(
        "{ASYNC} m.write(wa, W::from_bits(wd), [true, false, true]); y = m.read(ra).bits();"
    ));
    let error = lower_source(&short).unwrap_err();
    assert!(matches!(error.kind, ElabErrorKind::TypeMismatch { .. }));
    assert_eq!(error.message, "expected [bool; 2], found [bool; 3]");
    assert_eq!(error_text(&short), "[true, false, true]");

    let four = program(&format!(
        "{ASYNC} m.write(wa, W::from_bits(wd), K::from_bits(wm), true); y = 0;"
    ));
    assert_eq!(
        lower_error(&four),
        ElabErrorKind::ArgumentCount {
            callee: Symbol::from("write"),
            expected: 3,
            found: 4
        }
    );
    assert_eq!(
        error_text(&four),
        "m.write(wa, W::from_bits(wd), K::from_bits(wm), true)"
    );

    let domain = "type W = [u<4>; 2];
        domain A { clock: a }
        domain B { clock: b }
        module M(wd: in u<8> @A, wm: in [bool; 2] @B) -> (y: out u<8> @A) @A {
            #[read(async)] mem m: [W; 1];
            m.write(0, W::from_bits(wd), wm);
            y = m.read(0).bits();
        }";
    assert!(matches!(
        lower_error(domain),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(domain), "m.write(0, W::from_bits(wd), wm)");
}
