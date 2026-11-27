use super::*;

#[test]
fn signed_arithmetic_grows_and_sign_extends() {
    let outputs = simulate(
        "module M(a: in s<4>, b: in s<4>) -> (
            sum: out s<5>,
            difference: out s<5>,
            product: out s<8>,
            wide: out s<8>,
            low: out s<2>,
        ) {
            sum = a + b;
            difference = a - b;
            product = a * b;
            wide = a as s<8>;
            low = b.trunc::<2>();
        }",
        &[bits(-8, 4), 7],
    );
    assert_eq!(
        outputs,
        vec![
            bits(-1, 5),
            bits(-15, 5),
            bits(-56, 8),
            bits(-8, 8),
            bits(-1, 2),
        ]
    );
}

#[test]
fn unsigned_subtraction_and_negation_are_signed() {
    let outputs = simulate(
        "module M(a: in u<4>, b: in u<4>)
            -> (difference: out s<5>, negated: out s<5>, widened: out s<5>) {
            difference = a - b;
            negated = -a;
            widened = b as s<5>;
        }",
        &[3, 15],
    );
    assert_eq!(outputs, vec![bits(-12, 5), bits(-3, 5), 15]);
}

#[test]
fn comparisons_follow_signedness() {
    // 0b1000 is 8 as a u<4> but -8 as an s<4>.
    let outputs = simulate(
        "module M(ua: in u<4>, ub: in u<4>, sa: in s<4>, sb: in s<4>, wide: in s<8>) -> (
            unsigned_less: out bool,
            signed_less: out bool,
            greater: out bool,
            at_least: out bool,
            extended: out bool,
        ) {
            unsigned_less = ua < ub;
            signed_less = sa < sb;
            greater = sb > sa;
            at_least = sa >= -8;
            extended = sa > wide;
        }",
        &[0b1000, 0b0111, 0b1000, 0b0111, bits(-5, 8)],
    );
    assert_eq!(outputs, vec![0, 1, 1, 1, 0]);
}

#[test]
fn signed_literals_are_range_checked() {
    let outputs = simulate(
        "module M() -> (low: out s<4>, high: out s<4>, one: out s<1>, min: out s<64>) {
            low = -8;
            high = 7;
            one = -1;
            min = -9223372036854775808;
        }",
        &[],
    );
    assert_eq!(outputs, vec![bits(-8, 4), 7, 1, 1 << 63]);

    let cases = [
        (
            "module M() -> (y: out s<4>) { y = -9; }",
            ElabErrorKind::LiteralOutOfRange { ty: Ty::S(4) },
        ),
        (
            "module M() -> (y: out s<4>) { y = 8; }",
            ElabErrorKind::LiteralOutOfRange { ty: Ty::S(4) },
        ),
        (
            "module M(a: in u<4>) -> (y: out u<4>) { y = a +% -1; }",
            ElabErrorKind::LiteralOutOfRange { ty: Ty::U(4) },
        ),
        (
            "module M() -> (y: out bool) { let x = -1; y = true; }",
            ElabErrorKind::UnsizedLiteral,
        ),
        (
            "module M() -> (y: out bool) { y = 99999999999999999999999; }",
            ElabErrorKind::IntegerAsBool,
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(lower_error(source), expected, "{source}");
    }
}

#[test]
fn signedness_errors_suggest_a_widening_cast() {
    let message = |source| lower_source(source).unwrap_err().to_string();

    assert_eq!(
        message("module M(a: in u<4>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
        "cannot mix u<4> and s<4>; widen the unsigned side with `as s<5>`"
    );
    assert_eq!(
        message("module M(a: in s<8>, b: in u<4>) -> (y: out bool) { y = a < b; }"),
        "cannot mix s<8> and u<4>; widen the unsigned side with `as s<5>`"
    );
    assert_eq!(
        message("module M(a: in u<64>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
        "cannot mix u<64> and s<4>; widen the unsigned side with `as s<65>`"
    );
    assert_eq!(
        message("module M(a: in u<65536>, b: in s<4>) -> (y: out bool) { y = a < b; }"),
        "cannot mix u<65536> and s<4>"
    );
}

#[test]
fn rejects_mixed_signedness_and_lossy_signed_casts() {
    let cases = [
        (
            "module M(a: in u<4>, b: in s<4>) -> (y: out bool) { y = a < b; }",
            ElabErrorKind::SignednessMismatch {
                left: Ty::U(4),
                right: Ty::S(4),
            },
        ),
        (
            "module M(a: in s<4>, b: in u<4>) -> (y: out s<5>) { y = a + b; }",
            ElabErrorKind::SignednessMismatch {
                left: Ty::S(4),
                right: Ty::U(4),
            },
        ),
        (
            "module M(a: in u<4>) -> (y: out s<4>) { y = a as s<4>; }",
            ElabErrorKind::InvalidCast {
                from: Ty::U(4),
                to: Ty::S(4),
            },
        ),
        (
            "module M(a: in s<4>) -> (y: out u<8>) { y = a as u<8>; }",
            ElabErrorKind::InvalidCast {
                from: Ty::S(4),
                to: Ty::U(8),
            },
        ),
        (
            "module M(a: in bool) -> (y: out bool) { y = a < a; }",
            ElabErrorKind::NotInteger(Ty::Bool),
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(lower_error(source), expected, "{source}");
    }
}
