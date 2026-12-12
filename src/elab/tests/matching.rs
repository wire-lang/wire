use super::*;
use crate::sim::{Simulator, Value};

const STATE: &str = "enum State { Idle, Run(u<4>), Done }";
const OP: &str = "enum Op: u<2> { Add = 0, Sub = 1, Shl = 2 }";

/// The tag of each of `variants` of the enum `name` that `declaration` declares, and the enum's width.
fn enum_tags(declaration: &str, name: &str, variants: &[&str]) -> (Vec<u64>, u32) {
    let outputs: Vec<String> = variants
        .iter()
        .map(|variant| format!("{}: out {name}", variant.to_lowercase()))
        .collect();
    let body: String = variants
        .iter()
        .map(|variant| format!("{} = {name}::{variant};", variant.to_lowercase()))
        .collect();
    let source = format!(
        "{declaration} module M() -> ({}) {{ {body} }}",
        outputs.join(", ")
    );
    let width = lower_source(&source).unwrap().top().outputs[0].width;
    (simulate(&source, &[]), width)
}

/// The error of lowering a module whose input has the type `E` that `declaration` declares.
fn enum_error(declaration: &str) -> ElabErrorKind {
    lower_error(&format!(
        "{declaration} module M(e: in E) -> (y: out bool) {{ y = true; }}"
    ))
}

#[test]
fn enum_layout() {
    let source = format!(
        "{STATE} module M() -> (
            idle: out State, run: out State, done: out State,
            b0: out u<6>, b1: out u<6>, b2: out u<6>
        ) {{
            idle = State::Idle; run = State::Run(5); done = State::Done;
            b0 = idle.bits(); b1 = run.bits(); b2 = done.bits();
        }}"
    );
    let layout = [0b00_0000, 0b01_0101, 0b10_0000];
    assert_eq!(simulate(&source, &[]), [layout, layout].concat());

    let design = lower_source(&source).unwrap();
    let widths: Vec<u32> = design.top().outputs[..3]
        .iter()
        .map(|output| output.width)
        .collect();
    assert_eq!(widths, [6, 6, 6]);
}

#[test]
fn tags() {
    assert_eq!(
        enum_tags("enum E { A, B = 5, C }", "E", &["A", "B", "C"]),
        (vec![0, 5, 6], 3)
    );
    assert_eq!(
        enum_tags("enum E: s<4> { A = -1, B }", "E", &["A", "B"]),
        (vec![0b1111, 0b0000], 4)
    );

    assert!(matches!(
        enum_error("enum E { A = -1 }"),
        ElabErrorKind::ValueOutOfRange { .. }
    ));
    assert_eq!(
        enum_error("enum E: u<2> { A = 4 }"),
        ElabErrorKind::ValueOutOfRange { ty: Ty::U(2) }
    );
    assert_eq!(
        enum_error("enum E { A = 1, B = 1 }"),
        ElabErrorKind::DuplicateTag {
            variant: Symbol::from("B"),
            other: Symbol::from("A"),
        }
    );
    assert_eq!(
        enum_error("enum E: bool { A }"),
        ElabErrorKind::NotInteger(Ty::Bool)
    );
    assert_eq!(
        enum_error("enum E {}"),
        ElabErrorKind::NotPackable(Symbol::from("E"))
    );
}

