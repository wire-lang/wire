use super::*;
use crate::ir::Init;
use crate::sim::{Observation, SimError, Simulator, Value};

#[test]
fn a_register_may_have_no_reset_value() {
    let design =
        lower_source("module M(d: u<8>) -> (q: u<8>) { reg r: u<8>; r.next = d; q = r; }").unwrap();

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
        module M() -> (y: bool) @Cold { reg r: bool = false; r.next = !r; y = r; }",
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
        let design = lower_source(&format!("module M(a: bool) -> (y: u<4>) {{ {body} }}")).unwrap();
        let mut simulator = Simulator::new(&design);
        assert_eq!(simulator.peek("y").unwrap(), Value::poison(4), "{body}");
    }

    assert_eq!(
        lower_error("module M(a: bool) -> (y: u<4>) { let t = dontcare; y = t; }"),
        ElabErrorKind::UnsizedValue
    );
}

#[test]
fn division_by_zero_is_poison() {
    let design = lower_source(
        "module M(a: u<8>, b: u<8>) -> (q: u<8>, r: u<8>) {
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
        "module M(d: u<4>) -> (y: u<8>) { reg r: u<4>; r.next = d; y = (r ++ d).reverse(); }",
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
        module M(v: bool, s: u<2>) -> (y: u<4>) {{
            reg r: bool; r.next = r;
            reg q: u<4> = 0; y = q;
            {body}
        }}"
    )
}

/// A module with an input `v: bool`, registers `r: bool` and `p: u<1>`
/// that hold poison, a memory `m` with async reads, and `body`, which drives `y`.
fn reading(body: &str) -> String {
    format!(
        "module M(v: bool) -> (y: u<4>) {{
            reg r: bool; r.next = r;
            reg p: u<1>; p.next = p;
            #[read(async)] mem m: [u<4>; 2] = [1, 2];
            {body}
        }}"
    )
}

/// `y` of `source` after one edge of its first domain with `inputs` held.
fn after_an_edge(source: &str, inputs: &[(&str, u64)]) -> Value {
    assert_eq!(observed(source, inputs, 1), None, "{source}");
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
    simulator.step(design.top().clocked_domains()[0]).unwrap();
    simulator.peek("y").unwrap()
}

fn four(value: u64) -> Value {
    Value::defined(Bits::from_u64(value, 4))
}

/// Four bits, those of `poison` poisoned.
fn partly(bits: u64, poison: u64) -> Value {
    Value {
        bits: Bits::from_u64(bits, 4),
        poison: Bits::from_u64(poison, 4),
    }
}

#[test]
fn poisoned_statement_conditions_poison_the_bits_that_differ() {
    for (body, expected) in [
        (
            "comb { q.next = 0; if r { q.next = 15; } }",
            Value::poison(4),
        ),
        ("comb { q.next = 1; if r { q.next = 2; } }", partly(0, 3)),
        (
            "comb { if r { q.next = 10; } else { q.next = 8; } }",
            partly(8, 2),
        ),
        (
            "comb { if r { q.next = 1; } else { q.next = 1; } }",
            four(1),
        ),
        ("comb { q.next = q; if r { q.next = 0; } }", four(0)),
    ] {
        let source = checked(body);
        assert_eq!(observed(&source, &[], 3), None, "{body}");
        assert_eq!(after_an_edge(&source, &[]), expected, "{body}");
    }

    let defined = checked("comb { q.next = 1; if v { q.next = 2; } }");
    assert_eq!(after_an_edge(&defined, &[("v", 1)]), four(2));

    // What neither branch assigns keeps its value.
    let other =
        checked("reg k: bool = false; comb { q.next = 5; k.next = k; if r { k.next = !k; } }");
    assert_eq!(after_an_edge(&other, &[]), four(5));
}

