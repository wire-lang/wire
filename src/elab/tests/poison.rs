use super::*;
use crate::ir::Init;
use crate::sim::{Observation, SimError, Simulator, Value};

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

/// What stops the simulation of `source` with `inputs` held within `edges`
/// edges of its first domain: the observation, the text its span covers and
/// the cycle. `None` if nothing does.
fn observed<'s>(
    source: &'s str,
    inputs: &[(&str, u64)],
    edges: usize,
) -> Option<(Observation, &'s str, u64)> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    for &(name, value) in inputs {
        let port = design
            .top()
            .inputs
            .iter()
            .find(|port| port.name.as_str() == name);
        let width = port.expect("an input of the top").width;
        simulator.set(name, Bits::from_u64(value, width)).unwrap();
    }
    let domain = design.top().clocked_domains()[0];
    for _ in 0..edges {
        if let Err(SimError::PoisonObserved {
            what, span, cycle, ..
        }) = simulator.step(domain)
        {
            return Some((what, &source[span.start as usize..span.end as usize], cycle));
        }
    }
    None
}

/// A module with inputs `v: bool` and `s: u<2>`, a register `r: bool`
/// that holds poison, and `body`, which drives `q` from the next edge on.
fn checked(body: &str) -> String {
    format!(
        "enum Opt {{ Some(u<4>), None }}
        module M(v: in bool, s: in u<2>) -> (y: out u<4>) {{
            reg r: bool; r.next = r;
            reg q: u<4> = 0; y = q;
            {body}
        }}"
    )
}

#[test]
fn poisoned_conditions_stop_the_simulation() {
    let source = checked("q.next = if r { 1 } else { 2 };");
    assert_eq!(
        observed(&source, &[], 3),
        Some((Observation::Condition, "r", 0))
    );

    let design = lower_source(&source).unwrap();
    let mut simulator = Simulator::new(&design);
    let error = simulator
        .step(design.top().clocked_domains()[0])
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the condition is poison at 0 ps, in cycle 0 of `Sys`"
    );

    let comb = checked("comb { q.next = 1; if r { q.next = 2; } }");
    assert_eq!(
        observed(&comb, &[], 3),
        Some((Observation::Condition, "r", 0))
    );
}

#[test]
fn conditions_are_observed_only_where_they_run() {
    let nested = checked("q.next = if v { if r { 1 } else { 2 } } else { 3 };");
    assert_eq!(observed(&nested, &[("v", 0)], 4), None);
    assert_eq!(
        observed(&nested, &[("v", 1)], 4),
        Some((Observation::Condition, "r", 0))
    );

    let otherwise = checked("q.next = if v { 3 } else if r { 1 } else { 2 };");
    assert_eq!(observed(&otherwise, &[("v", 1)], 4), None);
    assert!(observed(&otherwise, &[("v", 0)], 4).is_some());

    let comb = checked("comb { q.next = 0; if v { if r { q.next = 1; } } }");
    assert_eq!(observed(&comb, &[("v", 0)], 4), None);
    assert!(observed(&comb, &[("v", 1)], 4).is_some());

    // A `let` runs where it is declared, not where it is read.
    let lazy = checked("let t: u<4> = if r { 1 } else { 2 }; q.next = if v { t } else { 0 };");
    assert_eq!(
        observed(&lazy, &[("v", 0)], 4),
        Some((Observation::Condition, "r", 0))
    );

    // A function body runs where it is called.
    let called = "fn pick(c: bool) -> u<4> { if c { 1 } else { 2 } }
        module M(v: in bool) -> (y: out u<4>) {
            reg r: bool; r.next = r;
            reg q: u<4> = 0; y = q;
            q.next = if v { pick(r) } else { 0 };
        }";
    assert_eq!(observed(called, &[("v", 0)], 4), None);
    assert_eq!(
        observed(called, &[("v", 1)], 4),
        Some((Observation::Condition, "c", 0))
    );
}

