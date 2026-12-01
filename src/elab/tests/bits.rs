use super::*;

#[test]
fn bit_access_concatenation_and_shifts() {
    // word = 0b1011_0010, sel = 4, sample = -7
    let outputs = simulate(
        "module Bits(word: in u<8>, sel: in u<3>, sample: in s<8>)
            -> (top: out bool, picked: out bool, nibble: out u<4>,
                swapped: out u<8>, scaled: out u<8>, halved: out s<8>) {
            top = word[7];
            picked = word[sel];
            nibble = word[7:4];
            swapped = word[3:0] ++ word[7:4];
            scaled = word << 2;
            halved = sample >> 1;
        }",
        &[0b1011_0010, 4, bits(-7, 8)],
    );
    assert_eq!(&outputs[..5], &[1, 1, 0b1011, 0b0010_1011, 0b1100_1000]);
    assert_eq!(to_signed(outputs[5], 8), -4);
}

#[test]
fn concatenated_literals_keep_their_written_width() {
    let outputs = simulate(
        "module M(word: in u<8>, flag: in bool, raw: in s<4>)
            -> (shifted: out u<12>, packed: out u<6>) {
            shifted = word ++ 0b0000;
            packed = flag ++ flag ++ raw.bits();
        }",
        &[0xAB, 1, 0b1001],
    );
    assert_eq!(outputs, vec![0xAB0, 0b11_1001]);
}

#[test]
fn dynamic_shifts_saturate() {
    let outputs = simulate(
        "module M(x: in u<8>, s: in s<8>, n: in u<4>, wide: in s<64>, far: in u<7>)
            -> (left: out u<8>, right: out s<8>, wide_left: out s<64>, wide_right: out s<64>) {
            left = x << n;
            right = s >> n;
            wide_left = wide << far;
            wide_right = wide >> far;
        }",
        &[0xFF, 0x80, 9, bits(-100, 64), 64],
    );
    assert_eq!(outputs[0], 0);
    assert_eq!(to_signed(outputs[1], 8), -1);
    assert_eq!(outputs[2], 0);
    assert_eq!(to_signed(outputs[3], 64), -1);
}

#[test]
fn rejects_invalid_bit_access_concatenation_and_shifts() {
    let module = |body: &str| {
        format!(
            "module M(word: in u<8>, wide: in u<4>, sample: in s<8>, odd: in u<6>, flag: in bool)
                -> (y: out u<16>, b: out bool) {{ {body} }}"
        )
    };
    let cases = [
        (
            "b = word[8]; y = 0;",
            ElabErrorKind::IndexOutOfRange {
                index: 8,
                of: Symbol::from("u<8>"),
            },
        ),
        (
            "b = word[wide]; y = 0;",
            ElabErrorKind::InvalidIndexType {
                ty: Ty::U(8),
                width: 8,
                index: Ty::U(4),
            },
        ),
        (
            "b = odd[wide[2:0]]; y = 0;",
            ElabErrorKind::InvalidIndexType {
                ty: Ty::U(6),
                width: 6,
                index: Ty::U(3),
            },
        ),
        ("b = flag[0]; y = 0;", ElabErrorKind::NotInteger(Ty::Bool)),
        (
            "y = word[2:5] as u<16>; b = false;",
            ElabErrorKind::InvalidBitRange {
                high: 2,
                low: 5,
                ty: Ty::U(8),
            },
        ),
        (
            "y = sample ++ word; b = false;",
            ElabErrorKind::NotConcatenable(Ty::S(8)),
        ),
        (
            "y = (word << sample) as u<16>; b = false;",
            ElabErrorKind::InvalidShiftAmount(Ty::S(8)),
        ),
        (
            "y = (word << -1) as u<16>; b = false;",
            ElabErrorKind::ShiftOutOfRange {
                amount: BigInt::from(-1),
                ty: Some(Ty::U(8)),
            },
        ),
        (
            "y = (word >> 8) as u<16>; b = false;",
            ElabErrorKind::ShiftOutOfRange {
                amount: BigInt::from(8),
                ty: Some(Ty::U(8)),
            },
        ),
    ];

    for (body, expected) in cases {
        let source = module(body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }
}
