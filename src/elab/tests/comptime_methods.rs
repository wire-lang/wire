use super::*;

/// The text the error's primary span covers.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The error's labels, each as the text it covers and its message.
fn labels(source: &str) -> Vec<(&str, String)> {
    lower_source(source)
        .unwrap_err()
        .labels
        .into_iter()
        .map(|(span, label)| (&source[span.start as usize..span.end as usize], label))
        .collect()
}

/// `source`'s constants and a top module `M` without inputs whose
/// output `y: ty` is `value`.
fn program(source: &str, ty: &str, value: &str) -> String {
    format!("{source}\nmodule M() -> (y: {ty}) {{ y = {value}; }}")
}

/// The value of `y` in `program`.
fn value(source: &str, ty: &str, value: &str) -> u64 {
    simulate(&program(source, ty, value), &[])[0]
}

const K: &str = "const K: u<4> = 0b1010;";

#[test]
fn methods_run_on_constants() {
    let cases = [
        ("const R: u<8> = K.sign_extend::<8>();", "u<8>", 0b1111_1010),
        ("const R: u<2> = K.trunc::<2>();", "u<2>", 0b10),
        ("const R: s<4> = K.signed();", "s<4>", 0b1010),
        ("const R: u<4> = K.signed().bits();", "u<4>", 0b1010),
        ("const R = K.any();", "bool", 1),
        ("const R = K.all();", "bool", 0),
        ("const R = K.parity();", "bool", 0),
        ("const R: u<4> = K.reverse();", "u<4>", 0b0101),
        ("const R: u<4> = K.sat_add(9);", "u<4>", 15),
        ("const R: u<4> = K.sat_sub(11);", "u<4>", 0),
        ("const R: u<4> = K.sat_mul(K);", "u<4>", 15),
        ("const R: s<4> = K.signed().sat_sub(5);", "s<4>", 0b1000),
        ("const R: Index<12> = K.to_index::<12>();", "Index<12>", 10),
        ("const R: s<4> = K.reinterpret::<s<4>>();", "s<4>", 0b1010),
        (
            "type S4 = s<4>; const R: s<4> = S4::from_bits(K);",
            "s<4>",
            0b1010,
        ),
        (
            "const R: u<6> = 0b1000.sign_extend::<6>();",
            "u<6>",
            0b11_1000,
        ),
        ("const R = true.bits();", "u<1>", 1),
    ];
    for (constant, ty, expected) in cases {
        let source = format!("{K}\n{constant}");
        assert_eq!(value(&source, ty, "R"), expected, "{constant}");
    }
}

#[test]
fn a_result_is_its_value_in_compile_time_positions() {
    let source = format!(
        "{K}
        const W: uint = K.signed().bits().sign_extend::<12>().bits().reverse() >> 4;
        const N = K.bits();"
    );
    assert_eq!(value(&source, "u<8>", "W"), 0x5f);
    assert_eq!(value(&source, "[u<1>; N]", "[1; N]"), (1 << 10) - 1);

    // As for a constant, a value that fits converts to the declared type.
    let wider = format!("{K}\nconst R: u<16> = K.sign_extend::<8>();");
    assert_eq!(value(&wider, "u<16>", "R"), 0xfa);
}

