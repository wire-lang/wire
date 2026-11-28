use super::*;

#[test]
fn an_index_has_the_width_of_its_largest_value() {
    for (bound, width) in [(2, 1), (3, 2), (8, 3), (9, 4), (10, 4), (16, 4), (17, 5)] {
        assert_eq!(Ty::Index(bound).width(), width, "Index<{bound}>");
    }
}

#[test]
fn index_arithmetic_wraps_at_its_bound() {
    for bound in [2_u64, 3, 8, 10, 17] {
        let module = lower_source(&format!(
            "module M(a: in Index<{bound}>, b: in Index<{bound}>)
                -> (sum: out Index<{bound}>, difference: out Index<{bound}>) {{
                sum = a +% b;
                difference = a -% b;
            }}"
        ))
        .unwrap();
        let mut simulator = crate::sim::Simulator::new(&module).unwrap();

        for a in 0..bound {
            for b in 0..bound {
                assert_eq!(
                    step_u64(&mut simulator, &[a, b]),
                    vec![(a + b) % bound, (a + bound - b) % bound],
                    "Index<{bound}>: a = {a}, b = {b}"
                );
            }
        }
    }
}

#[test]
fn an_index_register_counts_modulo_its_bound() {
    let module = lower_source(
        "module Decade(en: in bool) -> (count: out u<4>, done: out bool) {
            reg c: Index<10> = 0;
            c.next = if en { c +% 1 } else { c };
            count = c as u<4>;
            done = c == 9;
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&module).unwrap();

    for cycle in 0..25 {
        let count = cycle % 10;
        assert_eq!(
            step_u64(&mut simulator, &[1]),
            vec![count, u64::from(count == 9)],
            "cycle {cycle}"
        );
    }
}

#[test]
fn an_index_selects_bits_of_any_width() {
    let word = 0b10_1100_1010_u64;
    for at in 0..10 {
        let outputs = simulate(
            "module M(word: in u<10>, at: in Index<10>) -> (bit: out bool) {
                bit = word[at];
            }",
            &[word, at],
        );
        assert_eq!(outputs, vec![(word >> at) & 1], "at = {at}");
    }
}

#[test]
fn rejects_operations_that_could_leave_an_index_range() {
    let module = |body: &str| {
        format!(
            "module M(i: in Index<10>, j: in Index<12>, n: in u<4>)
                -> (y: out Index<10>, b: out bool, w: out u<4>) {{ {body} }}"
        )
    };
    let index = Ty::Index(10);
    let cases = [
        (
            "y = i +% 10;",
            ElabErrorKind::LiteralOutOfRange { ty: index },
        ),
        (
            "y = i +% j;",
            ElabErrorKind::TypeMismatch {
                expected: index,
                actual: Ty::Index(12),
            },
        ),
        ("w = i + n;", ElabErrorKind::NotInteger(index)),
        ("w = i & n;", ElabErrorKind::NotInteger(index)),
        ("y = i *% i;", ElabErrorKind::NotInteger(index)),
        ("y = !i;", ElabErrorKind::NotInteger(index)),
        ("b = i[0];", ElabErrorKind::NotInteger(index)),
        ("w = i ++ n;", ElabErrorKind::NotConcatenable(index)),
        (
            "b = i < n;",
            ElabErrorKind::TypeMismatch {
                expected: index,
                actual: Ty::U(4),
            },
        ),
        (
            "y = n as Index<10>;",
            ElabErrorKind::InvalidCast {
                from: Ty::U(4),
                to: index,
            },
        ),
        (
            "w = i as u<3>;",
            ElabErrorKind::InvalidCast {
                from: index,
                to: Ty::U(3),
            },
        ),
        (
            "b = n[i];",
            ElabErrorKind::InvalidIndexType {
                ty: Ty::U(4),
                width: 4,
                index,
            },
        ),
    ];

    for (body, expected) in cases {
        let source = module(body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }

    let error = lower_error("module M(i: in Index<1>) -> (y: out bool) { y = false; }");
    assert_eq!(error, ElabErrorKind::InvalidIndexBound(1));
}