#[test]
fn encodings() {
    assert_eq!(
        enum_tags(
            "#[encoding(one_hot)] enum E { A, B, C }",
            "E",
            &["A", "B", "C"]
        ),
        (vec![0b001, 0b010, 0b100], 3)
    );
    assert_eq!(
        enum_tags(
            "#[encoding(gray)] enum G { A, B, C, D }",
            "G",
            &["A", "B", "C", "D"]
        ),
        (vec![0, 1, 3, 2], 2)
    );

    assert_eq!(
        enum_error("#[encoding(one_hot)] enum E { A(bool) }"),
        ElabErrorKind::UnknownName(Symbol::from("encoding"))
    );
    assert_eq!(
        enum_error("#[encoding(sideways)] enum E { A, B }"),
        ElabErrorKind::UnknownName(Symbol::from("sideways"))
    );

    // Checked even when nothing uses the enum.
    assert_eq!(
        lower_error("#[encoding(sideways)] enum E { A } module M() -> (y: out bool) { y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("sideways"))
    );
}

#[test]
fn variant_forms() {
    let value = |value: &str| {
        lower_error(&format!(
            "{STATE} module M(a: in u<4>) -> (s: out State) {{ s = {value}; }}"
        ))
    };
    let form = |variant: &str, form| ElabErrorKind::VariantForm {
        variant: Symbol::from(variant),
        form,
    };

    assert_eq!(value("State::Run"), form("Run", "tuple"));
    assert_eq!(value("State::Idle(1)"), form("Idle", "unit"));
    assert_eq!(
        value("State::Run(1, 2)"),
        ElabErrorKind::ArgumentCount {
            callee: Symbol::from("State::Run"),
            expected: 1,
            found: 2,
        }
    );
    assert_eq!(
        value("State::Nope"),
        ElabErrorKind::UnknownName(Symbol::from("Nope"))
    );

    let point = |value: &str| {
        format!(
            "enum M {{ Pt {{ x: u<4>, y: u<4> }} }}
            module Top() -> (p: out M) {{ p = {value}; }}"
        )
    };
    assert_eq!(
        simulate(&point("M::Pt { x: 1, y: 2 }"), &[]),
        [0b0_0001_0010]
    );
    assert!(matches!(
        lower_error(&point("M::Pt { x: 1 }")),
        ElabErrorKind::MissingField { field, .. } if field.as_str() == "y"
    ));
}

#[test]
fn enum_reset_value_and_equality() {
    let source = format!(
        "{STATE} module M() -> (state: out State, same: out bool) {{
            reg s: State = State::Run(3);
            state = s;
            same = s == State::Run(3);
        }}"
    );
    assert_eq!(simulate(&source, &[]), [0b01_0011, 1]);

    assert!(matches!(
        lower_error(&format!(
            "{STATE} {OP} module M() -> (state: out State) {{ reg s: State = Op::Add; state = s; }}"
        )),
        ElabErrorKind::TypeMismatch { .. }
    ));
}

#[test]
fn integer_as_aggregate() {
    for (source, message) in [
        (
            "struct P { x: u<4>, y: bool } module M() -> (p: out P) { p = 5; }".to_string(),
            "an integer cannot be a `P`",
        ),
        (
            format!("{STATE} module M() -> (s: out State) {{ s = 2; }}"),
            "an integer cannot be a `State`",
        ),
    ] {
        let failure = lower_source(&source).unwrap_err();
        assert!(
            matches!(failure.kind, ElabErrorKind::IntegerAsAggregate(_)),
            "{failure:?}"
        );
        assert_eq!(failure.to_string(), message);
    }
}

#[test]
fn from_bits_on_enums() {
    let design = lower_source(&format!(
        "{OP} module M(x: in u<2>) -> (o: out Op) {{ o = Op::from_bits(x); }}"
    ))
    .unwrap();
    let mut simulator = Simulator::new(&design);
    for x in 0..3 {
        simulator.set("x", Bits::from_u64(x, 2)).unwrap();
        assert_eq!(
            simulator.peek("o").unwrap(),
            Value::defined(Bits::from_u64(x, 2)),
            "x = {x}"
        );
    }
    simulator.set("x", Bits::from_u64(3, 2)).unwrap();
    assert_eq!(simulator.peek("o").unwrap(), Value::poison(2));

    let design = lower_source(&format!(
        "{STATE} module M(x: in u<6>) -> (s: out State) {{ s = State::from_bits(x); }}"
    ))
    .unwrap();
    let mut simulator = Simulator::new(&design);
    for (x, s) in [
        (0b10_1111, Value::defined(Bits::from_u64(0b10_0000, 6))),
        (0b01_0110, Value::defined(Bits::from_u64(0b01_0110, 6))),
        (0b11_0000, Value::poison(6)),
    ] {
        simulator.set("x", Bits::from_u64(x, 6)).unwrap();
        assert_eq!(simulator.peek("s").unwrap(), s, "x = {x:#b}");
    }
}

