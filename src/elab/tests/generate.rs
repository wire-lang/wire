use super::*;
use crate::elab::error::DomainClash;
use crate::verilog::emit_verilog;

const SHIFT: &str = "module Shift<const N: uint>(d: in u<8>) -> (q: out u<8>) {
    let taps: [u<8>; N + 1];
    taps[0] = d;
    for i in 0..N {
        reg r: u<8> = 0;
        r.next = taps[i];
        taps[i + 1] = r;
    }
    q = taps[N];
}";

const CHAIN: &str = "module Chain<const N: uint>(d: in u<8>) -> (q: out u<8>) {
    if N == 0 { q = d; } else { reg r: u<8> = 0; r.next = d; q = Chain::<N - 1>(r); }
}";

/// `module`, instantiated by a top module as `instance` between `d` and `q`.
fn delay(module: &str, instance: &str) -> String {
    format!(
        "{module}
        #[top]
        module Top(d: in u<8>) -> (q: out u<8>) {{ q = {instance}(d); }}"
    )
}

/// The outputs of each step of `source` with one input, given `inputs` in turn.
fn run(source: &str, inputs: &[u64]) -> Vec<u64> {
    let design = lower_source(source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    inputs
        .iter()
        .map(|&input| step_u64(&mut simulator, &[input])[0])
        .collect()
}

fn verilog(source: &str) -> String {
    emit_verilog(&lower_source(source).unwrap())
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

/// The labels of `source`'s error, each with the text it points at.
fn labels(source: &str) -> Vec<(&str, String)> {
    let error = lower_source(source).unwrap_err();
    error
        .labels
        .into_iter()
        .map(|(span, label)| (&source[span.start as usize..span.end as usize], label))
        .collect()
}

#[test]
fn a_shift_chain_delays_by_its_length() {
    let source = delay(SHIFT, "Shift::<3>");
    assert_eq!(
        run(&source, &[1, 2, 3, 4, 5, 6]),
        [0, 0, 0, 1, 2, 3],
        "{source}"
    );

    let out = verilog(&source);
    for register in ["reg [7:0] r_0;", "reg [7:0] r_1;", "reg [7:0] r_2;"] {
        assert!(out.contains(register), "{out}");
    }

    let wire = delay(SHIFT, "Shift::<0>");
    assert_eq!(run(&wire, &[1, 2, 3]), [1, 2, 3]);
    let shift = lower_source(&wire).unwrap();
    assert!(
        shift.modules[0]
            .nodes
            .iter()
            .all(|node| !matches!(node.kind, NodeKind::Reg { .. })),
        "{wire}"
    );
}

#[test]
fn recursion_ends_through_a_compile_time_if() {
    let chain = delay(CHAIN, "Chain::<3>");
    let shift = delay(SHIFT, "Shift::<3>");
    let inputs = [7, 1, 2, 3, 4, 5, 6, 9];
    assert_eq!(run(&chain, &inputs), run(&shift, &inputs));

    let design = lower_source(&chain).unwrap();
    let chains = design
        .modules
        .iter()
        .filter(|module| module.name.as_str().starts_with("Chain"))
        .count();
    assert_eq!(chains, 4);
}

#[test]
fn a_compile_time_if_elaborates_only_the_taken_branch() {
    // The untaken branches read bit 8 of a `u<4>`.
    let source = "module M<const W: uint = 4>(a: in u<W>) -> (y: out bool, z: out bool) {
            if W > 8 { y = a[8]; } else { y = a[0]; }
            if W > 8 { z = a[8]; }
            z = a[3];
        }";
    assert_eq!(simulate(source, &[0b1000]), [0, 1]);
    assert_eq!(simulate(source, &[0b0001]), [1, 0]);
}

#[test]
fn an_array_output_can_be_driven_element_by_element() {
    let source = "module Spread<const N: uint>(a: in u<8>) -> (y: out [u<8>; N]) {
            for i in 0..N { y[i] = a +% i; }
        }
        #[top]
        module Top(a: in u<8>) -> (y: out [u<8>; 3]) { y = Spread::<3>(a); }";
    let [y] = simulate(source, &[10])[..] else {
        panic!("one output");
    };
    assert_eq!(y, 10 | 11 << 8 | 12 << 16);
}

