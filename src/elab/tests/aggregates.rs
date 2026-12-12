use super::*;
use crate::elab::error::Limit;
use crate::sim::{Simulator, Value};

const P: &str = "struct P { x: u<4>, y: bool }";

/// `body` in a module with inputs `a: u<4>` and `f: bool`, next to struct `P`.
fn with_p(outputs: &str, body: &str) -> String {
    format!("{P} module M(a: in u<4>, f: in bool) -> ({outputs}) {{ {body} }}")
}

fn missing_field(kind: &ElabErrorKind) -> Option<&str> {
    match kind {
        ElabErrorKind::MissingField { field, .. } => Some(field.as_str()),
        _ => None,
    }
}

#[test]
fn struct_literals_fields_and_layout() {
    let source = with_p(
        "p: out P, x: out u<4>, y: out bool, bits: out u<5>",
        "p = P { x: a, y: f }; x = p.x; y = p.y; bits = p.bits();",
    );
    assert_eq!(simulate(&source, &[0b1010, 1]), [21, 10, 1, 21]);
}

#[test]
fn tuples() {
    let source = "module M(a: in u<4>, f: in bool) -> (
            t: out (u<4>, bool), first: out u<4>, second: out bool, c: out (u<4>, bool)
        ) {
            t = (a, f);
            first = t.0;
            second = t.1;
            c = (5, true);
        }";
    assert_eq!(simulate(source, &[3, 0]), [6, 3, 0, 11]);
}

#[test]
fn literal_errors() {
    let literal = |value: &str| {
        lower_error(&format!(
            "type B = u<4>; {}",
            with_p("p: out P", &format!("p = {value};"))
        ))
    };

    assert_eq!(missing_field(&literal("P { x: a }")), Some("y"));
    assert_eq!(
        literal("P { x: a, y: f, z: 1 }"),
        ElabErrorKind::UnknownName(Symbol::from("z"))
    );
    assert_eq!(
        literal("P { x: a, x: a, y: f }"),
        ElabErrorKind::DuplicateName(Symbol::from("x"))
    );
    assert_eq!(
        literal("B { x: 1 }"),
        ElabErrorKind::UnknownName(Symbol::from("B"))
    );
}

#[test]
fn field_errors() {
    assert_eq!(
        lower_error(&format!(
            "{P} module M(p: in P) -> (y: out bool) {{ y = p.z; }}"
        )),
        ElabErrorKind::UnknownName(Symbol::from("z"))
    );
    assert!(matches!(
        lower_error("module M(t: in (u<4>, bool)) -> (y: out bool) { y = t.2; }"),
        ElabErrorKind::IndexOutOfRange { index: 2, .. }
    ));
    assert_eq!(
        lower_error("module M(a: in u<4>) -> (y: out bool) { y = a.x; }"),
        ElabErrorKind::UnknownName(Symbol::from("x"))
    );
}

#[test]
fn structs_are_nominal_tuples_are_structural() {
    assert!(matches!(
        lower_error(
            "struct A { v: u<4> } struct B { v: u<4> }
            module M(a: in A) -> (b: out B) { b = a; }"
        ),
        ElabErrorKind::TypeMismatch { .. }
    ));

    lower_source(
        "module M(a: in u<4>, f: in bool) -> (y: out (u<4>, bool)) {
            let t: (u<4>, bool) = (a, f);
            let s: (u<4>, bool) = t;
            y = s;
        }",
    )
    .unwrap();
}

#[test]
fn aliases_and_cycles() {
    lower_source("type Byte = u<8>; module M(a: in Byte) -> (y: out u<8>) { y = a; }").unwrap();

    assert!(matches!(
        lower_error("type A = B; type B = A; module M(a: in A) -> (y: out bool) { y = true; }"),
        ElabErrorKind::ElaborationLimit(Limit::Type(_))
    ));
    assert_eq!(
        lower_error("struct S { s: S, v: bool } module M(a: in S) -> (y: out bool) { y = true; }"),
        ElabErrorKind::ElaborationLimit(Limit::Type(Symbol::from("S")))
    );
    assert_eq!(
        lower_error("struct M { v: bool } module M() -> (y: out bool) { y = true; }"),
        ElabErrorKind::DuplicateName(Symbol::from("M"))
    );
}

#[test]
fn empty_types_are_not_packable() {
    assert_eq!(
        lower_error("struct E {} module M(a: in E) -> (y: out bool) { y = true; }"),
        ElabErrorKind::NotPackable(Symbol::from("E"))
    );
    assert_eq!(
        lower_error("module M(a: in ()) -> (y: out bool) { y = true; }"),
        ElabErrorKind::NotPackable(Symbol::from("()"))
    );
}