#[test]
fn poisoned_expressions_poison_the_bits_that_differ() {
    for (body, expected) in [
        ("q.next = if r { 0 } else { 15 };", Value::poison(4)),
        ("q.next = if r { 10 } else { 8 };", partly(8, 2)),
        ("q.next = if r { 5 } else { 5 };", four(5)),
        ("q.next = match r { true => 1, false => 2 };", partly(0, 3)),
        ("q.next = match s { 0 if r => 1, _ => 2 };", partly(0, 3)),
        (
            "const K: u<2> = 1; q.next = match K { 1 if r => 1, _ => 2 };",
            partly(0, 3),
        ),
        ("comb { q.next = if r { 1 } else { 2 }; }", partly(0, 3)),
        // Every arm of a chain counts, not only two of them.
        (
            "let t: u<2> = if r { 0 } else { 3 };
            q.next = match t { 0 => 9, 1 => 9, 2 => 13, _ => 9 };",
            partly(9, 4),
        ),
        // Arms that agree on a poisoned bit leave it poison.
        (
            "let t: u<4> = dontcare;
            q.next = if r { t & 3 } else { t & 3 };",
            partly(0, 3),
        ),
    ] {
        let source = checked(body);
        assert_eq!(observed(&source, &[], 3), None, "{body}");

        let design = lower_source(&source).unwrap();
        let mut simulator = Simulator::new(&design);
        simulator.step(design.top().clocked_domains()[0]).unwrap();
        assert_eq!(simulator.peek("y").unwrap(), expected, "{body}");
    }

    // A defined condition passes on only the poison of the arm it selects.
    let selected = checked("q.next = if v { 1 } else if r { 2 } else { 3 };");
    let design = lower_source(&selected).unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("v", Bits::from_bool(true)).unwrap();
    simulator.step(design.top().clocked_domains()[0]).unwrap();
    assert_eq!(
        simulator.peek("y").unwrap(),
        Value::defined(Bits::from_u64(1, 4))
    );
}

#[test]
fn poison_from_an_expression_passes_through_a_statement() {
    let masked = checked(
        "let t: u<4> = match r { true => 1, false => 2 };
        q.next = if v { t } else { 0 };",
    );
    assert_eq!(after_an_edge(&masked, &[("v", 0)]), four(0));

    let tested = checked(
        "let t: u<4> = if r { 1 } else { 2 };
        comb { q.next = 0; if t == 1 { q.next = 1; } }",
    );
    assert_eq!(after_an_edge(&tested, &[]), partly(0, 1));
}

#[test]
fn a_poisoned_read_address_makes_the_read_poison() {
    for body in [
        "y = m.read(p);",
        "let a: u<1> = if r { 1 } else { 0 }; y = m.read(a);",
        "let t = m.read(p); y = if v { t } else { 0 };",
        "y = if v { m.read(p) } else { 0 };",
    ] {
        let source = reading(body);
        assert_eq!(observed(&source, &[("v", 1)], 4), None, "{body}");

        let design = lower_source(&source).unwrap();
        let mut simulator = Simulator::new(&design);
        simulator.set("v", Bits::from_bool(true)).unwrap();
        assert_eq!(simulator.peek("y").unwrap(), Value::poison(4), "{body}");
    }

    // A read that runs every cycle and is not selected leaves `y` defined.
    let unused = reading("let t = m.read(p); y = if v { t } else { 0 };");
    assert_eq!(observed(&unused, &[("v", 0)], 4), None);
    let design = lower_source(&unused).unwrap();
    let mut simulator = Simulator::new(&design);
    assert_eq!(
        simulator.peek("y").unwrap(),
        Value::defined(Bits::from_u64(0, 4))
    );
}

#[test]
fn one_poisoned_address_bit_makes_the_whole_read_poison() {
    // Every word `p ++ a` can address holds the same value.
    let design = lower_source(
        "module M(a: u<1>) -> (y: u<4>) {
            reg p: u<1>; p.next = p;
            #[read(async)] mem m: [u<4>; 4] = [5, 5, 5, 5];
            y = m.read(p ++ a);
        }",
    )
    .unwrap();
    let mut simulator = Simulator::new(&design);
    assert_eq!(simulator.peek("y").unwrap(), Value::poison(4));
}

