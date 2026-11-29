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
