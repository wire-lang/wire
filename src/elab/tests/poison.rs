use super::*;
use crate::ir::Init;
use crate::sim::{Simulator, Value};

#[test]
fn a_register_may_have_no_reset_value() {
    let design =
        lower_source("module M(d: in u<8>) -> (q: out u<8>) { reg r: u<8>; r.next = d; q = r; }")
            .unwrap();

    let registers: Vec<NodeKind> = design
        .top()
        .nodes
        .iter()
        .map(|node| node.kind)
        .filter(|kind| matches!(kind, NodeKind::Reg { .. }))
        .collect();
    assert!(
        matches!(registers[..], [NodeKind::Reg { init: None, .. }]),
        "{registers:?}"
    );
}

#[test]
fn init_unknown_is_a_domain_setting() {
    let design = lower_source(
        "domain Cold { clock: clk, reset: rst sync high, init: unknown }
        module M() -> (y: out bool) @Cold { reg r: bool = false; r.next = !r; y = r; }",
    )
    .unwrap();

    assert_eq!(design.domains[1].init, Init::Unknown);
    assert_eq!(design.domains[0].init, Init::Defined);
}

#[test]
fn dontcare_takes_the_expected_type() {
    for body in [
        "y = dontcare;",
        "let t: u<4> = dontcare; y = t;",
        "y = if a { 3 } else { dontcare };",
        "comb { y = dontcare; }",
    ] {
        let design = lower_source(&format!(
            "module M(a: in bool) -> (y: out u<4>) {{ {body} }}"
        ))
        .unwrap();
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.peek("y").unwrap(), Value::poison(4), "{body}");
    }

    assert_eq!(
        lower_error("module M(a: in bool) -> (y: out u<4>) { let t = dontcare; y = t; }"),
        ElabErrorKind::UnsizedValue
    );
}

#[test]
fn division_by_zero_is_poison() {
    let design = lower_source(
        "module M(a: in u<8>, b: in u<8>) -> (q: out u<8>, r: out u<8>) {
            const Z: u<8> = 0;
            q = a / b;
            r = a % Z;
        }",
    )
    .unwrap();
    let mut simulator = Simulator::new(&design);

    simulator.set("a", Bits::from_u64(10, 8)).unwrap();
    simulator.set("b", Bits::from_u64(0, 8)).unwrap();
    assert_eq!(simulator.peek("q").unwrap(), Value::poison(8));
    assert_eq!(simulator.peek("r").unwrap(), Value::poison(8));

    simulator.set("b", Bits::from_u64(3, 8)).unwrap();
    assert_eq!(
        simulator.peek("q").unwrap(),
        Value::defined(Bits::from_u64(3, 8))
    );
    assert_eq!(simulator.peek("r").unwrap(), Value::poison(8));
}

#[test]
fn reverse_carries_poison_bit_for_bit() {
    let design = lower_source(
        "module M(d: in u<4>) -> (y: out u<8>) { reg r: u<4>; r.next = d; y = (r ++ d).reverse(); }",
    )
    .unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("d", Bits::from_u64(0b0011, 4)).unwrap();
    assert_eq!(
        simulator.peek("y").unwrap(),
        Value {
            bits: Bits::from_u64(0b1100_0000, 8),
            poison: Bits::from_u64(0b0000_1111, 8),
        }
    );
}