#[test]
fn a_comb_loop_sees_earlier_iterations() {
    let source = "module Pop<const N: uint>(a: in u<N>) -> (count: out u<8>) {
            comb { count = 0; for i in 0..N { count = count +% (a[i] as u<8>); } }
        }
        #[top]
        module Top(a: in u<8>) -> (count: out u<8>) { count = Pop::<8>(a); }";
    assert_eq!(simulate(source, &[0b1011_0010]), [4]);
    assert_eq!(simulate(source, &[0xff]), [8]);
}

#[test]
fn a_comb_loop_claims_with_its_loop_variable() {
    // Claiming `z` in the untaken branch would clash with its other driver.
    let source = "module M(a: in u<4>) -> (y: out u<4>, z: out bool) {
            comb {
                y = 0;
                for i in 0..4 {
                    if a[i] { y = y +% 1; }
                    if i == 9 { z = true; }
                }
            }
            z = a[0];
        }";
    assert_eq!(simulate(source, &[0b1011]), [3, 1]);
    assert_eq!(simulate(source, &[0b0110]), [2, 0]);
}

/// The names the Verilog output gives the registers of `source`'s top
/// module, whether or not it emits them.
fn register_names(source: &str) -> Vec<String> {
    let design = lower_source(source).unwrap();
    let names = crate::verilog::signal_names(&design);
    let names = names[design.top.0 as usize].as_ref().unwrap();
    let top = design.top();
    (0..top.nodes.len())
        .filter(|&index| matches!(top.nodes[index].kind, NodeKind::Reg { .. }))
        .map(|index| names.nodes[index].clone())
        .collect()
}

#[test]
fn loops_run_once_per_value_of_their_range() {
    let module = |body: &str| {
        format!("module M(a: in u<8>) -> (y: out u<8>) {{ let s: [u<8>; 3]; {body} y = a; }}")
    };

    for empty in ["for i in 3..3 { s[i] = a; }", "for i in 5..0 { s[i] = a; }"] {
        let source = module(&format!("{empty} s[0] = a; s[1] = a; s[2] = a;"));
        lower_source(&source).unwrap();
    }

    let inclusive = module("for i in 0..=2 { s[i] = a; }");
    lower_source(&inclusive).unwrap();

    let nested = "module M(a: in bool) -> (y: out bool) {
            for i in 0..2 { for j in 0..3 { reg r: bool = false; r.next = a; } }
            y = a;
        }";
    let names = register_names(nested);
    assert_eq!(
        names,
        ["r_0_0", "r_0_1", "r_0_2", "r_1_0", "r_1_1", "r_1_2"],
        "{nested}"
    );

    let negative = "module M(a: in bool) -> (y: out bool) {
            for i in -2..0 { reg r: bool = false; r.next = a; }
            for _ in 0..1 { reg w: bool = false; w.next = a; }
            y = a;
        }";
    assert_eq!(register_names(negative), ["r_n2", "r_n1", "w_0"]);
}

#[test]
fn written_names_keep_their_names_next_to_loops() {
    let source = "module M(a: in bool) -> (y: out bool) {
            let r_0 = !a;
            for i in 0..2 { reg r: bool = false; r.next = r_0; }
            y = r_0;
        }";
    let out = verilog(source);
    assert!(out.contains("wire r_0 = "), "{out}");
    assert_eq!(register_names(source), ["r_0_1", "r_1"]);
}

#[test]
fn named_instances_in_loops_are_suffixed() {
    let source = "module Inv(a: in bool) -> (y: out bool) { y = !a; }
        #[top]
        module Top(a: in bool) -> (y: out bool) {
            let s: [bool; 3];
            s[0] = a;
            for i in 0..2 { let inv = Inv(s[i]); s[i + 1] = inv; }
            y = s[2];
        }";
    assert_eq!(simulate(source, &[1]), [1]);
    let out = verilog(source);
    assert!(out.contains("Inv inv_0 ("), "{out}");
    assert!(out.contains("Inv inv_1 ("), "{out}");
}

