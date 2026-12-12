use super::*;
use crate::elab::error::TestProblem;
use crate::ir::AssertionKind;
use crate::sim::{SimError, Simulator};

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The kinds of the top module's assertions, in order.
fn kinds(source: &str) -> Vec<AssertionKind> {
    let design = lower_source(source).unwrap();
    design
        .top()
        .assertions
        .iter()
        .map(|assertion| assertion.kind)
        .collect()
}

/// Steps `source`'s only domain once per value of input `a`, and returns the first error.
fn first_error(source: &str, inputs: &[u64]) -> Option<SimError> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];
    for &value in inputs {
        simulator.set("a", Bits::from_u64(value, 4)).unwrap();
        if let Err(error) = simulator.step(domain) {
            return Some(error);
        }
    }
    None
}

#[test]
fn a_false_comptime_assert_is_a_static_failure() {
    let source = "module M() -> (y: out u<4>) { y = 0; assert 1 + 1 == 3, \"math\"; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::StaticAssertFailed {
            kind: "assert",
            message: Some("math".into()),
        }
    );
    assert_eq!(error_text(source), "1 + 1 == 3");
    assert_eq!(
        lower_source(source).unwrap_err().to_string(),
        "`assert` failed: math"
    );
}

fn failed(message: &str) -> ElabErrorKind {
    ElabErrorKind::StaticAssertFailed {
        kind: "assert",
        message: Some(message.into()),
    }
}

#[test]
fn a_static_assert_is_checked_before_the_rest_of_its_block() {
    let module = |a: u32| {
        format!(
            "module Top<const A: uint = {a}>() -> (y: out u<8>) {{
                reg early: u<A - 1> = 0;
                early.next = early;
                assert A >= 1, \"A is at least 1\";
                const HIGH: u<8> = 1 << (A - 1);
                y = HIGH;
            }}"
        )
    };
    assert_eq!(simulate(&module(3), &[]), vec![4]);
    // The constant after it and the register before it would fail too.
    let source = module(1);
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::InvalidWidth(_)
    ));
    let source = module(0);
    assert_eq!(lower_error(&source), failed("A is at least 1"));
    assert_eq!(error_text(&source), "A >= 1");

    // Before the ports' types.
    let ports = "module Top<const W: uint = 0>(x: in u<W>) -> (y: out u<W>) {
        assert W >= 1, \"W is at least 1\";
        y = x;
    }";
    assert_eq!(lower_error(ports), failed("W is at least 1"));

    // In a generate branch.
    let branch = "module Top<const A: uint = 0>() -> (y: out u<8>) {
        if A < 8 {
            assert A >= 1, \"in range\";
            const HIGH: u<8> = 1 << (A - 1);
            y = HIGH;
        } else {
            y = 0;
        }
    }";
    assert_eq!(lower_error(branch), failed("in range"));
}

#[test]
fn a_static_assert_in_a_function_is_checked_before_its_constants() {
    let hardware = "fn high(const A: uint) -> u<8> {
            assert A >= 1, \"A is at least 1\";
            const HIGH: u<8> = 1 << (A - 1);
            HIGH
        }
        module Top() -> (y: out u<8>) { y = high(0); }";
    assert_eq!(lower_error(hardware), failed("A is at least 1"));

    let comptime = "fn high(const A: uint) -> uint {
            assert A >= 1, \"A is at least 1\";
            const HIGH: uint = 1 << (A - 1);
            HIGH
        }
        const X: uint = high(0);
        module Top() -> (y: out u<8>) { y = X; }";
    assert_eq!(lower_error(comptime), failed("A is at least 1"));

    // One after a `let` is checked where it stands, after the constants.
    let late = "fn high(const A: uint) -> u<8> {
            let one = 1;
            assert A >= one, \"A is at least 1\";
            const HIGH: u<8> = 1 << (A - 1);
            HIGH
        }
        module Top() -> (y: out u<8>) { y = high(0); }";
    assert!(matches!(
        lower_error(late),
        ElabErrorKind::ShiftOutOfRange { .. }
    ));
}

#[test]
fn a_static_assert_that_fails_to_evaluate_is_checked_where_it_stands() {
    let source = "module Top() -> (y: out u<8>) {
        assert 1 / Z == 0, \"divides\";
        const Z: uint = 0;
        const HIGH: u<8> = 1 << (Z - 1);
        y = HIGH;
    }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::ShiftOutOfRange { .. }
    ));
}

