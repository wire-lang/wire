use num_bigint::BigInt;

use super::*;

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

    let error = lower_error("module M() -> (y: out u<65537>) { y = 0; }");
    assert_eq!(
        error,
        ElabErrorKind::Unsupported("widths outside 1..=65536")
    );
}