#[test]
fn a_ripple_chain_reads_each_element_alone() {
    // Each element reads the one before it, so reading the whole array would be a loop.
    let source = "module Parity<const N: uint>(a: in u<N>) -> (odd: out bool) {
            let ripple: [bool; N + 1];
            ripple[0] = false;
            for i in 0..N { ripple[i + 1] = ripple[i] ^ a[i]; }
            odd = ripple[N];
        }
        #[top]
        module Top(a: in u<5>) -> (odd: out bool) { odd = Parity::<5>(a); }";
    assert_eq!(simulate(source, &[0b10110]), [1]);
    assert_eq!(simulate(source, &[0b10010]), [0]);
}

#[test]
fn every_element_is_driven_exactly_once() {
    let module = |body: &str| {
        format!(
            "module M(a: in u<8>) -> (q: out u<8>) {{
                let taps: [u<8>; 3];
                {body}
                q = taps[2];
            }}"
        )
    };

    let twice = module("taps[0] = a; taps[1] = a; taps[1] = a; taps[2] = a;");
    assert_eq!(
        lower_error(&twice),
        ElabErrorKind::MultipleDrivers(Symbol::from("taps[1]"))
    );
    assert_eq!(
        labels(&twice),
        [("taps[1]", "first driven here".to_string())]
    );

    let missing = module("taps[0] = a; taps[1] = a;");
    assert_eq!(
        lower_error(&missing),
        ElabErrorKind::UndrivenSignal(Symbol::from("taps[2]"))
    );

    for both in [
        "taps = [a, a, a]; taps[0] = a;",
        "taps[0] = a; taps = [a, a, a];",
        "taps[0] = a; comb { taps = [a, a, a]; }",
    ] {
        let source = module(both);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::MultipleDrivers(Symbol::from("taps")),
            "{source}"
        );
    }

    let outside = module("taps[0] = a; taps[1] = a; taps[3] = a;");
    assert!(matches!(
        lower_error(&outside),
        ElabErrorKind::IndexOutOfRange { index: 3, .. }
    ));
}

#[test]
fn names_in_branches_and_iterations_stay_there() {
    let module = |body: &str| format!("module M(a: in bool) -> (y: out bool) {{ {body} }}");

    let after = module("for i in 0..2 { let t = a; } y = t;");
    assert_eq!(
        lower_error(&after),
        ElabErrorKind::UnknownName(Symbol::from("t"))
    );

    for repeated in [
        "let t = a; for i in 0..2 { let t = !a; } y = t;",
        "for i in 0..2 { let t = !a; } let t = a; y = t;",
        "if true { let y = a; }",
        "for a in 0..2 {} y = true;",
        "for i in 0..2 { for i in 0..2 {} } y = a;",
    ] {
        let source = module(repeated);
        assert!(
            matches!(lower_error(&source), ElabErrorKind::DuplicateName(_)),
            "{source}"
        );
    }

    let siblings = module(
        "for i in 0..2 { reg r: bool = false; r.next = a; const K: uint = i; }
        if true { let t = a; y = t; } else { let t = !a; y = t; }",
    );
    lower_source(&siblings).unwrap();
}

#[test]
fn constants_in_scopes_see_their_loop_variables() {
    let source = "module M(a: in u<8>) -> (y: out [u<8>; 3]) {
            for i in 0..3 {
                y[i] = a +% STEP;
                const STEP: uint = i * 2;
            }
        }";
    let [y] = simulate(source, &[1])[..] else {
        panic!("one output");
    };
    assert_eq!(y, 1 | 3 << 8 | 5 << 16);
}

#[test]
fn generate_conditions_and_ranges_are_compile_time() {
    let module = |body: &str| format!("module M(a: in bool) -> (y: out bool) {{ {body} }}");

    assert_eq!(
        lower_error(&module("if a { y = a; } else { y = true; }")),
        ElabErrorKind::HardwareControlOutsideComb
    );

    let range = module("for i in 0..a {} y = a;");
    assert_eq!(
        lower_error(&range),
        ElabErrorKind::NotComptime(Symbol::from("`a`"))
    );
    assert_eq!(labels(&range), [("a", "`a` is a signal".to_string())]);

    assert_eq!(
        lower_error(&module("if 1 { y = a; }")),
        ElabErrorKind::IntegerAsBool
    );
}