#[test]
fn a_comptime_assume_is_checked_like_assert() {
    let source = "module M<const W: uint = 4>() -> (y: out u<W>) { y = 0; assume W > 8; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::StaticAssertFailed {
            kind: "assume",
            message: None,
        }
    );
    assert_eq!(
        lower_source(source).unwrap_err().to_string(),
        "`assume` failed"
    );
}

#[test]
fn a_true_comptime_assert_leaves_nothing_behind() {
    let source = "module M() -> (y: out u<4>) { y = 0; assert 2 > 1; assume true; }";
    assert!(kinds(source).is_empty());
    assert!(lower_source(source).unwrap().top().needs.is_empty());
}

#[test]
fn a_comptime_cover_is_a_hardware_cover() {
    let source = "module M() -> (y: out u<4>) { y = 0; cover false, \"never\"; }";
    assert_eq!(kinds(source), [AssertionKind::Cover]);
}

#[test]
fn assertions_in_generate_constructs_follow_them() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
        y = a;
        for i in 0..3 { assert a != i; }
        if false { assert false; }
    }";
    assert_eq!(kinds(source), [AssertionKind::Assert; 3]);
}

#[test]
fn a_hardware_condition_must_be_bool() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) { y = a; assert a + 1; }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::TypeMismatch { .. }
    ));
    assert_eq!(error_text(source), "a + 1");
}

#[test]
fn a_typed_constant_makes_the_condition_hardware() {
    let source = "const LIMIT: u<4> = 3;
        module M() -> (y: out u<4>) { y = 0; assert LIMIT == 4; }";
    assert_eq!(kinds(source), [AssertionKind::Assert]);
}

#[test]
fn a_hardware_assertion_puts_its_domain_in_use() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) { y = a; cover a == 3; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.top().clocked_domains(), [SYS]);
    assert_eq!(design.top().reset_domains(), [SYS]);
    assert_eq!(design.top().assertions[0].domain, SYS);
}

#[test]
fn an_assertion_takes_its_conditions_domain() {
    let source = "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5000 }
        module M(a: in u<4> @Fast) -> (y: out u<4> @Fast) {
            y = a;
            assert a != 3;
        }";
    let design = lower_source(source).unwrap();
    let fast = design.top().clocked_domains()[0];
    assert_eq!(design.domain(fast).name.as_str(), "Fast");
    assert_eq!(design.top().assertions[0].domain, fast);
}

#[test]
fn an_assertion_mixing_domains_with_its_path_is_a_mismatch() {
    let source = "domain Fast { clock: fclk, reset: frst sync high }
        module M(a: in bool @Fast, b: in bool) -> (y: out bool) {
            y = b;
            comb {
                if a {
                    assert b;
                }
            }
        }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(source), "b");
}

#[test]
fn an_assertion_in_comb_runs_on_its_path() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
        comb {
            y = a;
            if a > 8 {
                y = 0;
                assert y == 0, \"cleared\";
            } else {
                assert a < 9;
            }
        }
    }";
    let design = lower_source(source).unwrap();
    let assertions = &design.top().assertions;
    assert_eq!(assertions.len(), 2);
    assert_eq!(assertions[0].path.len(), 1);
    assert!(assertions[0].path[0].1);
    assert!(!assertions[1].path[0].1);
    assert_eq!(first_error(source, &[0, 9, 15, 3]), None);
}

#[test]
fn an_assertion_reads_the_values_assigned_before_it_in_comb() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
        comb {
            y = a;
            assert y == a;
            y = 1;
            assert y == 1;
        }
    }";
    assert_eq!(first_error(source, &[0, 5, 15]), None);
}

#[test]
fn a_function_asserts_where_it_is_called() {
    let source = "fn half(x: u<4>) -> u<4> {
            assert x[0] == false, \"even\";
            x >> 1
        }
        module M(a: in u<4>) -> (y: out u<4>) { y = half(a); }";
    assert_eq!(kinds(source), [AssertionKind::Assert]);
    let Some(SimError::AssertionFailed { message, cycle, .. }) = first_error(source, &[2, 4, 5])
    else {
        panic!("the third value is odd");
    };
    assert_eq!(message.as_deref(), Some("even"));
    assert_eq!(cycle, 2);
}

