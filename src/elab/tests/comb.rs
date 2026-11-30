use super::*;

#[test]
fn comb_paths_merge_through_muxes() {
    let source = "module M(a: in bool, s: in u<2>, b: in u<4>) -> (y: out u<4>, z: out u<4>) {
        comb {
            if a { y = b; } else { y = 0; }
            if s == 0 { z = 1; } else if s == 1 { z = 2; } else { z = 3; }
        }
    }";
    assert_eq!(simulate(source, &[1, 0, 7]), vec![7, 1]);
    assert_eq!(simulate(source, &[0, 1, 7]), vec![0, 2]);
    assert_eq!(simulate(source, &[0, 3, 7]), vec![0, 3]);
}

#[test]
fn comb_reads_see_earlier_assignments() {
    // Inside the block `y` changes, but outside it `z` sees the final value.
    let source = "module M(a: in u<4>) -> (y: out u<4>, w: out u<4>, z: out u<4>) {
        z = y;
        comb {
            y = a;
            w = y +% 1;
            y = y +% 2;
        }
    }";
    assert_eq!(simulate(source, &[5]), vec![7, 6, 7]);
}

#[test]
fn comb_locals_shadow_and_merge() {
    let source = "module M(a: in bool, b: in bool) -> (y: out bool, z: out bool) {
        comb {
            let t = a;
            let t = !t;
            y = t;
            let u: bool;
            if b { u = a; } else { u = true; }
            z = u;
        }
    }";
    assert_eq!(simulate(source, &[1, 1]), vec![0, 1]);
    assert_eq!(simulate(source, &[1, 0]), vec![0, 1]);
    assert_eq!(simulate(source, &[0, 1]), vec![1, 0]);
}

#[test]
fn an_unassigned_next_holds() {
    let module = lower_source(
        "module Count(en: in bool, clear: in bool) -> (count: out u<4>, upcoming: out u<4>) {
            reg c: u<4> = 0;
            count = c;
            comb {
                if en { c.next = c +% 1; }
                if clear { c.next = 0; }
                upcoming = c.next;
            }
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&module);

    assert_eq!(step_u64(&mut simulator, &[1, 0]), vec![0, 1]);
    assert_eq!(step_u64(&mut simulator, &[0, 0]), vec![1, 1]);
    assert_eq!(step_u64(&mut simulator, &[1, 0]), vec![1, 2]);
    assert_eq!(step_u64(&mut simulator, &[1, 1]), vec![2, 0]);
    assert_eq!(step_u64(&mut simulator, &[0, 0]), vec![0, 0]);
}

#[test]
fn rejects_latches_early_reads_and_extra_drivers() {
    let module = |body: &str| {
        format!("module M(a: in bool, b: in bool) -> (y: out bool, z: out bool) {{ {body} }}")
    };
    let y = || Symbol::from("y");
    let cases = [
        (
            "comb { if a { y = b; } z = a; }",
            ElabErrorKind::IncompleteAssignment(y()),
        ),
        (
            "comb { z = y; y = a; }",
            ElabErrorKind::ReadBeforeAssignment(y()),
        ),
        (
            "comb { if a { y = b; } z = y; y = a; }",
            ElabErrorKind::ReadBeforeAssignment(y()),
        ),
        (
            "comb { let t: bool; y = t; z = a; }",
            ElabErrorKind::ReadBeforeAssignment(Symbol::from("t")),
        ),
        (
            "comb { let t = a; t = b; y = t; z = a; }",
            ElabErrorKind::NotAssignable(Symbol::from("t")),
        ),
        (
            "comb { let a = b; y = a; z = a; }",
            ElabErrorKind::DuplicateName(Symbol::from("a")),
        ),
        (
            "y = a; comb { y = b; z = a; }",
            ElabErrorKind::MultipleDrivers(y()),
        ),
        (
            "comb { y = b; z = a; } y = a;",
            ElabErrorKind::MultipleDrivers(y()),
        ),
        (
            "comb { y = a; } comb { y = b; z = a; }",
            ElabErrorKind::MultipleDrivers(y()),
        ),
        (
            "if a { y = b; } else { y = a; } z = a;",
            ElabErrorKind::HardwareControlOutsideComb,
        ),
        (
            "z = a; if a { y = b; } else { y = a; }",
            ElabErrorKind::HardwareControlOutsideComb,
        ),
    ];

    for (body, expected) in cases {
        let source = module(body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }
}

#[test]
fn loops_through_comb_blocks_are_found() {
    let error = lower_error(
        "module M() -> (y: out bool, z: out bool) {
            comb { y = !z; }
            comb { z = !y; }
        }",
    );
    assert!(
        matches!(error, ElabErrorKind::CombinationalLoop { .. }),
        "{error:?}"
    );
}