#[test]
fn a_left_out_argument_is_inferred_from_the_declared_type() {
    let inferred = format!(
        "{K}
        enum Color {{ Red, Green, Blue }}
        const E: u<8> = K.sign_extend();
        const T: u<2> = K.trunc();
        const I: Index<12> = K.to_index();
        const C: Color = 0b10.reinterpret();
        const A: [u<8>; 2] = [K.sign_extend(), 1];
        const P: (u<8>, bool) = (K.sign_extend(), K.any());"
    );
    assert_eq!(value(&inferred, "u<8>", "E"), 0xfa);
    assert_eq!(value(&inferred, "u<2>", "T"), 0b10);
    assert_eq!(value(&inferred, "Index<12>", "I"), 10);
    assert_eq!(value(&inferred, "Color", "C"), 2);
    assert_eq!(value(&inferred, "[u<8>; 2]", "A"), 0x1fa);
    assert_eq!(value(&inferred, "(u<8>, bool)", "P"), 0x1f5);

    // A reset value.
    let reset = format!(
        "{K}
        module M() -> (y: u<8>) {{
            reg r: u<8> = K.sign_extend();
            r.next = r;
            y = r;
        }}"
    );
    assert_eq!(simulate(&reset, &[])[0], 0xfa);

    // A typed `let` in a compile-time function.
    let function = format!(
        "{K}
        fn widened() -> uint {{
            let w: u<8> = K.sign_extend();
            w
        }}"
    );
    assert_eq!(value(&function, "u<8>", "widened()"), 0xfa);
}

#[test]
fn an_argument_nothing_infers_is_written() {
    let source = format!(
        "{K}\nconst N: uint = K.trunc();\n{}",
        program("", "bool", "true")
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred(_))
    ));
    assert_eq!(error_text(&source), "K.trunc()");
}

#[test]
fn compile_time_locals_keep_their_type() {
    let source = "fn mirrored(const x: uint) -> uint {
            let v: u<4> = x;
            const W: u<6> = 0b10_0000;
            v.reverse() + W.reverse()
        }";
    assert_eq!(value(source, "u<8>", "mirrored(10)"), 0b0101 + 1);
}

#[test]
fn a_generic_default_runs_a_method() {
    let source = format!(
        "{K}
        module M<const D: u<8> = K.sign_extend::<8>()>() -> (y: u<8>) {{ y = D; }}"
    );
    assert_eq!(simulate(&source, &[])[0], 0xfa);
}

#[test]
fn a_receiver_without_a_width_is_unsized() {
    for (constant, text) in [
        ("const C = 5; const D = C.any();", "C"),
        ("const D = (K + 1).any();", "K + 1"),
        ("const D = 12.reverse();", "12"),
    ] {
        let source = program(&format!("{K}\n{constant}"), "bool", "true");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::UnsizedValue,
            "{constant}"
        );
        assert_eq!(error_text(&source), text, "{constant}");
    }
}

#[test]
fn to_index_out_of_range_has_no_value() {
    let source = program(
        "const K: u<4> = 12;\nconst I: Index<10> = K.to_index();",
        "bool",
        "true",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ValueOutOfRange { ty: Ty::Index(10) }
    );
    assert_eq!(error_text(&source), "K.to_index()");
    assert_eq!(labels(&source), [("K", "this is 12".to_string())]);
}

#[test]
fn from_bits_of_an_invalid_encoding_has_no_value() {
    let tag = program(
        "enum Color { Red, Green, Blue }\nconst C: Color = Color::from_bits(0b11);",
        "bool",
        "true",
    );
    assert!(matches!(
        lower_error(&tag),
        ElabErrorKind::ValueOutOfRange { .. }
    ));
    assert_eq!(error_text(&tag), "Color::from_bits(0b11)");
    assert_eq!(
        labels(&tag),
        [("0b11", "this is no variant's tag of `Color`".to_string())]
    );

    let index = program(
        "struct Pair { a: u<4>, b: Index<10> }
        const P: Pair = 0b0011_1100.reinterpret();",
        "bool",
        "true",
    );
    assert!(matches!(
        lower_error(&index),
        ElabErrorKind::ValueOutOfRange { .. }
    ));
    assert_eq!(error_text(&index), "0b0011_1100.reinterpret()");
    assert_eq!(
        labels(&index),
        [("0b0011_1100", "this holds 12 in an `Index<10>`".to_string())]
    );
}

#[test]
fn from_bits_clears_enum_padding() {
    // `B` has no payload, so the padding below its tag is cleared.
    let source = "enum E { A(u<2>), B }
        const X: E = E::from_bits(0b111);";
    assert_eq!(value(source, "E", "X"), 0b100);
}

