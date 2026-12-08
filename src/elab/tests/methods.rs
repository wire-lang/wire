use super::*;
use crate::elab::error::GenericProblem;
use crate::elab::error::TypeWidth;
use crate::sim::{Simulator, Value};

#[test]
fn reductions_and_reverse() {
    let source = "module M(a: in u<8>, s: in s<4>) -> (
            some: out bool,
            every: out bool,
            odd: out bool,
            reversed: out u<8>,
            signed_reversed: out s<4>,
        ) {
            some = a.any();
            every = a.all();
            odd = a.parity();
            reversed = a.reverse();
            signed_reversed = s.reverse();
        }";

    let cases: [(&[u64], &[u64]); 4] = [
        (&[0b1011_0001, 0b0011], &[1, 0, 0, 141, 12]),
        (&[0xff, 0b1000], &[1, 1, 0, 255, 1]),
        (&[0b0000_0111, 0b0001], &[1, 0, 1, 224, 8]),
        (&[0, 0], &[0, 0, 0, 0, 0]),
    ];
    for (inputs, expected) in cases {
        assert_eq!(simulate(source, inputs), expected, "{inputs:?}");
    }
}

#[test]
fn reverse_is_one_node() {
    assert_eq!(
        simulate(
            "module M(a: in u<5>) -> (y: out u<5>) { y = a.reverse(); }",
            &[0b10110]
        ),
        vec![13]
    );

    let design =
        lower_source("module M(a: in u<64>) -> (y: out u<64>) { y = a.reverse(); }").unwrap();
    let count = |matches: fn(&NodeKind) -> bool| {
        design
            .top()
            .nodes
            .iter()
            .filter(|node| matches(&node.kind))
            .count()
    };
    assert_eq!(count(|kind| matches!(kind, NodeKind::Reverse(_))), 1);
    assert_eq!(count(|kind| matches!(kind, NodeKind::Concat { .. })), 0);
}

#[test]
fn saturating_methods_clamp() {
    let source = "module M(a: in u<8>, b: in u<8>, c: in s<8>, d: in s<8>) -> (
            sum: out u<8>,
            difference: out u<8>,
            product: out u<8>,
            signed_sum: out s<8>,
            signed_difference: out s<8>,
            signed_product: out s<8>,
        ) {
            sum = a.sat_add(b);
            difference = a.sat_sub(b);
            product = a.sat_mul(b);
            signed_sum = c.sat_add(d);
            signed_difference = c.sat_sub(d);
            signed_product = c.sat_mul(d);
        }";

    let cases = [
        ([200, 100, 100, 50], [255, 100, 255, 127, 50, 127]),
        (
            [100, 200, bits(-100, 8), 50],
            [255, 0, 255, bits(-50, 8), bits(-128, 8), bits(-128, 8)],
        ),
        (
            [10, 20, bits(-100, 8), bits(-50, 8)],
            [30, 0, 200, bits(-128, 8), bits(-50, 8), 127],
        ),
        (
            [3, 2, bits(-3, 8), 2],
            [5, 1, 6, bits(-1, 8), bits(-5, 8), bits(-6, 8)],
        ),
    ];
    for (inputs, expected) in cases {
        assert_eq!(simulate(source, &inputs), expected, "{inputs:?}");
    }

    let source = "module M(a: in u<8>) -> (y: out u<8>) { y = a.sat_add(1); }";
    assert_eq!(simulate(source, &[255]), vec![255]);
    assert_eq!(simulate(source, &[3]), vec![4]);
}

#[test]
fn to_index_is_poison_out_of_range() {
    let design = lower_source(
        "module M(a: in u<4>, b: in u<2>) -> (i: out Index<10>, j: out Index<5>) {
            i = a.to_index::<10>();
            j = b.to_index::<5>();
        }",
    )
    .unwrap();
    let mut simulator = Simulator::new(&design);

    simulator.set("a", Bits::from_u64(7, 4)).unwrap();
    assert_eq!(
        simulator.peek("i").unwrap(),
        Value::defined(Bits::from_u64(7, 4))
    );
    simulator.set("a", Bits::from_u64(12, 4)).unwrap();
    assert_eq!(simulator.peek("i").unwrap(), Value::poison(4));

    simulator.set("b", Bits::from_u64(3, 2)).unwrap();
    assert_eq!(
        simulator.peek("j").unwrap(),
        Value::defined(Bits::from_u64(3, 3))
    );

    // Every `u<2>` is below 5, so only `i` needs a range check.
    let poison = design
        .top()
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Poison))
        .count();
    assert_eq!(poison, 1);
}