#[test]
fn a_huge_loop_hits_the_step_limit() {
    let source = "module M(a: in bool) -> (y: out bool) {
            for i in 0..1_000_000_000 {}
            y = a;
        }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::ElaborationLimit(Limit::Steps(Symbol::from("M")))
    );
    let at = lower_source(source).unwrap_err().span.start as usize;
    assert_eq!(at, source.find("for").unwrap());
}

#[test]
fn errors_in_iterations_keep_the_instantiation_trace() {
    let source = "module Bad<const N: uint>(a: in u<4>) -> (y: out bool) {
            let s: [bool; N];
            for i in 0..N { s[i] = a[i + 2]; }
            y = s[0];
        }
        #[top]
        module Top(a: in u<4>) -> (y: out bool) { y = Bad::<3>(a); }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::IndexOutOfRange { index: 4, .. }
    ));
    assert_eq!(
        labels(source),
        [("Bad::<3>", "in `Bad::<3>`, instantiated here".to_string())]
    );
}

#[test]
fn a_huge_loop_fails_before_expanding() {
    let source = "module M(a: in bool) -> (y: out bool) {
            for i in 0..1_000_000_000 { reg r: bool = false; r.next = a; }
            y = a;
        }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::ElaborationLimit(Limit::Steps(Symbol::from("M")))
    );
    let at = lower_source(source).unwrap_err().span.start as usize;
    assert_eq!(at, source.find("for").unwrap());
}

#[test]
fn comb_loops_shadow_like_block_locals() {
    // The inner `t` and `i` shadow the outer ones, so `y` gains 1 + 0 + 1 per outer iteration.
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
            comb {
                let t = a;
                y = t;
                for i in 0..2 {
                    let t = y +% 1;
                    y = t;
                    for i in 0..2 { y = y +% i; }
                }
            }
        }";
    assert_eq!(simulate(source, &[3]), [7]);
}

#[test]
fn typed_constants_make_module_control_hardware() {
    let module = |body: &str| {
        format!(
            "module M(a: in u<8>) -> (q: out u<8>) {{
                const K: u<2> = 1;
                {body}
            }}"
        )
    };
    let label = [(
        "K",
        "`K` has type `u<2>`, so it is a hardware value".to_string(),
    )];

    let condition = module("if K == 1 { q = a; } else { q = !a; }");
    assert_eq!(
        lower_error(&condition),
        ElabErrorKind::HardwareControlOutsideComb
    );
    assert_eq!(labels(&condition), label);

    let index = module("let s: [u<8>; 2]; s[0] = a; s[K] = a; q = s[0];");
    assert_eq!(
        lower_error(&index),
        ElabErrorKind::HardwareControlOutsideComb
    );
    assert_eq!(labels(&index), label);
}

#[test]
fn instances_nest_at_most_256_deep() {
    // `Top` and `Chain::<254>` down to `Chain::<0>` are 256 instances.
    lower_source(&delay(CHAIN, "Chain::<254>")).unwrap();

    let deep = delay(CHAIN, "Chain::<255>");
    assert_eq!(
        lower_error(&deep),
        ElabErrorKind::ElaborationLimit(Limit::Nesting)
    );
    assert_eq!(
        labels(&deep),
        [(
            "Chain::<255>",
            "in `Chain::<255>`, instantiated here".to_string()
        )]
    );

    let endless = delay(
        "module Grow<const N: uint>(d: in u<8>) -> (q: out u<8>) { q = Grow::<N + 1>(d); }",
        "Grow::<0>",
    );
    assert_eq!(
        lower_error(&endless),
        ElabErrorKind::ElaborationLimit(Limit::Nesting)
    );
}