#[test]
fn equality() {
    let source = format!(
        "{P} module M(p: in P, q: in P, a: in u<4>, f: in bool, t: in (u<4>, bool))
            -> (same: out bool, also: out bool) {{
            same = p == q;
            also = t == (a, f);
        }}"
    );
    assert_eq!(simulate(&source, &[21, 21, 3, 1, 7]), [1, 1]);
    assert_eq!(simulate(&source, &[21, 20, 3, 1, 6]), [0, 0]);
}

#[test]
fn from_bits() {
    let cmd = "struct C { slot: Index<10>, data: u<4> }";
    let design = lower_source(&format!(
        "{cmd} module M(x: in u<8>) -> (c: out C) {{ c = C::from_bits(x); }}"
    ))
    .unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("x", Bits::from_u64(0xc5, 8)).unwrap();
    assert_eq!(
        simulator.peek("c").unwrap(),
        Value {
            bits: Bits::from_u64(0x05, 8),
            poison: Bits::from_u64(0xf0, 8),
        }
    );
    simulator.set("x", Bits::from_u64(0x35, 8)).unwrap();
    assert_eq!(
        simulator.peek("c").unwrap(),
        Value::defined(Bits::from_u64(0x35, 8))
    );

    let design = lower_source(
        "type Slots = [Index<5>; 2];
        module M(x: in u<6>) -> (s: out Slots) { s = Slots::from_bits(x); }",
    )
    .unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("x", Bits::from_u64(0b110_010, 6)).unwrap();
    assert_eq!(
        simulator.peek("s").unwrap(),
        Value {
            bits: Bits::from_u64(0b000_010, 6),
            poison: Bits::from_u64(0b111_000, 6),
        }
    );

    let byte = "type Byte = u<8>;
        module M(x: in u<8>) -> (y: out u<8>) { y = Byte::from_bits(x); }";
    assert_eq!(simulate(byte, &[0xa5]), [0xa5]);

    let narrow = format!("{cmd} module M(a: in u<4>) -> (c: out C) {{ c = C::from_bits(a); }}");
    let error = lower_source(&narrow).unwrap_err();
    assert!(
        matches!(
            error.kind,
            ElabErrorKind::WidthMismatch {
                expected: 8,
                actual: 4,
                ty: Some(_),
            }
        ),
        "{error:?}"
    );
    assert_eq!(error.to_string(), "expected 8 bits for C, found 4");
    let span = error.span;
    assert_eq!(
        &narrow[span.start as usize..span.end as usize],
        "C::from_bits(a)"
    );
}

#[test]
fn destructuring_at_module_level() {
    let source = |outputs: &str, body: &str| {
        format!("{P} module M(a: in u<4>, f: in bool, p: in P) -> ({outputs}) {{ {body} }}")
    };

    let parts = source(
        "o1: out u<4>, o2: out bool, o3: out u<4>, o4: out u<4>,
        o5: out u<4>, o6: out u<4>, o7: out bool",
        "let (h, l) = (a, f);
        let P { x, .. } = p;
        let P { x: px, y: _ } = p;
        let ((a1, a2), b1) = ((a, a), f);
        o1 = h; o2 = l; o3 = x; o4 = px; o5 = a1; o6 = a2; o7 = b1;",
    );
    // `p` is `P { x: 6, y: false }`.
    assert_eq!(simulate(&parts, &[9, 1, 12]), [9, 1, 6, 6, 9, 9, 1]);

    let module = |body: &str| source("y: out bool", &format!("{body} y = f;"));
    let error = |body: &str| lower_error(&module(body));
    let mismatch = lower_source(&module("let (u, v) = p;")).unwrap_err();
    assert!(
        matches!(mismatch.kind, ElabErrorKind::PatternMismatch { .. }),
        "{mismatch:?}"
    );
    assert_eq!(mismatch.to_string(), "this pattern doesn't match `P`");
    assert_eq!(missing_field(&error("let P { x } = p;")), Some("y"));
    assert_eq!(
        error("let (a, b) = (a, f);"),
        ElabErrorKind::DuplicateName(Symbol::from("a"))
    );

    // Nothing reads `h` or `l`, but both lets are still checked.
    lower_source(&source("y: out bool", "let (h, l) = (a, f); y = f;")).unwrap();
    assert_eq!(error("let (h, l) = (a, 1);"), ElabErrorKind::UnsizedValue);
}

#[test]
fn destructuring_in_comb() {
    let source = "module M(t: in (u<4>, bool)) -> (y: out u<4>, z: out bool) {
            comb { let (h, l) = t; y = h; z = l; }
        }";
    assert_eq!(simulate(source, &[0b1011]), [5, 1]);
}