#[test]
fn a_compile_time_function_asserts_at_each_call() {
    let source = "fn log2(const n: uint) -> uint {
            assert n > 0, \"log2 of 0\";
            if n == 1 { 0 } else { 1 + log2(n / 2) }
        }
        module M() -> (y: out u<4>) { y = log2(8); let z: u<4> = log2(0); }";
    let failure = lower_source(source).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::StaticAssertFailed {
            kind: "assert",
            message: Some("log2 of 0".into()),
        }
    );
    assert!(
        failure
            .labels
            .iter()
            .any(|(_, label)| label.contains("called here")),
        "{failure:?}"
    );
}

#[test]
fn a_cover_cannot_run_at_compile_time() {
    let source = "fn one(const n: uint) -> uint { cover n == 1; 1 }
        module M() -> (y: out u<4>) { y = one(1); }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::NotInFunction(_)
    ));
}

#[test]
fn a_value_block_can_assert() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
        y = { assert a < 12; a +% 1 };
        let k: u<4> = { assert 1 < 2; 3 };
    }";
    assert_eq!(kinds(source), [AssertionKind::Assert]);
    assert!(first_error(source, &[0, 11]).is_none());
    assert!(first_error(source, &[12]).is_some());
}

#[test]
fn a_failed_assertion_stops_the_simulation_and_names_its_instance() {
    let source = "module Inner(x: in u<4>) -> (y: out u<4>) { y = x; assert x != 5, \"not five\"; }
        #[top]
        module M(a: in u<4>) -> (y: out u<4>) { let inner = Inner(x: a); y = inner.y; }";
    let error = first_error(source, &[1, 2, 5, 6]).expect("5 fails");
    assert_eq!(
        error.to_string(),
        "`assert` failed at 20000 ps, in cycle 2 of `Sys`, in `inner`: not five"
    );
    let SimError::AssertionFailed { instances, .. } = error else {
        panic!("an assertion failed");
    };
    assert_eq!(instances.len(), 1);
}

#[test]
fn assertions_wait_for_reset_and_stop_on_poison() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
        reg r: u<4>;
        r.next = a;
        y = a;
        assert r != 7;
        assume a != 9;
    }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];

    // `r` is poison before its first write, so its assertion stops the run.
    simulator.set("a", Bits::from_u64(7, 4)).unwrap();
    let error = simulator.step(domain).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the condition of this `assert` is poison at 0 ps, in cycle 0 of `Sys`"
    );

    // In reset, neither is checked, and `r` takes `a`.
    let mut simulator = Simulator::new(&design);
    simulator.set("a", Bits::from_u64(9, 4)).unwrap();
    simulator.reset(domain, 2).unwrap();

    let error = simulator.step(domain).unwrap_err();
    assert!(matches!(
        error,
        SimError::AssertionFailed {
            kind: AssertionKind::Assume,
            ..
        }
    ));
}

#[test]
fn covers_count_the_checked_edges_where_they_hold() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
        y = a;
        cover a == 3;
        comb {
            if a > 1 {
                cover a == 3;
            }
        }
        cover dontcare;
    }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];
    for value in [3, 1, 3, 3, 0] {
        simulator.set("a", Bits::from_u64(value, 4)).unwrap();
        simulator.step(domain).unwrap();
    }
    simulator.set("a", Bits::from_u64(3, 4)).unwrap();
    simulator.reset(domain, 1).unwrap();

    let hits: Vec<u64> = simulator.covers().iter().map(|&(_, hits)| hits).collect();
    assert_eq!(hits, [3, 3, 0]);
}

