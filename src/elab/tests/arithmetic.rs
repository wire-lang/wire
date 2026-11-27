use super::*;

#[test]
fn addition_and_multiplication_grow() {
    let outputs = simulate(
        "module M(a: in u<8>, b: in u<8>) -> (sum: out u<9>, product: out u<16>) {
            sum = a + b;
            product = a * b;
        }",
        &[200, 100],
    );
    assert_eq!(outputs, vec![300, 20_000]);
}

#[test]
fn a_literal_operand_takes_the_other_sides_type() {
    let outputs = simulate(
        "module M(a: in u<8>) -> (y: out u<9>, same: out bool) {
            y = a + 1;
            same = y == 256;
        }",
        &[255],
    );
    assert_eq!(outputs, vec![256, 1]);
}

#[test]
fn widening_and_truncation_are_explicit() {
    let outputs = simulate(
        "module M(a: in u<8>, b: in u<4>, flag: in bool)
            -> (low: out u<4>, wide: out u<8>, bit: out u<8>) {
            low = (a + b).trunc::<4>();
            wide = b as u<8>;
            bit = flag as u<8>;
        }",
        &[15, 3, 1],
    );
    assert_eq!(outputs, vec![2, 3, 1]);
}

#[test]
fn hex_literals_have_their_written_width() {
    let error = lower_error(
        "module M(a: in u<8>) -> (y: out u<8>) {
            let mask = 0xF;
            y = a & mask;
        }",
    );
    assert_eq!(
        error,
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(8),
            actual: Ty::U(4),
        }
    );
}

#[test]
fn rejects_lossy_or_untyped_conversions() {
    let cases = [
        (
            "module M(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a + b; }",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(8),
                actual: Ty::U(9),
            },
        ),
        (
            "module M(a: in u<8>) -> (y: out u<4>) { y = a as u<4>; }",
            ElabErrorKind::InvalidCast {
                from: Ty::U(8),
                to: Ty::U(4),
            },
        ),
        (
            "module M(a: in u<8>) -> (y: out u<9>) { y = a.trunc::<9>(); }",
            ElabErrorKind::InvalidTruncation {
                from: Ty::U(8),
                width: 9,
            },
        ),
        (
            "module M(f: in bool) -> (y: out u<2>) { y = f + f; }",
            ElabErrorKind::NotInteger(Ty::Bool),
        ),
        (
            "module M() -> (y: out bool) { y = 1; }",
            ElabErrorKind::IntegerAsBool,
        ),
    ];

    for (source, expected) in cases {
        assert_eq!(lower_error(source), expected, "{source}");
    }
}
