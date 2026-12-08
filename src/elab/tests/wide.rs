use num_bigint::BigInt;

use super::*;
use crate::elab::error::TypeWidth;

#[test]
fn values_can_be_wider_than_64_bits() {
    let module = lower_source(
        "module Wide(a: in u<64>, b: in u<64>)
            -> (sum: out u<65>, product: out u<128>, big: out u<100>) {
            sum = a + b;
            product = a * b;
            big = 0x8000000000000000000000001;
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&module);

    let max = Bits::from_u64(u64::MAX, 64);
    simulator.set("a", max.clone()).unwrap();
    simulator.set("b", max).unwrap();
    let m = BigInt::from(u64::MAX);
    assert_eq!(
        simulator.peek("sum").unwrap().bits.to_bigint(false),
        &m + &m
    );
    assert_eq!(
        simulator.peek("product").unwrap().bits.to_bigint(false),
        &m * &m
    );
    assert_eq!(
        simulator.peek("big").unwrap().bits.to_bigint(false),
        (BigInt::from(1) << 99) + 1
    );
}

#[test]
fn wide_literals_are_range_checked() {
    let error = lower_error("module M() -> (y: out u<99>) { y = 0x8000000000000000000000001; }");
    assert_eq!(error, ElabErrorKind::ValueOutOfRange { ty: Ty::U(99) });
}

/// The kind, the text the span covers and the message of `source`'s error.
fn width_error(source: &str) -> (ElabErrorKind, &str, String) {
    let error = lower_source(source).unwrap_err();
    let text = &source[error.span.start as usize..error.span.end as usize];
    (error.kind, text, error.message)
}

fn invalid_width(ty: &str, width: u64) -> ElabErrorKind {
    ElabErrorKind::InvalidWidth(Box::new(TypeWidth {
        ty: Symbol::from(ty),
        width: BigInt::from(width),
    }))
}

#[test]
fn a_type_has_1_to_65536_bits() {
    lower_source(
        "module M(a: in [u<8>; 8192], b: in s<65536>) -> (y: out [u<8>; 8192]) { y = a; }",
    )
    .unwrap();

    for (ty, width, message) in [
        (
            "u<0>",
            0,
            "`u<0>` has no bits; a hardware type is 1 to 65536 bits wide",
        ),
        (
            "s<0>",
            0,
            "`s<0>` has no bits; a hardware type is 1 to 65536 bits wide",
        ),
        (
            "u<65537>",
            65537,
            "`u<65537>` is 65537 bits wide; a hardware type is at most 65536 bits wide",
        ),
        (
            "u<5000000000>",
            5_000_000_000,
            "`u<5000000000>` is 5000000000 bits wide; a hardware type is at most 65536 bits wide",
        ),
        (
            "[u<8>; 8193]",
            65544,
            "`[u<8>; 8193]` is 65544 bits wide; a hardware type is at most 65536 bits wide",
        ),
        (
            "(u<65536>, bool)",
            65537,
            "`(u<65536>, bool)` is 65537 bits wide; a hardware type is at most 65536 bits wide",
        ),
    ] {
        let source = format!("module M(a: in {ty}) -> (y: out bool) {{ y = true; }}");
        assert_eq!(
            width_error(&source),
            (invalid_width(ty, width), ty, message.to_string()),
            "{ty}"
        );
    }
}

#[test]
fn structs_and_enums_have_at_most_65536_bits() {
    let source = "struct Big { a: u<65536>, b: bool }
        module M(a: in Big) -> (y: out bool) { y = a.b; }";
    assert_eq!(
        width_error(source),
        (
            invalid_width("Big", 65537),
            "Big",
            "`Big` is 65537 bits wide; a hardware type is at most 65536 bits wide".to_string()
        )
    );

    let source = "enum Wide<const W: uint> { Word(u<W>), Empty }
        module M(a: in Wide<65536>) -> (y: out bool) { y = true; }";
    assert_eq!(
        width_error(source),
        (
            invalid_width("Wide<65536>", 65537),
            "Wide",
            "`Wide<65536>` is 65537 bits wide; a hardware type is at most 65536 bits wide"
                .to_string()
        )
    );
}

#[test]
fn a_wide_value_has_at_most_65536_bits() {
    let source = "module M(a: in u<8>) -> (y: out bool) { let x = [a; 8193]; y = true; }";
    let (kind, text, _) = width_error(source);
    assert_eq!(kind, invalid_width("[u<8>; 8193]", 65544));
    assert_eq!(text, "[a; 8193]");

    // The width counts the payload as well as a tag that alone is too wide.
    let source = "enum Big { Small = 1 << 65536, Word(u<8>) }
        module M(a: in Big) -> (y: out bool) { y = true; }";
    assert_eq!(width_error(source).0, invalid_width("Big", 65545));
}