#[test]
fn match_expressions() {
    let alu = format!(
        "{OP} module M(op: in Op, a: in u<8>, b: in u<8>) -> (y: out u<8>) {{
            y = match op {{ Op::Add => a +% b, Op::Sub => a -% b, Op::Shl => a << 1 }};
        }}"
    );
    let results: Vec<u64> = (0..3).map(|op| simulate(&alu, &[op, 200, 56])[0]).collect();
    assert_eq!(results, [0, 144, 144]);

    let left = format!(
        "{STATE} module M(s: in State) -> (left: out u<4>) {{
            left = match s {{ State::Run(n) => n, _ => 0 }};
        }}"
    );
    assert_eq!(simulate(&left, &[0b01_0111]), [7]);
    assert_eq!(simulate(&left, &[0b10_0000]), [0]);

    let kind = "module M(a: in u<8>) -> (kind: out u<2>) {
            kind = match a { 0 => 0, 1..=15 => 1, 0b1???_???? => 3, _ => 2 };
        }";
    let kinds: Vec<u64> = [0, 9, 100, 200]
        .iter()
        .map(|&a| simulate(kind, &[a])[0])
        .collect();
    assert_eq!(kinds, [0, 1, 2, 3]);
}

#[test]
fn guards_and_or_patterns() {
    let guarded = "module M(a: in u<4>) -> (y: out u<2>) {
            y = match a { 0 | 1 => 1, n if n > 0 => 2, _ => 3 };
        }";
    let results: Vec<u64> = [0, 1, 5]
        .iter()
        .map(|&a| simulate(guarded, &[a])[0])
        .collect();
    assert_eq!(results, [1, 1, 2]);

    assert_eq!(
        lower_error("module M(a: in u<4>) -> (y: out u<2>) { y = match a { 0 | n => 1 }; }"),
        ElabErrorKind::UnknownName(Symbol::from("n"))
    );
}

/// `y = value;` in a module with inputs of several types to match on.
fn matching(value: &str) -> String {
    format!(
        "{STATE} module M(
            c: in u<2>, i: in Index<10>, t: in (bool, bool), s: in State,
            x: in s<4>, f: in bool, w: in u<4>
        ) -> (y: out u<4>) {{ y = {value}; }}"
    )
}

#[test]
fn exhaustiveness() {
    for value in [
        "match c { 0 => 0, 1 => 1, 2 => 2, 3 => 3 }",
        "match c { 0b0? => 0, 0b1? => 1 }",
        "match i { 0..=4 => 0, 5..=9 => 1 }",
        "match t { (true, _) => 0, (false, true) => 1, (false, false) => 2 }",
        "match s { State::Idle => 0, State::Run(0) => 1, State::Run(_) => 2, State::Done => 3 }",
        "match x { -8..=-1 => 0, 0..=7 => 1 }",
    ] {
        if let Err(failure) = lower_source(&matching(value)) {
            panic!("{value}: {failure:?}");
        }
    }

    let signed = matching("match x { -8..=-1 => 0, 0..=7 => 1 }");
    assert_eq!(simulate(&signed, &[0, 0, 0, 0, bits(-3, 4), 0, 0]), [0]);
    assert_eq!(simulate(&signed, &[0, 0, 0, 0, 5, 0, 0]), [1]);

    for value in [
        "match c { 0 => 0, 1 => 1, 2 => 2 }",
        "match c { 0 => 0, _ if f => 1 }",
        "match i { 0..=8 => 0 }",
        "match s { State::Idle => 0, State::Run(1) => 1, State::Done => 2 }",
    ] {
        let failure = lower_error(&matching(value));
        assert!(
            matches!(failure, ElabErrorKind::NonExhaustiveMatch { .. }),
            "{value}: {failure:?}"
        );
    }

    let empty = matching("match w { 5..5 => 1, _ => 0 }");
    assert_eq!(simulate(&empty, &[0, 0, 0, 0, 0, 0, 5]), [0]);
}