#[test]
fn projections_in_comb() {
    let fields = with_p(
        "p: out P",
        "comb { p = P { x: 0, y: false }; p.x = a; if f { p.y = true; } }",
    );
    assert_eq!(simulate(&fields, &[5, 1]), [11]);
    assert_eq!(simulate(&fields, &[5, 0]), [10]);

    let nested = format!(
        "{P} struct Q {{ inner: P, z: u<2> }}
        module M(a: in u<4>) -> (q: out Q) {{
            comb {{ q = Q {{ inner: P {{ x: 0, y: false }}, z: 0 }}; q.inner.x = a; }}
        }}"
    );
    assert_eq!(simulate(&nested, &[5]), [40]);

    let register = format!(
        "{P} module M(f: in bool) -> (x: out u<4>) {{
            reg s: P = P {{ x: 0, y: false }};
            comb {{ if f {{ s.next.x = s.x +% 1; }} }}
            x = s.x;
        }}"
    );
    let design = lower_source(&register).unwrap();
    let mut simulator = Simulator::new(&design);
    let counts: Vec<u64> = (0..3).map(|_| step_u64(&mut simulator, &[1])[0]).collect();
    assert_eq!(counts, [0, 1, 2]);
}

#[test]
fn driving_one_part_at_a_time() {
    let source = |body: &str| with_p("p: out P, t: out (u<4>, bool)", body);
    let tuple = "t.0 = a; t.1 = !f;";

    assert_eq!(
        simulate(&source(&format!("p.x = a; p.y = f; {tuple}")), &[3, 1]),
        [7, 6]
    );

    for (body, expected) in [
        (
            format!("p.x = a; {tuple}"),
            ElabErrorKind::UndrivenSignal(Symbol::from("p.y")),
        ),
        (
            format!("p.x = a; p.x = a; p.y = f; {tuple}"),
            ElabErrorKind::MultipleDrivers(Symbol::from("p.x")),
        ),
        (
            format!("p = P {{ x: a, y: f }}; p.x = a; {tuple}"),
            ElabErrorKind::MultipleDrivers(Symbol::from("p")),
        ),
        (
            "p = P { x: a, y: f }; t.0 = a;".to_string(),
            ElabErrorKind::UndrivenSignal(Symbol::from("t.1")),
        ),
    ] {
        assert_eq!(lower_error(&source(&body)), expected, "{body}");
    }

    let nested = format!(
        "{P} struct Q {{ inner: P, z: u<2> }}
        module M(a: in u<4>, f: in bool) -> (q: out Q, taps: out [P; 2]) {{
            q.inner.x = a; q.inner.y = f; q.z = 0;
            taps = [P {{ x: a, y: f }}; 2];
        }}"
    );
    assert_eq!(
        lower_error(&nested),
        ElabErrorKind::NotAssignable(Symbol::from("q.inner.x"))
    );
    let element = format!(
        "{P} module M(a: in u<4>, f: in bool) -> (taps: out [P; 2]) {{
            for i in 0..2 {{ taps[i].x = a; taps[i].y = f; }}
        }}"
    );
    assert_eq!(
        lower_error(&element),
        ElabErrorKind::NotAssignable(Symbol::from("taps[0].x"))
    );

    let ripple = "module M(a: in u<2>) -> (y: out bool) {
            let s: (bool, bool);
            s.0 = a[0];
            s.1 = s.0 ^ a[1];
            y = s.1;
        }";
    for (a, y) in [(0b00, 0), (0b01, 1), (0b10, 1), (0b11, 0)] {
        assert_eq!(simulate(ripple, &[a]), [y], "a = {a:#b}");
    }
}

#[test]
fn next_is_a_field_off_registers() {
    let source = "struct N { next: bool, v: u<4> }
        module M(a: in u<4>, f: in bool) -> (y: out bool) {
            let n = N { next: f, v: a };
            y = n.next;
        }";
    assert_eq!(simulate(source, &[0, 1]), [1]);
    assert_eq!(simulate(source, &[15, 0]), [0]);
}

#[test]
fn aggregate_reset_values() {
    let reset = |declaration: &str, ty: &str| {
        format!("{P} module M(a: in u<4>) -> (y: out {ty}) {{ {declaration} y = r; }}")
    };

    let fields = reset("reg r: P = P { x: 3, y: true };", "P");
    assert_eq!(simulate(&fields, &[0]), [7]);
    let elements = reset("reg r: (u<4>, bool) = (2, false);", "(u<4>, bool)");
    assert_eq!(simulate(&elements, &[0]), [4]);

    let scalar = lower_error(&reset("reg r: u<4> = a;", "u<4>"));
    assert_eq!(scalar, ElabErrorKind::NotComptime(Symbol::from("`a`")));
    assert_eq!(
        lower_error(&reset("reg r: P = P { x: a, y: true };", "P")),
        scalar
    );
}