#[test]
fn a_poisoned_condition_matters_only_where_it_runs() {
    let nested = checked("comb { q.next = 0; if v { if r { q.next = 1; } } }");
    assert_eq!(after_an_edge(&nested, &[("v", 0)]), four(0));
    assert_eq!(after_an_edge(&nested, &[("v", 1)]), partly(0, 1));

    let otherwise =
        checked("comb { if v { q.next = 3; } else if r { q.next = 1; } else { q.next = 2; } }");
    assert_eq!(after_an_edge(&otherwise, &[("v", 1)]), four(3));
    assert_eq!(after_an_edge(&otherwise, &[("v", 0)]), partly(0, 3));
}

#[test]
fn match_arms_are_poison_where_a_bit_their_patterns_compare_is() {
    let scrutinee = checked(
        "let x: u<2> = if v { s } else { dontcare };
        comb { match x { 0 => { q.next = 1; } 1 => { q.next = 2; } _ => { q.next = 3; } } }",
    );
    assert_eq!(after_an_edge(&scrutinee, &[("v", 1)]), four(1));
    assert_eq!(after_an_edge(&scrutinee, &[("v", 0)]), partly(0, 3));

    // `Some(_)` compares only the tag, so a poisoned payload changes nothing.
    let payload = checked(
        "let o: Opt = if v { Opt::Some(dontcare) } else { Opt::None };
        comb { match o { Opt::Some(_) => { q.next = 1; } Opt::None => { q.next = 2; } } }",
    );
    assert_eq!(after_an_edge(&payload, &[("v", 1)]), four(1));

    let compared = checked(
        "let o: Opt = Opt::Some(dontcare);
        comb { match o { Opt::Some(3) => { q.next = 1; } _ => { q.next = 2; } } }",
    );
    assert_eq!(after_an_edge(&compared, &[]), partly(0, 3));

    let comb = checked("comb { match r { true => { q.next = 1; } false => { q.next = 2; } } }");
    assert_eq!(after_an_edge(&comb, &[]), partly(0, 3));
}

#[test]
fn guards_pass_on_poison_where_their_pattern_matches() {
    let guarded = checked("comb { q.next = 0; match s { 0 if r => { q.next = 1; } _ => {} } }");
    assert_eq!(after_an_edge(&guarded, &[("s", 1)]), four(0));
    assert_eq!(after_an_edge(&guarded, &[("s", 0)]), partly(0, 1));

    // A false guard lets the later arms run.
    let later = checked(
        "comb { match s { 0 if v => { q.next = 1; } 0 if r => { q.next = 2; } _ => { q.next = 3; } } }",
    );
    assert_eq!(after_an_edge(&later, &[("s", 0), ("v", 1)]), four(1));
    assert_eq!(after_an_edge(&later, &[("s", 0), ("v", 0)]), partly(2, 1));

    // In a generate `match`, a guard that reads hardware is an alternative.
    let generate = checked(
        "const K: u<2> = 1;
        comb { match K { 1 if v => { q.next = 1; } 1 if r => { q.next = 2; } _ => { q.next = 3; } } }",
    );
    assert_eq!(after_an_edge(&generate, &[("v", 1)]), four(1));
    assert_eq!(after_an_edge(&generate, &[("v", 0)]), partly(2, 1));
}

#[test]
fn arms_after_one_that_takes_every_value_do_not_run() {
    let comb = checked("comb { match s { _ => { q.next = 1; } 0 if r => { q.next = 2; } } }");
    assert_eq!(after_an_edge(&comb, &[("s", 0)]), four(1));
}