#[test]
fn range_ends() {
    // An exclusive range may end one past the type's last value.
    for value in ["match i { 0..10 => 0 }", "match w { 0..16 => 0 }"] {
        if let Err(failure) = lower_source(&matching(value)) {
            panic!("{value}: {failure:?}");
        }
    }

    for value in [
        "match w { 0..17 => 0, _ => 1 }",
        "match w { 5..=16 => 0, _ => 1 }",
    ] {
        assert_eq!(
            lower_error(&matching(value)),
            ElabErrorKind::ValueOutOfRange { ty: Ty::U(4) },
            "{value}"
        );
    }

    // An empty range has no values to check, and matches nothing.
    let empty = matching("match w { 0..0 => 1, _ => 0 }");
    assert_eq!(simulate(&empty, &[0, 0, 0, 0, 0, 0, 0]), [0]);
}

#[test]
fn exhaustiveness_stays_fast() {
    // One arm per bit: splitting down to single values would take 2^32 regions.
    let per_bit = |last: &str| {
        let arms: String = (0..32)
            .map(|bit| {
                let pattern: String = (0..32)
                    .rev()
                    .map(|i| if i == bit { '1' } else { '?' })
                    .collect();
                format!("0b{pattern} => 1, ")
            })
            .collect();
        format!("module M(a: in u<32>) -> (y: out u<1>) {{ y = match a {{ {arms}{last} }}; }}")
    };
    for last in ["_ => 0", "0 => 0"] {
        if let Err(failure) = lower_source(&per_bit(last)) {
            panic!("{last}: {failure:?}");
        }
    }

    let arms: String = (0..4096)
        .map(|value| format!("{value} => {}, ", value % 7))
        .collect();
    let table = format!("module M(a: in u<12>) -> (y: out u<3>) {{ y = match a {{ {arms} }}; }}");
    assert_eq!(simulate(&table, &[1234]), [1234 % 7]);
}

#[test]
fn exhaustiveness_has_a_step_limit() {
    // 250 random patterns that each fix three of 50 bits, from a fixed seed.
    // Deciding whether they cover every value takes more than the step limit.
    let mut state: u64 = 7;
    let mut next = |bound: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((state >> 33) % bound).unwrap()
    };
    let arms: String = (0..250)
        .map(|_| {
            let mut bits = ['?'; 50];
            let mut fixed = 0;
            while fixed < 3 {
                let at = next(50);
                if bits[at] == '?' {
                    bits[at] = if next(2) == 0 { '0' } else { '1' };
                    fixed += 1;
                }
            }
            format!("0b{} => 1, ", bits.iter().collect::<String>())
        })
        .collect();
    let source = format!("module M(a: in u<50>) -> (y: out u<1>) {{ y = match a {{ {arms}}}; }}");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ElaborationLimit(Limit::Steps(Symbol::from("M")))
    );
}

#[test]
fn pattern_errors() {
    for (value, expected) in [
        (
            "match c { 0b1?1 => 0, _ => 1 }",
            ElabErrorKind::WidthMismatch {
                expected: 2,
                actual: 3,
                ty: None,
            },
        ),
        (
            "match c { 5 => 0, _ => 1 }",
            ElabErrorKind::ValueOutOfRange { ty: Ty::U(2) },
        ),
        (
            "match w { (a, b) => 0 }",
            ElabErrorKind::PatternMismatch {
                ty: Symbol::from("u<4>"),
            },
        ),
        (
            "match s { State::Run { n } => n, _ => 0 }",
            ElabErrorKind::VariantForm {
                variant: Symbol::from("Run"),
                form: "tuple",
            },
        ),
    ] {
        assert_eq!(lower_error(&matching(value)), expected, "{value}");
    }

    let wrong_enum = lower_error(&format!(
        "{OP} {}",
        matching("match s { Op::Add => 0, _ => 1 }")
    ));
    assert!(
        matches!(wrong_enum, ElabErrorKind::PatternMismatch { .. }),
        "{wrong_enum:?}"
    );
}