#[test]
fn every_instance_has_its_own_covers() {
    let source = "module Inner(x: in u<4>) -> (y: out u<4>) { y = x; cover x == 1; }
        #[top]
        module M(a: in u<4>) -> (y: out u<4>) {
            let low = Inner(x: a);
            let high = Inner(x: a +% 1);
            y = low.y +% high.y;
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let domain = design.top().clocked_domains()[0];
    simulator.set("a", Bits::from_u64(1, 4)).unwrap();
    simulator.step(domain).unwrap();

    let covers = simulator.covers();
    let hits: Vec<(Option<&str>, u64)> = covers
        .iter()
        .map(|(cover, hits)| (cover.instances[0].0.as_ref().map(Symbol::as_str), *hits))
        .collect();
    assert_eq!(hits, [(Some("low"), 1), (Some("high"), 0)]);
}

#[test]
fn test_modules_are_never_the_top() {
    let source = "#[test(cycles = 4)]
        module t() { assert true; }
        module M(a: in u<4>) -> (y: out u<4>) { y = a; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.top().name.as_str(), "M");
}

#[test]
fn a_test_module_has_no_ports() {
    let source = "#[test(cycles = 4)]
        module t(a: in bool) {}
        module M(a: in u<4>) -> (y: out u<4>) { y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidTest(TestProblem::Ports)
    );
    assert_eq!(error_text(source), "a");
}

#[test]
fn a_test_module_is_not_the_top_or_an_instance() {
    let marked = "#[test(cycles = 4)]
        #[top]
        module t() {}
        module M(a: in u<4>) -> (y: out u<4>) { y = a; }";
    assert_eq!(
        lower_error(marked),
        ElabErrorKind::InvalidTest(TestProblem::Top)
    );
    assert_eq!(error_text(marked), "top");

    let instantiated = "#[test(cycles = 4)]
        module t() {}
        module M(a: in u<4>) -> (y: out u<4>) { y = a; t(); }";
    assert_eq!(
        lower_error(instantiated),
        ElabErrorKind::InvalidTest(TestProblem::Instantiated("t".into()))
    );
    assert_eq!(error_text(instantiated), "t");
}

#[test]
fn test_settings_are_checked() {
    let module = "module M(a: in u<4>) -> (y: out u<4>) { y = a; }";
    for attribute in [
        "#[test]",
        "#[test(cycles = 0)]",
        "#[test(reset_cycles = 2)]",
        "#[test(cycles = 3, cycles = 4)]",
        "#[test(cycles = 3, depth = 4)]",
        "#[test(3)]",
        "#[test(cycles = -1)]",
    ] {
        let source = format!("{attribute} module t() {{}} {module}");
        assert!(
            matches!(
                lower_error(&source),
                ElabErrorKind::InvalidAttributeArguments { .. }
            ),
            "{attribute}"
        );
    }

    let duplicate = format!("#[test(cycles = 3)] #[test(cycles = 4)] module t() {{}} {module}");
    assert_eq!(
        lower_error(&duplicate),
        ElabErrorKind::DuplicateName("test".into())
    );

    let computed = format!(
        "const N: uint = 3; #[test(cycles = N * 2, reset_cycles = 0)] module t() {{}} {module}"
    );
    assert!(lower_source(&computed).is_ok());
}

#[test]
fn formal_reset_cycles_come_from_the_top_module() {
    let body = "reg n: u<4> = 0; n.next = n +% 1; y = n;";
    let marked = format!(
        "const K: uint = 3; #[formal(reset_cycles = K)] module T() -> (y: out u<4>) {{ {body} }}"
    );
    assert_eq!(lower_source(&marked).unwrap().reset_cycles, 3);

    let plain = format!("module T() -> (y: out u<4>) {{ {body} }}");
    assert_eq!(lower_source(&plain).unwrap().reset_cycles, 1);

    let elsewhere = format!(
        "#[formal(reset_cycles = 5)] module M() -> (y: out u<4>) {{ {body} }}
        #[top] module T() -> (y: out u<4>) {{ {body} }}"
    );
    assert_eq!(lower_source(&elsewhere).unwrap().reset_cycles, 1);
}

#[test]
fn formal_settings_are_checked() {
    for attribute in [
        "#[formal]",
        "#[formal(depth = 4)]",
        "#[formal(2)]",
        "#[formal(reset_cycles = -1)]",
        "#[formal(reset_cycles = 1, reset_cycles = 2)]",
    ] {
        let source = format!("{attribute} module T(a: in u<4>) -> (y: out u<4>) {{ y = a; }}");
        assert!(
            matches!(
                lower_error(&source),
                ElabErrorKind::InvalidAttributeArguments { .. }
            ),
            "{attribute}"
        );
    }

    let duplicate = "#[formal(reset_cycles = 1)] #[formal(reset_cycles = 2)]
        module T(a: in u<4>) -> (y: out u<4>) { y = a; }";
    assert_eq!(
        lower_error(duplicate),
        ElabErrorKind::DuplicateName("formal".into())
    );
}

#[test]
fn a_test_module_takes_no_formal_settings() {
    let source = "#[test(cycles = 4)]
        #[formal(reset_cycles = 2)]
        module t() {}
        module M(a: in u<4>) -> (y: out u<4>) { y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidTest(TestProblem::Formal)
    );
    assert_eq!(error_text(source), "formal(reset_cycles = 2)");
}