#[test]
fn a_variant_named_from_bits_hides_the_method() {
    let source = "enum E { from_bits(u<2>), B }
        const X: E = E::from_bits(1);";
    assert_eq!(value(source, "E", "X"), 0b001);
}

#[test]
fn methods_report_what_hardware_reports() {
    let cases = [
        (
            "const R: u<2> = K.sign_extend();",
            ElabErrorKind::InvalidExtension {
                from: Ty::U(4),
                width: 2,
            },
            "K.sign_extend()",
        ),
        (
            "const R = K.signed().sign_extend::<8>();",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(4),
                actual: Ty::S(4),
            },
            "K.signed().sign_extend::<8>()",
        ),
        (
            "const R = K.trunc::<6>();",
            ElabErrorKind::InvalidTruncation {
                from: Ty::U(4),
                width: 6,
            },
            "K.trunc::<6>()",
        ),
        (
            "const L: u<5> = 1; const R = K.sat_add(L);",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(4),
                actual: Ty::U(5),
            },
            "K.sat_add(L)",
        ),
        (
            "const R = K.sat_add(20);",
            ElabErrorKind::ValueOutOfRange { ty: Ty::U(4) },
            "20",
        ),
        (
            "const R: s<8> = K.reinterpret();",
            ElabErrorKind::WidthMismatch {
                expected: 8,
                actual: 4,
                ty: Some(Ty::S(8)),
            },
            "K.reinterpret()",
        ),
        (
            "const R = K.to_index::<1>();",
            ElabErrorKind::InvalidIndexBound(1),
            "K.to_index::<1>()",
        ),
        (
            "const R = true.any();",
            ElabErrorKind::NotInteger(Ty::Bool),
            "true.any()",
        ),
        (
            "const R = K.any(1);",
            ElabErrorKind::ArgumentCount {
                callee: Symbol::from("any"),
                expected: 0,
                found: 1,
            },
            "K.any(1)",
        ),
    ];
    for (constant, kind, text) in cases {
        let source = program(&format!("{K}\n{constant}"), "bool", "true");
        assert_eq!(lower_error(&source), kind, "{constant}");
        assert_eq!(error_text(&source), text, "{constant}");
    }
}

#[test]
fn a_method_on_a_constant_stays_hardware_in_a_condition() {
    let source = format!(
        "{K}
        module M() -> (y: bool) {{
            if K.any() {{ y = true; }} else {{ y = false; }}
        }}"
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::HardwareControlOutsideComb
    ));
}

#[test]
fn a_method_on_a_signal_is_not_comptime() {
    let source = "module M(a: u<4>) -> (y: u<4>) {
            const R: u<4> = a.reverse();
            y = R;
        }";
    assert!(matches!(lower_error(source), ElabErrorKind::NotComptime(_)));
    assert_eq!(error_text(source), "a");
}

#[test]
fn a_chain_of_saturating_methods_runs_each_once() {
    let chain = (0..40).fold("K".to_string(), |chain, _| format!("{chain}.sat_add(1)"));
    let source = format!("{K}\nconst R: u<4> = {chain};");
    assert_eq!(value(&source, "u<4>", "R"), 15);
}

#[test]
fn a_comptime_array_of_bools_is_a_receiver() {
    assert_eq!(
        value("const B = [true, false, true].bits();", "u<3>", "B"),
        0b101
    );
}

#[test]
fn memory_contents_infer_the_argument() {
    let source = "const K: u<16> = 0x0201;
        module M(ra: u<1>) -> (y: u<8>) {
            #[read(async)] mem m: [u<8>; 2] = K.reinterpret();
            y = m.read(ra);
        }";
    assert_eq!(simulate(source, &[0])[0], 1);
    assert_eq!(simulate(source, &[1])[0], 2);
}