#[test]
fn next_follows_the_first_true_branch() {
    let module = lower_source(
        "module M(load: in bool, up: in bool, down: in bool, value: in u<4>)
            -> (count: out u<4>) {
            reg c: u<4> = 0;
            count = c;
            comb {
                if load { c.next = value; }
                else if up { c.next = c +% 1; }
                else if down { c.next = c -% 1; }
            }
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&module);

    // load wins over up and down, up wins over down, and nothing set holds.
    assert_eq!(step_u64(&mut simulator, &[1, 1, 1, 9]), vec![0]);
    assert_eq!(step_u64(&mut simulator, &[0, 1, 1, 0]), vec![9]);
    assert_eq!(step_u64(&mut simulator, &[0, 0, 1, 0]), vec![10]);
    assert_eq!(step_u64(&mut simulator, &[0, 0, 0, 0]), vec![9]);
    assert_eq!(step_u64(&mut simulator, &[0, 0, 0, 0]), vec![9]);
}

#[test]
fn next_reads_as_the_register_until_assigned() {
    let module = lower_source(
        "module M(en: in bool) -> (before: out u<4>, after: out u<4>) {
            reg c: u<4> = 3;
            comb {
                before = c.next;
                if en { c.next = c +% 1; }
                after = c.next;
            }
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&module);

    assert_eq!(step_u64(&mut simulator, &[1]), vec![3, 4]);
    assert_eq!(step_u64(&mut simulator, &[0]), vec![4, 4]);
}

#[test]
fn unread_value_less_locals_need_no_value() {
    // Rule 3 only constrains reads. These locals produce no hardware.
    for body in [
        "comb { let u: bool; if a { u = b; } y = a; }",
        "comb { { let u: bool; } y = a; }",
    ] {
        let source = format!("module M(a: in bool, b: in bool) -> (y: out bool) {{ {body} }}");
        lower_source(&source).unwrap();
    }
}

#[test]
fn control_flow_errors_point_somewhere_useful() {
    let module =
        |body: &str| format!("module M(a: in bool, b: in bool) -> (y: out bool) {{ {body} }}");
    let cases = [
        (
            "if (a) { y = a; } else { y = b; }",
            ElabErrorKind::HardwareControlOutsideComb,
        ),
        (
            "if { a } { y = a; } else { y = b; }",
            ElabErrorKind::HardwareControlOutsideComb,
        ),
        (
            "match a { _ => {} } y = a;",
            ElabErrorKind::HardwareControlOutsideComb,
        ),
        (
            "comb { match a { true => {} } y = a; }",
            ElabErrorKind::NonExhaustiveMatch {
                ty: Symbol::from("bool"),
            },
        ),
    ];

    for (body, expected) in cases {
        let source = module(body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }
}

#[test]
fn compile_time_lets_steer_the_generate_constructs_after_them() {
    let looped = "module M(a: in u<8>) -> (y: out u<8>) {
        comb { let n = 4; y = a; for i in 0..n { y = y +% 1; } }
    }";
    assert_eq!(simulate(looped, &[10]), vec![14]);

    // Only the taken branch claims its targets, so `z` is driven outside the block.
    let branch = "module M(a: in u<8>) -> (y: out u<8>, z: out u<8>) {
        comb { let n = 2; if n == 2 { y = a; } else { z = a; } }
        z = 3;
    }";
    assert_eq!(simulate(branch, &[7]), vec![7, 3]);
}