#[test]
fn assertions_under_a_poisoned_condition_stop_unless_they_hold() {
    // The first edge's result, with `v` and `s` set.
    let step = |source: &str, v: bool, s: u64| {
        let design = lower_source(source).unwrap();
        let mut simulator = Simulator::new(&design);
        simulator.set("v", Bits::from_bool(v)).unwrap();
        simulator.set("s", Bits::from_u64(s, 2)).unwrap();
        simulator.step(design.top().clocked_domains()[0])
    };
    let expression = |condition: &str| {
        checked(&format!(
            "let t: u<4> = if {condition} {{ assert v, \"v holds\"; 1 }} else {{ 2 }}; q.next = t;"
        ))
    };
    let statement = |condition: &str| {
        checked(&format!(
            "comb {{ q.next = 0; if {condition} {{ assert v, \"v holds\"; }} }}"
        ))
    };

    for form in [expression, statement] {
        // Whether it runs is poison.
        let error = step(&form("r"), false, 0).unwrap_err();
        assert_eq!(
            error.to_string(),
            "whether this `assert` runs is poison at 0 ps, in cycle 0 of `Sys`: v holds"
        );
        assert!(step(&form("r"), true, 0).is_ok());

        // A defined condition decides it, whatever the poisoned one is.
        assert!(step(&form("r && s == 1"), false, 0).is_ok());
        let error = step(&form("r || s == 0"), false, 0).unwrap_err();
        assert!(matches!(error, SimError::AssertionFailed { .. }));

        let error = step(&form("s == 0"), false, 0).unwrap_err();
        assert!(matches!(error, SimError::AssertionFailed { .. }));
        assert!(step(&form("s == 0"), false, 1).is_ok());
    }

    // An enclosing condition is defined and selects the other branch.
    let nested = checked("comb { q.next = 0; if r { if s == 1 { assert v, \"v holds\"; } } }");
    assert!(step(&nested, false, 0).is_ok());
    let error = step(&nested, false, 1).unwrap_err();
    assert_eq!(
        error.to_string(),
        "whether this `assert` runs is poison at 0 ps, in cycle 0 of `Sys`: v holds"
    );

    // A `cover` under a poisoned condition is not hit.
    let cover = checked("comb { q.next = 0; if r { cover v; } }");
    assert!(step(&cover, true, 0).is_ok());
}

#[test]
fn compiler_built_multiplexers_are_not_observed() {
    let source = "module M() -> (y: Index<5>) {
        reg i: Index<5>; i.next = i;
        reg q: Index<5> = 0; q.next = i +% 1;
        y = q;
    }";
    assert_eq!(observed(source, &[], 4), None);
}

#[test]
fn observation_waits_for_reset_to_release() {
    let source = "domain D { clock: clk, reset: rst sync high }
        module M(v: bool) -> (y: u<4>) @D {
            reg r: bool; r.next = r;
            mem m: [u<4>; 2] = [1, 2];
            comb { if r { m.write(0, 3); } }
            y = m.read(0);
        }";
    let design = lower_source(source).unwrap();
    let domain = design.top().clocked_domains()[0];
    let mut simulator = Simulator::new(&design);
    simulator.reset(domain, 3).unwrap();
    let Err(error) = simulator.step(domain) else {
        panic!("the write enable is poison after reset");
    };
    assert_eq!(
        error.to_string(),
        "the write enable is poison at 30000 ps, in cycle 3 of `D`"
    );
}

#[test]
fn a_write_enable_that_a_poisoned_select_does_not_change_is_defined() {
    let writing = |ours: &str| {
        format!(
            "module M(v: bool) -> (y: u<4>) {{
                reg r: bool; r.next = r;
                #[read(async)] mem m: [u<4>; 2] = [1, 2];
                let we = if r {{ {ours} }} else {{ v }};
                comb {{ if we {{ m.write(0, 7); }} }}
                y = m.read(0);
            }}"
        )
    };

    assert_eq!(after_an_edge(&writing("false"), &[("v", 0)]), four(1));
    assert_eq!(after_an_edge(&writing("true"), &[("v", 1)]), four(7));

    let source = writing("false");
    let (what, _, cycle) = observed(&source, &[("v", 1)], 3).expect("the enable is poison");
    assert_eq!((what, cycle), (Observation::WriteEnable, 0));
}