#[test]
fn domain_errors_point_at_the_element_assignment() {
    let module = |outputs: &str, body: &str| {
        format!(
            "domain Fast {{ clock: fclk, reset: frst_n async low, edge: falling, init: defined, period_ps: 2_500 }}
            module M(a: in u<8>, f: in u<8> @Fast) -> ({outputs}) {{ {body} }}"
        )
    };

    // An element in a different domain from its output is a driver mismatch at that element's assignment.
    let mixed = module("y: out [u<8>; 3]", "y[0] = a; y[1] = a; y[2] = f;");
    let error = lower_source(&mixed).unwrap_err();
    assert_eq!(
        error.kind,
        ElabErrorKind::DomainMismatch(DomainClash::Driver {
            expected: Symbol::from("Sys"),
            actual: Symbol::from("Fast"),
        })
    );
    assert_eq!(error.span.start as usize, mixed.find("y[2]").unwrap());

    // A value-less `let` has no domain of its own, so its elements clash with each other.
    let combined = module(
        "y: out u<8>",
        "let s: [u<8>; 2]; s[0] = a; s[1] = f; y = s[0];",
    );
    assert!(
        matches!(
            lower_error(&combined),
            ElabErrorKind::DomainMismatch(DomainClash::Operands(..))
        ),
        "{combined}"
    );
    assert_eq!(
        labels(&combined),
        [
            ("s[1]", "in domain `Fast`".to_string()),
            ("s[0]", "in domain `Sys`".to_string())
        ]
    );
}

#[test]
fn a_signal_index_outside_comb_is_hardware_control() {
    let source = "module M(a: in u<1>, d: in u<8>) -> (q: out [u<8>; 2]) { q[0] = d; q[a] = d; }";
    let error = lower_source(source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::HardwareControlOutsideComb);
    assert_eq!(error.span.start as usize, source.find("a]").unwrap());
    assert!(error.labels.is_empty(), "{:?}", error.labels);
}

#[test]
fn the_first_driver_is_the_earliest_assignment() {
    let source = "module M(a: in u<8>) -> (q: out u<8>) {
            let taps: [u<8>; 3];
            taps[2] = a;
            taps[0] = a;
            taps = [a, a, a];
            q = taps[2];
        }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::MultipleDrivers(Symbol::from("taps"))
    );
    assert_eq!(
        labels(source),
        [("taps[2]", "first driven here".to_string())]
    );
}

#[test]
fn assigning_an_element_of_an_unknown_name_is_unknown() {
    for body in ["s[0] = a;", "for i in 0..1 { let s: [bool; 2]; } s[0] = a;"] {
        let source = format!("module M(a: in bool) -> (y: out bool) {{ {body} y = a; }}");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::UnknownName(Symbol::from("s")),
            "{source}"
        );
    }
}

#[test]
fn assigning_part_of_an_input_register_or_let_is_not_assignable() {
    for (body, name) in [
        ("a[0] = true;", "a"),
        ("a[1:0] = 0;", "a"),
        ("reg r: u<4> = 0; r[0] = true;", "r"),
        ("let t = a; t[0] = true;", "t"),
    ] {
        let source = format!("module M(a: in u<4>) -> (y: out u<4>) {{ {body} y = a; }}");
        let error = lower_source(&source).unwrap_err();
        assert_eq!(
            error.kind,
            ElabErrorKind::NotAssignable(Symbol::from(name)),
            "{source}"
        );
        let at = error.span.start as usize;
        assert_eq!(
            at,
            source.find(body).unwrap() + body.find(&format!("{name}[")).unwrap()
        );
    }
}

#[test]
fn a_generate_arm_body_can_be_an_expression() {
    let source = "module M<const K: uint>(a: in u<4>) -> (y: out u<4>) {
            match K { 0 => if K == 0 { y = a; }, _ => { y = 0; } }
        }
        #[top]
        module T(a: in u<4>) -> (y: out u<4>) { y = M::<0>(a); }";
    assert_eq!(simulate(source, &[6]), [6]);

    let unused = "module M<const K: uint>(a: in u<4>) -> (y: out u<4>) {
            match K { 0 => a, _ => {} }
            y = a;
        }
        #[top]
        module T(a: in u<4>) -> (y: out u<4>) { y = M::<0>(a); }";
    assert_eq!(lower_error(unused), ElabErrorKind::UnusedValue);
}
