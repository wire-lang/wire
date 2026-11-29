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

#[test]
fn division_truncates_toward_zero_and_keeps_its_types() {
    let source = "module M(a: in u<8>, b: in u<4>, c: in s<8>, d: in s<4>) -> (
            quotient: out u<8>,
            remainder: out u<4>,
            signed_quotient: out s<9>,
            signed_remainder: out s<4>,
            narrow: out u<4>,
            narrow_remainder: out u<8>,
        ) {
            quotient = a / b;
            remainder = a % b;
            signed_quotient = c / d;
            signed_remainder = c % d;
            narrow = b / a;
            narrow_remainder = b % a;
        }";

    assert_eq!(
        simulate(source, &[200, 7, bits(-100, 8), 7]),
        vec![28, 4, bits(-14, 9), bits(-2, 4), 0, 7]
    );

    // `MIN / -1` fits in `s<9>`.
    assert_eq!(
        simulate(source, &[200, 7, bits(-128, 8), bits(-1, 4)]),
        vec![28, 4, 128, 0, 0, 7]
    );
}

#[test]
fn a_compile_time_zero_divisor_is_an_error() {
    let source = "module M(a: in u<8>) -> (q: out u<8>) { q = a / 0; }";
    let error = lower_source(source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::DivisionByZero);
    assert_eq!(
        (error.span.start as usize, error.span.end as usize),
        (source.find('0').unwrap(), source.find('0').unwrap() + 1)
    );

    assert_eq!(
        lower_error("module M<const D: uint = 0>(a: in u<8>) -> (q: out u<8>) { q = a % D; }"),
        ElabErrorKind::DivisionByZero
    );
}