/// A state machine that counts down from 3 once started.
const FSM: &str = "enum State { Idle, Run(u<4>), Done }

    module Fsm(start: in bool) -> (busy: out bool, left: out u<4>) {
        reg state: State = State::Idle;
        comb {
            match state {
                State::Idle => { if start { state.next = State::Run(3); } }
                State::Run(0) => { state.next = State::Done; }
                State::Run(n) => { state.next = State::Run(n -% 1); }
                State::Done => { state.next = State::Idle; }
            }
        }
        busy = match state { State::Run(_) => true, _ => false };
        left = match state { State::Run(n) => n, _ => 0 };
    }";

#[test]
fn match_in_comb() {
    let design = lower_source(FSM).unwrap();
    let mut simulator = Simulator::new(&design);
    let steps: Vec<Vec<u64>> = (0..7).map(|_| step_u64(&mut simulator, &[1])).collect();
    // Idle, Run(3), Run(2), Run(1), Run(0), Done, Idle.
    assert_eq!(
        steps,
        [[0, 0], [1, 3], [1, 2], [1, 1], [1, 0], [0, 0], [0, 0]]
    );

    // The last arm has a guard, so the chain ends in a default that no value reaches.
    let guarded = "module M(a: in u<2>, f: in bool) -> (y: out u<2>) {
            comb { match a { 0 | 1 => { y = 1; } 2 | 3 => { y = 2; } _ if f => { y = 3; } } }
        }";
    assert_eq!(simulate(guarded, &[0, 1]), [1]);
    assert_eq!(simulate(guarded, &[3, 1]), [2]);

    // Arms after one that takes every value are never reached, but still checked.
    let unreachable = "module M(a: in u<2>) -> (y: out u<2>) {
            comb { match a { _ => { y = a; } 0 => { y = missing; } } }
        }";
    assert_eq!(
        lower_error(unreachable),
        ElabErrorKind::UnknownName(Symbol::from("missing"))
    );

    let incomplete = "module M(a: in u<2>) -> (y: out u<2>) {
            comb { match a { 0 => { y = 1; } _ => {} } }
        }";
    assert_eq!(
        lower_error(incomplete),
        ElabErrorKind::IncompleteAssignment(Symbol::from("y"))
    );
}

#[test]
fn generate_match() {
    let module = |body: &str| {
        format!("module M(a: in u<4>) -> (y: out u<4>) {{ const W: uint = 8; {body} }}")
    };

    // The other arm names nothing that exists, so it must not be elaborated.
    let first = module("match W { 8 => { y = a; } _ => { y = missing; } }");
    assert_eq!(simulate(&first, &[5]), [5]);

    let counter = module("match W { n => { reg r: u<4> = 0; r.next = r +% 1; y = r; } }");
    let design = lower_source(&counter).unwrap();
    let register = design
        .top()
        .nodes
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Reg { .. }))
        .expect("the arm declares a register");
    assert_eq!(register.name, Some(Symbol::from("r")));
    assert!(register.iteration.is_empty());

    let bound = module("match W { n if n > 4 => { y = n; } _ => { y = 0; } }");
    assert_eq!(simulate(&bound, &[0]), [8]);

    assert!(matches!(
        lower_error(&module("match W { 1 => { y = a; } }")),
        ElabErrorKind::NonExhaustiveMatch { .. }
    ));
    assert_eq!(
        lower_error(&module("match a { _ => { y = a; } }")),
        ElabErrorKind::HardwareControlOutsideComb
    );

    let in_comb = module("comb { match W { 8 => { y = a; } _ => { y = missing; } } }");
    assert_eq!(simulate(&in_comb, &[6]), [6]);
    let as_value = module("y = match W { n => n };");
    assert_eq!(simulate(&as_value, &[0]), [8]);

    let flag = "const F: bool = true; module M() -> (y: out u<4>) { y = match F { false => 1 }; }";
    assert_eq!(
        lower_error(flag),
        ElabErrorKind::NonExhaustiveMatch {
            ty: Symbol::from("bool")
        }
    );
}

