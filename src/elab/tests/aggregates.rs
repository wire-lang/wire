use super::*;
use crate::elab::error::Limit;
use crate::sim::{Simulator, Value};

const P: &str = "struct P { x: u<4>, y: bool }";

/// `body` in a module with inputs `a: u<4>` and `f: bool`, next to struct `P`.
fn with_p(outputs: &str, body: &str) -> String {
    format!("{P} module M(a: u<4>, f: bool) -> ({outputs}) {{ {body} }}")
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
        "p: P, x: u<4>, y: bool, bits: u<5>",
        "p = P { x: a, y: f }; x = p.x; y = p.y; bits = p.bits();",
    );
    assert_eq!(simulate(&source, &[0b1010, 1]), [21, 10, 1, 21]);
}

#[test]
fn tuples() {
    let source = "module M(a: u<4>, f: bool) -> (
            t: (u<4>, bool), first: u<4>, second: bool, c: (u<4>, bool)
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
            with_p("p: P", &format!("p = {value};"))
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
        lower_error(&format!("{P} module M(p: P) -> (y: bool) {{ y = p.z; }}")),
        ElabErrorKind::UnknownName(Symbol::from("z"))
    );
    assert!(matches!(
        lower_error("module M(t: (u<4>, bool)) -> (y: bool) { y = t.2; }"),
        ElabErrorKind::IndexOutOfRange { index: 2, .. }
    ));
    assert_eq!(
        lower_error("module M(a: u<4>) -> (y: bool) { y = a.x; }"),
        ElabErrorKind::UnknownName(Symbol::from("x"))
    );
}

#[test]
fn structs_are_nominal_tuples_are_structural() {
    assert!(matches!(
        lower_error(
            "struct A { v: u<4> } struct B { v: u<4> }
            module M(a: A) -> (b: B) { b = a; }"
        ),
        ElabErrorKind::TypeMismatch { .. }
    ));

    lower_source(
        "module M(a: u<4>, f: bool) -> (y: (u<4>, bool)) {
            let t: (u<4>, bool) = (a, f);
            let s: (u<4>, bool) = t;
            y = s;
        }",
    )
    .unwrap();
}

#[test]
fn aliases_and_cycles() {
    lower_source("type Byte = u<8>; module M(a: Byte) -> (y: u<8>) { y = a; }").unwrap();

    assert!(matches!(
        lower_error("type A = B; type B = A; module M(a: A) -> (y: bool) { y = true; }"),
        ElabErrorKind::ElaborationLimit(Limit::Type(_))
    ));
    assert_eq!(
        lower_error("struct S { s: S, v: bool } module M(a: S) -> (y: bool) { y = true; }"),
        ElabErrorKind::ElaborationLimit(Limit::Type(Symbol::from("S")))
    );
    assert_eq!(
        lower_error("struct M { v: bool } module M() -> (y: bool) { y = true; }"),
        ElabErrorKind::DuplicateName(Symbol::from("M"))
    );
}

#[test]
fn empty_types_are_not_packable() {
    assert_eq!(
        lower_error("struct E {} module M(a: E) -> (y: bool) { y = true; }"),
        ElabErrorKind::NotPackable(Symbol::from("E"))
    );
    assert_eq!(
        lower_error("module M(a: ()) -> (y: bool) { y = true; }"),
        ElabErrorKind::NotPackable(Symbol::from("()"))
    );
}

