use super::*;

#[test]
fn lets_work_in_any_order() {
    let outputs = simulate(
        "module Mask(a: in u<4>, b: in u<4>) -> (y: out u<4>) {
            y = sum ^ mask;
            let sum = a +% b;
            let mask: u<4> = 0b1010;
        }",
        &[3, 4],
    );
    assert_eq!(outputs, vec![(3 + 4) ^ 0b1010]);
}

#[test]
fn a_let_takes_its_width_from_its_definition() {
    let error = lower_error(
        "module M() -> (y: out u<4>) {
            let unused = 5;
            y = 0;
        }",
    );
    assert_eq!(error, ElabErrorKind::UnsizedValue);
}

#[test]
fn rejects_loops_through_lets() {
    // Unannotated: caught while lowering, because neither width is known.
    let error = lower_error(
        "module M() -> (y: out bool) {
            let p = !q;
            let q = !p;
            y = p;
        }",
    );
    assert!(matches!(
        error,
        ElabErrorKind::CombinationalLoop { path } if path.len() == 2
    ));

    let error = lower_error(
        "module M() -> (y: out bool) {
            let p: bool = !q;
            let q: bool = !p;
            y = p;
        }",
    );
    assert!(matches!(
        error,
        ElabErrorKind::CombinationalLoop { path } if path.len() == 4
    ));
}

#[test]
fn lets_cannot_shadow() {
    let error = lower_error(
        "module M(a: in bool) -> (y: out bool) {
            let x = a;
            let x = !a;
            y = x;
        }",
    );
    assert!(matches!(error, ElabErrorKind::DuplicateName(_)));
}

#[test]
fn a_value_less_let_is_read_before_its_driver() {
    let source = "module M(a: in u<4>) -> (y: out u<4>) {
            y = t +% 1;
            let t: u<4>;
            t = a;
        }";
    assert_eq!(simulate(source, &[3]), [4]);
}

#[test]
fn a_comb_block_can_drive_a_value_less_let() {
    let source = "module M(a: in bool, b: in u<4>) -> (y: out u<4>) {
            let t: u<4>;
            y = t;
            comb { if a { t = b; } else { t = 0; } t = t +% 1; }
        }";
    assert_eq!(simulate(source, &[1, 6]), [7]);
    assert_eq!(simulate(source, &[0, 6]), [1]);

    let incomplete = "module M(a: in bool, b: in u<4>) -> (y: out u<4>) {
            let t: u<4>;
            y = t;
            comb { if a { t = b; } }
        }";
    assert_eq!(
        lower_error(incomplete),
        ElabErrorKind::IncompleteAssignment(Symbol::from("t"))
    );
}

#[test]
fn a_value_less_let_needs_exactly_one_driver() {
    let module = |body: &str| {
        format!("module M(a: in u<4>) -> (y: out u<4>) {{ let t: u<4>; y = t; {body} }}")
    };
    assert_eq!(
        lower_error(&module("")),
        ElabErrorKind::UndrivenSignal(Symbol::from("t"))
    );

    for twice in [
        "t = a; t = a;",
        "t = a; comb { t = a; }",
        "comb { t = a; } t = a;",
    ] {
        let source = module(twice);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::MultipleDrivers(Symbol::from("t")),
            "{source}"
        );
        let error = lower_source(&source).unwrap_err();
        assert_eq!(error.labels.len(), 1, "{source}");
        assert_eq!(error.labels[0].1, "first driven here", "{source}");
    }
}