#[test]
fn match_arms_observe_what_their_patterns_test() {
    let scrutinee = checked(
        "let x: u<2> = if v { s } else { dontcare };
        q.next = match x { 0 => 1, 1 => 2, _ => 3 };",
    );
    assert_eq!(observed(&scrutinee, &[("v", 1)], 4), None);
    assert_eq!(
        observed(&scrutinee, &[("v", 0)], 4),
        Some((Observation::Test, "0", 0))
    );

    // `Some(_)` compares only the tag, so a poisoned payload is not observed.
    let payload = checked(
        "let o: Opt = if v { Opt::Some(dontcare) } else { Opt::None };
        q.next = match o { Opt::Some(_) => 1, Opt::None => 2 };",
    );
    assert_eq!(observed(&payload, &[("v", 1)], 4), None);

    let compared = checked(
        "let o: Opt = Opt::Some(dontcare);
        q.next = match o { Opt::Some(3) => 1, _ => 2 };",
    );
    assert_eq!(
        observed(&compared, &[], 4),
        Some((Observation::Test, "Opt::Some(3)", 0))
    );

    let comb = checked("comb { match r { true => { q.next = 1; } false => { q.next = 2; } } }");
    assert_eq!(
        observed(&comb, &[], 4),
        Some((Observation::Test, "true", 0))
    );
}

#[test]
fn guards_are_observed_where_their_pattern_matches() {
    let guarded = checked("q.next = match s { 0 if r => 1, _ => 2 };");
    assert_eq!(observed(&guarded, &[("s", 1)], 4), None);
    assert_eq!(
        observed(&guarded, &[("s", 0)], 4),
        Some((Observation::Guard, "r", 0))
    );

    // A false guard lets the later arms run.
    let later = checked("q.next = match s { 0 if v => 1, 0 if r => 2, _ => 3 };");
    assert_eq!(observed(&later, &[("s", 0), ("v", 1)], 4), None);
    assert_eq!(
        observed(&later, &[("s", 0), ("v", 0)], 4),
        Some((Observation::Guard, "r", 0))
    );

    let comb = checked("comb { q.next = 0; match s { 0 if r => { q.next = 1; } _ => {} } }");
    assert_eq!(observed(&comb, &[("s", 2)], 4), None);
    assert!(observed(&comb, &[("s", 0)], 4).is_some());

    // In a generate `match`, a guard that reads hardware is an alternative.
    let generate = checked(
        "const K: u<2> = 1;
        q.next = match K { 1 if v => 1, 1 if r => 2, _ => 3 };",
    );
    assert_eq!(observed(&generate, &[("v", 1)], 4), None);
    assert_eq!(
        observed(&generate, &[("v", 0)], 4),
        Some((Observation::Guard, "r", 0))
    );
}

#[test]
fn arms_after_one_that_takes_every_value_are_not_observed() {
    let expression = checked("q.next = match s { _ => 1, 0 if r => 2 };");
    assert_eq!(observed(&expression, &[("s", 0)], 4), None);

    let comb = checked("comb { match s { _ => { q.next = 1; } 0 if r => { q.next = 2; } } }");
    assert_eq!(observed(&comb, &[("s", 0)], 4), None);
}

#[test]
fn compiler_built_multiplexers_are_not_observed() {
    let source = "module M() -> (y: out Index<5>) {
        reg i: Index<5>; i.next = i;
        reg q: Index<5> = 0; q.next = i +% 1;
        y = q;
    }";
    assert_eq!(observed(source, &[], 4), None);
}

#[test]
fn observation_waits_for_reset_to_release() {
    let source = "domain D { clock: clk, reset: rst sync high }
        module M(v: in bool) -> (y: out u<4>) @D {
            reg r: bool; r.next = r;
            reg q: u<4> = 0; q.next = if r { 1 } else { 2 }; y = q;
        }";
    let design = lower_source(source).unwrap();
    let domain = design.top().clocked_domains()[0];
    let mut simulator = Simulator::new(&design);
    simulator.reset(domain, 3).unwrap();
    let Err(SimError::PoisonObserved { cycle, time, .. }) = simulator.step(domain) else {
        panic!("the condition is poison after reset");
    };
    assert_eq!((cycle, time), (3, 30_000));
}

#[test]
fn values_without_a_domain_are_observed_at_every_edge() {
    let source = "module M() -> (y: out u<4>) {
        reg q: u<4> = 0; q.next = if dontcare { 1 } else { 2 }; y = q;
    }";
    assert_eq!(
        observed(source, &[], 1),
        Some((Observation::Condition, "dontcare", 0))
    );
}