#[test]
fn equality() {
    let source = format!(
        "{P} module M(p: P, q: P, a: u<4>, f: bool, t: (u<4>, bool))
            -> (same: bool, also: bool) {{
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
        "{cmd} module M(x: u<8>) -> (c: C) {{ c = C::from_bits(x); }}"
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
        module M(x: u<6>) -> (s: Slots) { s = Slots::from_bits(x); }",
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
        module M(x: u<8>) -> (y: u<8>) { y = Byte::from_bits(x); }";
    assert_eq!(simulate(byte, &[0xa5]), [0xa5]);

    let narrow = format!("{cmd} module M(a: u<4>) -> (c: C) {{ c = C::from_bits(a); }}");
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
        format!("{P} module M(a: u<4>, f: bool, p: P) -> ({outputs}) {{ {body} }}")
    };

    let parts = source(
        "o1: u<4>, o2: bool, o3: u<4>, o4: u<4>,
        o5: u<4>, o6: u<4>, o7: bool",
        "let (h, l) = (a, f);
        let P { x, .. } = p;
        let P { x: px, y: _ } = p;
        let ((a1, a2), b1) = ((a, a), f);
        o1 = h; o2 = l; o3 = x; o4 = px; o5 = a1; o6 = a2; o7 = b1;",
    );
    // `p` is `P { x: 6, y: false }`.
    assert_eq!(simulate(&parts, &[9, 1, 12]), [9, 1, 6, 6, 9, 9, 1]);

    let module = |body: &str| source("y: bool", &format!("{body} y = f;"));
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
    lower_source(&source("y: bool", "let (h, l) = (a, f); y = f;")).unwrap();
    assert_eq!(error("let (h, l) = (a, 1);"), ElabErrorKind::UnsizedValue);
}

#[test]
fn destructuring_in_comb() {
    let source = "module M(t: (u<4>, bool)) -> (y: u<4>, z: bool) {
            comb { let (h, l) = t; y = h; z = l; }
        }";
    assert_eq!(simulate(source, &[0b1011]), [5, 1]);
}

#[test]
fn projections_in_comb() {
    let fields = with_p(
        "p: P",
        "comb { p = P { x: 0, y: false }; p.x = a; if f { p.y = true; } }",
    );
    assert_eq!(simulate(&fields, &[5, 1]), [11]);
    assert_eq!(simulate(&fields, &[5, 0]), [10]);

    let nested = format!(
        "{P} struct Q {{ inner: P, z: u<2> }}
        module M(a: u<4>) -> (q: Q) {{
            comb {{ q = Q {{ inner: P {{ x: 0, y: false }}, z: 0 }}; q.inner.x = a; }}
        }}"
    );
    assert_eq!(simulate(&nested, &[5]), [40]);

    let register = format!(
        "{P} module M(f: bool) -> (x: u<4>) {{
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
    let source = |body: &str| with_p("p: P, t: (u<4>, bool)", body);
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
        module M(a: u<4>, f: bool) -> (q: Q, taps: [P; 2]) {{
            q.inner.x = a; q.inner.y = f; q.z = 0;
            taps = [P {{ x: a, y: f }}; 2];
        }}"
    );
    assert_eq!(
        lower_error(&nested),
        ElabErrorKind::NotAssignable(Symbol::from("q.inner.x"))
    );
    let element = format!(
        "{P} module M(a: u<4>, f: bool) -> (taps: [P; 2]) {{
            for i in 0..2 {{ taps[i].x = a; taps[i].y = f; }}
        }}"
    );
    assert_eq!(
        lower_error(&element),
        ElabErrorKind::NotAssignable(Symbol::from("taps[0].x"))
    );

    let ripple = "module M(a: u<2>) -> (y: bool) {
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
        module M(a: u<4>, f: bool) -> (y: bool) {
            let n = N { next: f, v: a };
            y = n.next;
        }";
    assert_eq!(simulate(source, &[0, 1]), [1]);
    assert_eq!(simulate(source, &[15, 0]), [0]);
}

