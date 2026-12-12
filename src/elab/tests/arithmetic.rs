use super::*;

#[test]
fn addition_and_multiplication_grow() {
    let outputs = simulate(
        "module M(a: u<8>, b: u<8>) -> (sum: u<9>, product: u<16>) {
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
        "module M(a: u<8>) -> (y: u<9>, same: bool) {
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
        "module M(a: u<8>, b: u<4>, flag: bool)
            -> (low: u<4>, wide: u<8>, bit: u<8>) {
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
        "module M(a: u<8>) -> (y: u<8>) {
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
fn a_one_bit_integer_and_a_bool_convert_both_ways() {
    let source = "module M(x: u<1>, b: bool) -> (y: bool, n: u<1>, wide: u<4>) {
        y = x as bool;
        n = b as u<1>;
        wide = (x as bool) as u<4>;
    }";
    assert_eq!(simulate(source, &[1, 0]), vec![1, 0, 1]);
    assert_eq!(simulate(source, &[0, 1]), vec![0, 1, 0]);

    for (source, from) in [
        (
            "module M(x: u<2>) -> (y: bool) { y = x as bool; }",
            Ty::U(2),
        ),
        (
            "module M(x: s<1>) -> (y: bool) { y = x as bool; }",
            Ty::S(1),
        ),
    ] {
        let to = Ty::Bool;
        assert_eq!(lower_error(source), ElabErrorKind::InvalidCast { from, to });
    }
}

#[test]
fn rejects_lossy_or_untyped_conversions() {
    let cases = [
        (
            "module M(a: u<8>, b: u<8>) -> (y: u<8>) { y = a + b; }",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(8),
                actual: Ty::U(9),
            },
        ),
        (
            "module M(a: u<8>) -> (y: u<4>) { y = a as u<4>; }",
            ElabErrorKind::InvalidCast {
                from: Ty::U(8),
                to: Ty::U(4),
            },
        ),
        (
            "module M(a: u<8>) -> (y: u<9>) { y = a.trunc::<9>(); }",
            ElabErrorKind::InvalidTruncation {
                from: Ty::U(8),
                width: 9,
            },
        ),
        (
            "module M(f: bool) -> (y: u<2>) { y = f + f; }",
            ElabErrorKind::NotInteger(Ty::Bool),
        ),
        (
            "module M() -> (y: bool) { y = 1; }",
            ElabErrorKind::IntegerAsBool,
        ),
    ];

    for (source, expected) in cases {
        assert_eq!(lower_error(source), expected, "{source}");
    }
}

#[test]
fn division_truncates_toward_zero_and_keeps_its_types() {
    let source = "module M(a: u<8>, b: u<4>, c: s<8>, d: s<4>) -> (
            quotient: u<8>,
            remainder: u<4>,
            signed_quotient: s<9>,
            signed_remainder: s<4>,
            narrow: u<4>,
            narrow_remainder: u<8>,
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
    let source = "module M(a: u<8>) -> (q: u<8>) { q = a / 0; }";
    let error = lower_source(source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::DivisionByZero);
    assert_eq!(
        (error.span.start as usize, error.span.end as usize),
        (source.find('0').unwrap(), source.find('0').unwrap() + 1)
    );

    assert_eq!(
        lower_error("module M<const D: uint = 0>(a: u<8>) -> (q: u<8>) { q = a % D; }"),
        ElabErrorKind::DivisionByZero
    );
}