#[test]
fn generate_match_guards() {
    let module = |body: &str| {
        format!(
            "module M(a: in u<4>, en: in bool) -> (y: out u<4>) {{
                const N: uint = 0;
                const W: uint = 8;
                {body}
            }}"
        )
    };

    // Arms after the one that ends the chain are never evaluated, so nothing divides by `N`.
    let first = module("match N { 0 => { y = a; } _ if 8 / N > 1 => { y = !a; } _ => { y = a; } }");
    assert_eq!(simulate(&first, &[5, 0]), [5]);

    // A guard that reads hardware keeps its arm as an alternative.
    for source in [
        module("comb { match W { 8 if en => { y = a; } 8 => { y = !a; } _ => { y = 0; } } }"),
        module("y = match W { 8 if en => a, _ => !a };"),
    ] {
        assert_eq!(simulate(&source, &[5, 1]), [5], "{source}");
        assert_eq!(simulate(&source, &[5, 0]), [10], "{source}");
    }

    assert_eq!(
        lower_error(&module(
            "match W { 8 if en => { y = a; } _ => { y = !a; } }"
        )),
        ElabErrorKind::HardwareControlOutsideComb
    );
    assert_eq!(
        lower_error(&module("comb { match W { 8 if en => { y = a; } } }")),
        ElabErrorKind::NonExhaustiveMatch {
            ty: Symbol::from("u<4>")
        }
    );
}

#[test]
fn comptime_bit_patterns() {
    // A 2-bit pattern holds only the values 0 to 3.
    for (n, y) in [("3", 5), ("6", 10), ("-1", 10)] {
        let source = format!(
            "const N: int = {n};
            module M(a: in u<4>) -> (y: out u<4>) {{
                match N {{ 0b1? => {{ y = a; }} _ => {{ y = !a; }} }}
            }}"
        );
        assert_eq!(simulate(&source, &[5]), [y], "N = {n}");
    }
}

#[test]
fn let_patterns() {
    let wrap = "enum Wrap { V(u<4>, bool) }
        module M(w: in Wrap) -> (x_out: out u<4>, f_out: out bool) {
            let Wrap::V(x, f) = w;
            x_out = x;
            f_out = f;
        }";
    // Tag 0, then 10, then true.
    assert_eq!(simulate(wrap, &[0b010101]), [10, 1]);

    let refutable = |body: &str| {
        lower_error(&format!(
            "{STATE} module M(s: in State, t: in (u<4>, bool)) -> (y: out bool) {{ {body} y = true; }}"
        ))
    };
    for body in ["let State::Run(n) = s;", "let (0, b) = t;"] {
        let failure = refutable(body);
        assert!(
            matches!(failure, ElabErrorKind::NonExhaustiveMatch { .. }),
            "{body}: {failure:?}"
        );
    }

    let in_comb = format!(
        "{STATE} module M(t: in (u<4>, bool)) -> (y: out u<4>) {{
            comb {{ let (n, _) = t; y = n; }}
        }}"
    );
    // 9, then true.
    assert_eq!(simulate(&in_comb, &[0b10011]), [9]);
}