#[test]
fn methods_check_their_receivers() {
    let cases = [
        (
            "module M(a: in s<4>) -> (i: out Index<8>) { i = a.to_index::<8>(); }",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(4),
                actual: Ty::S(4),
            },
        ),
        (
            "module M(a: in u<4>) -> (i: out Index<8>) { i = a.to_index::<1>(); }",
            ElabErrorKind::InvalidIndexBound(1),
        ),
        (
            "module M(a: in bool) -> (y: out bool) { y = a.any(); }",
            ElabErrorKind::NotInteger(Ty::Bool),
        ),
        (
            "module M(a: in u<8>, b: in u<4>) -> (y: out u<8>) { y = a.sat_add(b); }",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(8),
                actual: Ty::U(4),
            },
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(lower_error(source), expected, "{source}");
    }

    let error = lower_error("module M(a: in [u<2>; 2]) -> (y: out bool) { y = a.any(); }");
    assert!(matches!(error, ElabErrorKind::NotInteger(_)), "{error:?}");

    assert_eq!(
        simulate(
            "module M(a: in [u<2>; 2]) -> (y: out bool) { y = a.bits().any(); }",
            &[0b10_01]
        ),
        vec![1]
    );
}

#[test]
fn internal_values_may_be_wider_than_any_type() {
    for body in [
        "y = a.sat_add(b);",
        "y = a.sat_sub(b);",
        "y = a.sat_mul(b);",
    ] {
        let source =
            format!("module M(a: in u<65536>, b: in u<65536>) -> (y: out u<65536>) {{ {body} }}");
        lower_source(&source).unwrap();
    }
    lower_source("module M(c: in s<65536>, d: in s<65536>) -> (r: out s<65536>) { r = c % d; }")
        .unwrap();
    // The quotient itself needs `s<65537>`.
    assert_eq!(
        lower_error(
            "module M(c: in s<65536>, d: in s<65536>) -> (q: out s<65536>) { q = (c / d).trunc::<65536>(); }"
        ),
        ElabErrorKind::InvalidWidth(Box::new(TypeWidth {
            ty: Symbol::from("s<65537>"),
            width: BigInt::from(65537),
        }))
    );
}

#[test]
fn method_calls_check_their_arguments() {
    let module = |output: &str, body: &str| {
        format!("module M(a: in u<8>, b: in u<8>) -> (y: out {output}) {{ {body} }}")
    };
    let count = |callee: &str, expected, found| ElabErrorKind::ArgumentCount {
        callee: Symbol::from(callee),
        expected,
        found,
    };

    let cases = [
        ("u<8>", "y = a.sat_add();", count("sat_add", 1, 0)),
        ("u<8>", "y = a.sat_add(b, b);", count("sat_add", 1, 2)),
        (
            "u<8>",
            "y = a.sat_add(y: b);",
            ElabErrorKind::UnknownName(Symbol::from("y")),
        ),
        (
            "u<8>",
            "y = a.foo();",
            ElabErrorKind::UnknownName(Symbol::from("foo")),
        ),
        (
            "u<8>",
            "y = a.bits::<8>();",
            ElabErrorKind::InvalidGenericArgument(GenericProblem::TooMany {
                module: Symbol::from("bits"),
                count: 0,
            }),
        ),
        ("bool", "y = a.any(1);", count("any", 0, 1)),
    ];
    for (output, body, expected) in cases {
        let source = module(output, body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }
}

#[test]
fn trunc_and_to_index_infer_from_the_expected_type() {
    let trunc = "module M(a: in u<8>) -> (y: out u<4>, z: out u<3>) {
        y = a.trunc();
        let t: u<3> = a.trunc();
        z = t;
    }";
    assert_eq!(simulate(trunc, &[0xAD]), [0xD, 0x5]);

    let to_index = "module M(a: in u<4>) -> (y: out u<4>) {
        let table: [u<4>; 5] = [1, 2, 3, 4, 5];
        let i: Index<5> = a.to_index();
        y = table[i];
    }";
    assert_eq!(simulate(to_index, &[3]), [4]);

    let uninferred = "module M(a: in u<8>) -> (y: out u<4>) { y = a.trunc() as u<4>; }";
    assert_eq!(
        lower_error(uninferred),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred(Symbol::from("M")))
    );
    let uninferred = "module M(a: in u<8>) -> (y: out bool) { y = a.to_index() == 0; }";
    assert_eq!(
        lower_error(uninferred),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred(Symbol::from("N")))
    );
}