#[test]
fn aggregate_reset_values() {
    let reset = |declaration: &str, ty: &str| {
        format!("{P} module M(a: u<4>) -> (y: {ty}) {{ {declaration} y = r; }}")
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

#[test]
fn field_and_element_reads_are_labelled() {
    use crate::ir::{Label, NodeKind};

    let design = lower_source(
        "struct P { x: u<4>, y: u<4> }
        struct One { only: u<4> }
        module M(p: P, t: (u<4>, bool), a: [u<4>; 2], one: One, i: u<1>) -> (
            o0: u<4>, o1: bool, o2: u<4>, o3: u<4>, o4: u<4>, o5: u<4>,
        ) {
            o0 = p.x;
            o1 = t.1;
            o2 = a[1];
            o3 = one.only;
            o4 = a[i];
            let P { x, y } = p;
            o5 = x +% y;
        }",
    )
    .unwrap();
    let labels: Vec<(Label, u32)> = design
        .top()
        .nodes
        .iter()
        .filter_map(|node| match (&node.label, node.kind) {
            (Some(label), NodeKind::Slice { lo, .. }) => Some((label.clone(), lo)),
            (None, _) => None,
            (Some(label), kind) => panic!("{label:?} on {kind:?}"),
        })
        .collect();
    assert_eq!(
        labels,
        [
            (Label::Field("x".into()), 4),
            (Label::Field("1".into()), 0),
            (Label::Element("1".into()), 4),
        ]
    );
}

#[test]
fn a_part_of_a_part_is_one_slice_of_the_value() {
    use crate::ir::{Label, NodeKind};

    let design = lower_source(
        "struct In { a: u<4>, b: u<4> }
        struct Out { k: bool, inner: In, pair: (u<2>, [u<3>; 2]) }
        module M(o: Out, r: [In; 2]) -> (y0: u<4>, y1: u<4>, y2: u<3>) {
            y0 = o.inner.a;
            y1 = r[1].b;
            y2 = o.pair.1[0];
        }",
    )
    .unwrap();
    let top = design.top();
    let driver = |output: usize| {
        let node = top.node(top.outputs[output].node());
        let NodeKind::Wire { driver } = node.kind else {
            return node;
        };
        top.node(driver)
    };
    let part = |output: usize| {
        let node = driver(output);
        let NodeKind::Slice { value, lo } = node.kind else {
            panic!("{:?}", node.kind);
        };
        let input = matches!(top.node(value).kind, NodeKind::Input(_));
        (node.label.clone().unwrap(), lo, input)
    };
    assert_eq!(part(0), (Label::Field("inner_a".into()), 12, true));
    assert_eq!(part(1), (Label::Field("1_b".into()), 8, true));
    assert_eq!(part(2), (Label::Element("pair_1_0".into()), 0, true));
}

#[test]
fn struct_and_tuple_ports_have_layouts() {
    let design = lower_source(
        "struct In { a: u<4>, b: bool }
        struct Out<T> { inner: In, rest: [T; 2], last: (bool, T) }
        module M(p: Out<u<2>>, t: (u<4>, bool), plain: u<8>, a: [In; 2]) -> (y: In, z: u<5>) {
            y = p.inner;
            z = t.0 ++ t.1;
        }",
    )
    .unwrap();
    let top = design.top();
    let fields = |layout: &crate::ir::Layout| -> Vec<(String, u32, u32)> {
        let fields = layout.fields.iter();
        fields
            .map(|field| (field.name.clone(), field.lo, field.width))
            .collect()
    };

    let p = top.inputs[0].layout.as_ref().unwrap();
    assert_eq!(p.ty, "Out<u<2>>");
    assert_eq!(
        fields(p),
        [
            ("inner.a".to_string(), 8, 4),
            ("inner.b".to_string(), 7, 1),
            ("rest".to_string(), 3, 4),
            ("last.0".to_string(), 2, 1),
            ("last.1".to_string(), 0, 2),
        ]
    );
    let t = top.inputs[1].layout.as_ref().unwrap();
    assert_eq!(t.ty, "(u<4>, bool)");
    assert_eq!(
        fields(t),
        [("0".to_string(), 1, 4), ("1".to_string(), 0, 1)]
    );
    assert_eq!(top.inputs[2].layout, None);
    assert_eq!(top.inputs[3].layout, None);
    let y = top.outputs[0].layout.as_ref().unwrap();
    assert_eq!(y.ty, "In");
    assert_eq!(top.outputs[1].layout, None);
}