#[test]
fn names_in_patterns_and_constants() {
    let module = |constant: &str, body: &str| {
        format!(
            "struct P {{ x: u<4>, y: bool }}
            {constant}
            module M(p: in P) -> (y: out u<4>) {{ {body} }}"
        )
    };
    let file = "const x: uint = 3;";
    // `x` is 9 and `y` is true.
    let p = (9 << 1) | 1;
    let lets = [
        "comb { let P { x, .. } = p; y = x; }",
        "let P { x, .. } = p; y = x;",
    ];

    // In a `let`, every name binds, hiding a file constant.
    for body in lets {
        assert_eq!(simulate(&module(file, body), &[p]), [9], "{body}");
    }

    // A name of the module body can't be bound again.
    for body in lets {
        let source = module("", &format!("const x: uint = 3; {body}"));
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::DuplicateName(Symbol::from("x")),
            "{body}"
        );
    }

    // In a `match` arm, `P { x, .. }` is short for `P { x: x, .. }`, which matches the constant.
    let matched = module(file, "y = match p { P { x, .. } => 1, _ => 0 };");
    assert_eq!(simulate(&matched, &[(3 << 1) | 1]), [1]);
    assert_eq!(simulate(&matched, &[p]), [0]);

    // Claiming targets and lowering must agree that `x` is the constant, or
    // they decide the `if` differently.
    for constant in ["const x: u<4> = 3;", file] {
        let source = module(
            constant,
            "reg r: u<4> = 0;
            comb { match p { P { x, .. } => { if x == 9 { r.next = 1; } } _ => {} } }
            y = r;",
        );
        if let Err(failure) = lower_source(&source) {
            panic!("{constant}: {failure:?}");
        }
    }
}

#[test]
fn alternatives_bind_no_names_and_strings_match_no_hardware() {
    let source = "module M(a: in u<4>) -> (y: out u<2>) { y = match a { 0 | n => 1 }; }";
    let error = lower_source(source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::UnknownName(Symbol::from("n")));
    assert_eq!(error.labels[0].1, "alternatives of `|` bind no names");

    assert!(matches!(
        lower_error(
            "module M(a: in u<4>) -> (y: out bool) { y = match a { \"x\" => true, _ => false }; }"
        ),
        ElabErrorKind::PatternMismatch { .. }
    ));
}

#[test]
fn variant_tests_and_values_are_labelled() {
    use crate::ir::{EnumId, Label};
    let design = lower_source(&format!(
        "{STATE} module M(s: in State) -> (y: out bool, n: out State) {{
            y = match s {{ State::Run(_) => true, _ => false }};
            n = State::Done;
        }}"
    ))
    .unwrap();
    assert_eq!(design.enums.len(), 1);
    let enumeration = &design.enums[0];
    assert_eq!(enumeration.name.as_str(), "State");
    assert_eq!(enumeration.item.as_str(), "State");
    assert_eq!(enumeration.arguments, "");
    let variants: Vec<(&str, u64)> = enumeration
        .variants
        .iter()
        .map(|(name, tag)| (name.as_str(), tag.to_biguint().try_into().unwrap()))
        .collect();
    assert_eq!(variants, [("Idle", 0), ("Run", 1), ("Done", 2)]);

    let module = design.top();
    let labels: Vec<(Label, &NodeKind)> = module
        .nodes
        .iter()
        .filter_map(|node| node.label.map(|label| (label, &node.kind)))
        .collect();
    let id = EnumId(0);
    assert!(labels.iter().any(|(label, kind)| {
        *label == Label::Tag(id) && matches!(kind, NodeKind::Slice { lo: 4, .. })
    }));
    for variant in [1, 2] {
        assert!(labels.iter().any(|(label, kind)| {
            *label
                == Label::Variant {
                    enumeration: id,
                    variant,
                }
                && matches!(kind, NodeKind::Const(_))
        }));
    }
    assert!(labels.iter().all(|(label, kind)| match label {
        Label::Tag(_) => matches!(kind, NodeKind::Slice { .. }),
        Label::Variant { .. } => matches!(kind, NodeKind::Const(_)),
    }));
}

#[test]
fn a_generic_enum_records_its_arguments() {
    let design = lower_source(
        "enum Slot<T> { Empty, Full(T) }
        module M(a: in u<8>) -> (y: out Slot<u<8>>) { y = Slot::Full(a); }",
    )
    .unwrap();
    let enumeration = &design.enums[0];
    assert_eq!(enumeration.name.as_str(), "Slot");
    assert_eq!(enumeration.arguments, "_u8");
}
