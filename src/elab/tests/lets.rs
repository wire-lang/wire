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
    assert_eq!(error, ElabErrorKind::UnsizedLiteral);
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
