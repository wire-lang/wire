use super::*;
use crate::elab::error::{GenericProblem, Limit};

const COUNTER: &str =
    "module Counter<const W: uint>(en: in bool) -> (count: out u<W>, wrap: out bool) {
    reg c: u<W> = 0;
    let at_max = c == (1 << W) - 1;
    c.next = if en { c +% 1 } else { c };
    wrap = en && at_max;
    count = c;
}";

/// The value of comptime `expr`, read through an `s<32>` output.
fn evaluate(expr: &str) -> u64 {
    let source = format!("const Q: int = {expr}; module M() -> (y: out s<32>) {{ y = Q; }}");
    simulate(&source, &[])[0]
}

/// The error of a file `const` holding `expr`.
fn const_error(expr: &str) -> ElabErrorKind {
    lower_error(&format!(
        "const Q = {expr}; module M() -> (y: out bool) {{ y = true; }}"
    ))
}

/// The labels of `source`'s error, each as the source text it points at.
fn labels(source: &str) -> Vec<(&str, String)> {
    let error = lower_source(source).unwrap_err();
    error
        .labels
        .into_iter()
        .map(|(span, label)| (&source[span.start as usize..span.end as usize], label))
        .collect()
}

/// Where the error points in `source`.
fn error_at(source: &str) -> usize {
    lower_source(source).unwrap_err().span.start as usize
}

/// How messages name each module: `Delay::<8>`.
fn written(design: &Design) -> Vec<&str> {
    design
        .modules
        .iter()
        .map(|module| module.written.as_str())
        .collect()
}

#[test]
fn integer_semantics() {
    for (expr, expected) in [
        ("-7 / 2", -3),
        ("-7 % 2", -1),
        ("7 / -2", -3),
        ("7 % -2", 1),
        ("-8 >> 1", -4),
        ("-7 >> 1", -4),
        ("!5", -6),
        ("-1 & 0xff", 255),
        ("(1 << 70) >> 68", 4),
    ] {
        assert_eq!(evaluate(expr), bits(expected, 32), "{expr}");
    }
}

#[test]
fn comparisons_give_bools() {
    let source = "const B: bool = 3 < 4; module M() -> (y: out bool) { y = B; }";
    assert_eq!(simulate(source, &[]), [1]);
}

#[test]
fn logical_operators_evaluate_both_operands() {
    let module = |item: &str| format!("{item} module M() -> (y: out bool) {{ y = true; }}");
    assert_eq!(
        lower_error(&module("const B: bool = false && 5;")),
        ElabErrorKind::IntegerAsBool
    );
    assert_eq!(
        lower_error(&module("const C = false && C;")),
        ElabErrorKind::ElaborationLimit(Limit::Constant(Symbol::from("C")))
    );
    assert_eq!(
        const_error("false && (1 / 0 == 0)"),
        ElabErrorKind::DivisionByZero
    );
}

#[test]
fn evaluation_errors() {
    for (expr, expected) in [
        ("1 / 0", ElabErrorKind::DivisionByZero),
        ("1 % 0", ElabErrorKind::DivisionByZero),
        ("1 +% 2", ElabErrorKind::UnsizedValue),
        ("true + 1", ElabErrorKind::NotInteger(Ty::Bool)),
        ("1 && true", ElabErrorKind::IntegerAsBool),
        (
            "1 << -1",
            ElabErrorKind::ShiftOutOfRange {
                amount: BigInt::from(-1),
                ty: None,
            },
        ),
        (
            "1 << 100000",
            ElabErrorKind::Unsupported("shift amounts above 65536"),
        ),
    ] {
        assert_eq!(const_error(expr), expected, "{expr}");
    }

    let source = "const Q = 1 / (2 - 2); module M() -> (y: out bool) { y = true; }";
    let error = lower_source(source).unwrap_err();
    let divisor = &source[error.span.start as usize..error.span.end as usize];
    assert_eq!(divisor, "(2 - 2)");
}

#[test]
fn the_spec_counter_wraps() {
    let source = format!(
        "{COUNTER}
        #[top]
        module Top(en: in bool) -> (count: out u<3>, wrap: out bool) {{
            let ctr = Counter::<3>(en);
            count = ctr.count;
            wrap = ctr.wrap;
        }}"
    );
    let design = lower_source(&source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);

    let steps: Vec<Vec<u64>> = (0..9).map(|_| step_u64(&mut simulator, &[1])).collect();
    let expected: Vec<Vec<u64>> = [0, 1, 2, 3, 4, 5, 6, 7, 0]
        .into_iter()
        .map(|count| vec![count, u64::from(count == 7)])
        .collect();
    assert_eq!(steps, expected);
}

#[test]
fn arithmetic_in_port_types() {
    let source = "module Wide<const W: uint>(a: in u<W>) -> (y: out u<W + 1>, z: out u<{W << 1}>) {
            y = a as u<W + 1>;
            z = a as u<{W << 1}>;
        }
        #[top]
        module Top(a: in u<4>) -> (y: out u<5>, z: out u<8>) {
            let wide = Wide::<4>(a);
            y = wide.y;
            z = wide.z;
        }";
    assert_eq!(simulate(source, &[9]), [9, 9]);
}

#[test]
fn every_spelling_of_eight_is_one_module() {
    let source = "module Delay<const W: uint = 2 * 4>(d: in u<W>) -> (q: out u<W>) {
            reg r: u<W> = 0;
            r.next = d;
            q = r;
        }
        module Pass<const W: uint>(d: in u<8>) -> (q: out u<8>) { q = Delay::<W * 2>(d); }
        #[top]
        module Top(a: in u<8>) -> (w: out u<8>, x: out u<8>, y: out u<8>, z: out u<8>) {
            w = Delay::<8>(a);
            x = Delay::<{4 * 2}>(a);
            y = Pass::<4>(a);
            z = Delay(a);
        }";
    let design = lower_source(source).unwrap();
    assert_eq!(written(&design), ["Delay::<8>", "Pass::<4>", "Top"]);
}

#[test]
fn file_constants_in_any_order() {
    let source = "const A: uint = B + 1;
        const B: uint = 2;
        module M(a: in u<A>) -> (y: out u<A>) { y = a; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.top().inputs[0].width, 3);

    let cycle = lower_error("const A = B; const B = A; module M() -> (y: out bool) { y = true; }");
    assert_eq!(
        cycle,
        ElabErrorKind::ElaborationLimit(Limit::Constant(Symbol::from("A")))
    );
    assert_eq!(cycle.to_string(), "`A` depends on itself");
}

/// `length` constants, each declared before the one it depends on.
fn chain(length: usize) -> String {
    let mut source: String = (0..length - 1)
        .map(|index| format!("const C{index}: uint = C{} + 1;\n", index + 1))
        .collect();
    source += &format!(
        "const C{}: uint = 0;\nmodule M() -> (y: out u<8>) {{ y = C0; }}",
        length - 1
    );
    source
}

#[test]
fn constants_nest_at_most_256_deep() {
    assert_eq!(simulate(&chain(256), &[]), [255]);

    for length in [257, 300] {
        let deep = chain(length);
        assert_eq!(
            lower_error(&deep),
            ElabErrorKind::ElaborationLimit(Limit::Depth),
            "{length}"
        );
        assert_eq!(
            error_at(&deep),
            deep.find("= C256 ").unwrap() + 2,
            "{length}"
        );
    }

    assert_eq!(
        Limit::Depth.to_string(),
        "calls and constants nest more than 256 deep"
    );
}

#[test]
fn module_constants_in_port_types() {
    let source = "module M(a: in u<N>) -> (y: out u<N>) { const N: uint = 4; y = a; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.top().inputs[0].width, 4);

    let cycle = "module M() -> (y: out bool) { const P: uint = Q; const Q: uint = P; y = true; }";
    assert_eq!(
        lower_error(cycle),
        ElabErrorKind::ElaborationLimit(Limit::Constant(Symbol::from("P")))
    );
}

#[test]
fn typed_constants() {
    let mask =
        |body: &str, ports: &str| format!("const MASK: u<8> = 0xf0; module M{ports} {{ {body} }}");

    let and = mask("y = a & MASK;", "(a: in u<8>) -> (y: out u<8>)");
    assert_eq!(simulate(&and, &[0x3c]), [0x30]);

    let narrow = mask("y = c & MASK;", "(c: in u<4>) -> (y: out u<4>)");
    assert_eq!(
        lower_error(&narrow),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(4),
            actual: Ty::U(8)
        }
    );

    // MASK keeps its type, so the comparison sees all of 0xf0.
    let compare = mask("y = c == MASK;", "(c: in u<4>) -> (y: out bool)");
    assert_eq!(simulate(&compare, &[0]), [0]);

    let not = mask("y = a & !MASK;", "(a: in u<8>) -> (y: out u<8>)");
    assert_eq!(simulate(&not, &[0xff]), [0x0f]);

    let sum = mask("let x = MASK + 1; y = x;", "() -> (y: out u<9>)");
    assert_eq!(simulate(&sum, &[]), [241]);

    let width = mask("y = a;", "(a: in u<{MASK / 16}>) -> (y: out u<15>)");
    assert_eq!(lower_source(&width).unwrap().top().inputs[0].width, 15);

    let constant = "const MASK: u<8> = 0xf0;
        const B: u<9> = MASK + 1;
        module M() -> (y: out u<9>) { y = B; }";
    assert_eq!(simulate(constant, &[]), [241]);

    let module = |item: &str| format!("{item} module M() -> (y: out bool) {{ y = true; }}");
    assert_eq!(
        lower_error(&module("const M4: u<4> = 16;")),
        ElabErrorKind::ValueOutOfRange { ty: Ty::U(4) }
    );
    assert_eq!(
        lower_error(&module("const X: uint = -1;")),
        ElabErrorKind::ComptimeTypeMismatch(Box::new(ComptimeMismatch {
            name: Some(Symbol::from("X")),
            expected: Symbol::from("a `uint`"),
            found: Symbol::from("`-1`"),
        }))
    );
    assert_eq!(
        lower_error(&module("const B: bool = 1;")),
        ElabErrorKind::ComptimeTypeMismatch(Box::new(ComptimeMismatch {
            name: Some(Symbol::from("B")),
            expected: Symbol::from("a `bool`"),
            found: Symbol::from("`1`"),
        }))
    );
}

#[test]
fn compile_time_positions_reject_signals() {
    let signal = [("a", "`a` is a signal".to_string())];
    for source in [
        "module M(a: in u<8>) -> (y: out u<a>) { y = a; }",
        "module M(a: in u<8>) -> (y: out u<8>) { const X: uint = a; y = a; }",
    ] {
        assert_eq!(
            lower_error(source),
            ElabErrorKind::NotComptime(Symbol::from("`a`")),
            "{source}"
        );
        assert_eq!(labels(source), signal, "{source}");
    }

    assert_eq!(
        lower_error("module M(a: in u<8>) -> (y: out u<Sys>) { y = a; }"),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::WrongKind {
            parameter: Symbol::from("u"),
            expected: "a `uint`"
        })
    );

    let unknown = "module M(a: in u<8>) -> (y: out u<nope>) { y = a; }";
    assert_eq!(
        lower_error(unknown),
        ElabErrorKind::UnknownName(Symbol::from("nope"))
    );
    assert!(labels(unknown).is_empty());
}

#[test]
fn signals_hide_file_constants() {
    let port = "const a: uint = 3; module M(a: in u<8>) -> (y: out u<8>) { y = a; }";
    assert_eq!(simulate(port, &[5]), [5]);

    let local = "const N: uint = 3;
        module M(a: in u<8>) -> (y: out u<8>) { comb { let N = a; y = N; } }";
    assert_eq!(simulate(local, &[5]), [5]);

    let register = "const r: uint = 1;
        module M(d: in bool) -> (q: out bool) { reg r: bool = false; r.next = d; q = r; }";
    let design = lower_source(register).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    assert_eq!(step_u64(&mut simulator, &[1]), [0]);
    assert_eq!(step_u64(&mut simulator, &[0]), [1]);
}

#[test]
fn constants_cannot_be_assigned() {
    for body in ["N = 3; y = true;", "F = 3; y = true;"] {
        let source = format!(
            "const F: uint = 1; module M() -> (y: out bool) {{ const N: uint = 2; {body} }}"
        );
        assert!(
            matches!(lower_error(&source), ElabErrorKind::NotAssignable(_)),
            "{body}"
        );
    }
}

#[test]
fn constant_names_may_not_clash() {
    for (source, name) in [
        (
            "module M(a: in bool) -> (y: out bool) { const a: uint = 1; y = a; }",
            "a",
        ),
        (
            "const N: uint = 1; module M() -> (y: out bool) { const N: uint = 2; y = true; }",
            "N",
        ),
        (
            "module Other() -> (y: out bool) { y = true; }
            #[top] module M() -> (y: out bool) { const Other: uint = 2; y = true; }",
            "Other",
        ),
        (
            "const A: uint = 1; const A: uint = 2; module M() -> (y: out bool) { y = true; }",
            "A",
        ),
        (
            "const M: uint = 1; module M() -> (y: out bool) { y = true; }",
            "M",
        ),
        (
            "domain D { clock: dclk, reset: none } const D: uint = 1;
            module M() -> (y: out bool) { y = true; }",
            "D",
        ),
    ] {
        assert_eq!(
            lower_error(source),
            ElabErrorKind::DuplicateName(Symbol::from(name)),
            "{source}"
        );
    }
}

#[test]
fn duplicates_point_at_the_later_definition() {
    let port = "module M(a: in bool) -> (y: out bool) { const a: uint = 1; y = a; }";
    assert_eq!(error_at(port), port.find("a: uint").unwrap());
    assert_eq!(labels(port), [("a", "first defined here".to_string())]);

    let domain = "const D: uint = 1; domain D { clock: dclk, reset: none }
        module M() -> (y: out bool) { y = true; }";
    assert_eq!(error_at(domain), domain.find("D {").unwrap());
    assert_eq!(labels(domain), [("D", "first defined here".to_string())]);

    let module_first = "module M() -> (y: out bool) { y = true; } domain M { clock: dclk }";
    assert_eq!(error_at(module_first), module_first.find("M {").unwrap());
    assert_eq!(
        labels(module_first),
        [("M", "first defined here".to_string())]
    );

    let domain_first = "domain M { clock: dclk } module M() -> (y: out bool) { y = true; }";
    assert_eq!(error_at(domain_first), domain_first.find("M()").unwrap());
    assert_eq!(
        labels(domain_first),
        [("M", "first defined here".to_string())]
    );
}

#[test]
fn bit_range_bounds_are_integers() {
    let range =
        |bounds: &str| format!("module M(a: in u<8>) -> (y: out u<1>) {{ y = a[{bounds}]; }}");
    assert_eq!(
        lower_error(&range("true:0")),
        ElabErrorKind::NotInteger(Ty::Bool)
    );
    assert_eq!(
        lower_error(&range("0:false")),
        ElabErrorKind::NotInteger(Ty::Bool)
    );
    let huge = range("(1 << 200):0");
    assert_eq!(
        lower_error(&huge),
        ElabErrorKind::Unsupported("bit ranges this large")
    );
    assert_eq!(error_at(&huge), huge.find("(1 << 200)").unwrap());
}

#[test]
fn compile_time_conditions_take_one_branch() {
    let top = |module: &str| {
        format!(
            "{module}
            #[top]
            module Top(a: in u<4>, b: in u<16>) -> (x: out bool, z: out bool) {{
                x = M::<4>(a);
                z = M::<16>(b);
            }}"
        )
    };
    for module in [
        "module M<const W: uint>(a: in u<W>) -> (y: out bool) {
            comb { if W > 8 { y = a[8]; } else { y = a[0]; } }
        }",
        "module M<const W: uint>(a: in u<W>) -> (y: out bool) {
            y = if W > 8 { a[8] } else { a[0] };
        }",
    ] {
        let source = top(module);
        assert_eq!(simulate(&source, &[0b0001, 0x0100]), [1, 1], "{module}");
        assert_eq!(simulate(&source, &[0b1110, 0x0001]), [0, 0], "{module}");
    }

    // The untaken branch neither assigns nor claims `z`.
    let no_else = "module M<const W: uint = 4>(a: in u<W>) -> (y: out bool, z: out bool) {
            comb { y = a[0]; if W > 8 { y = a[8]; z = true; } }
            z = false;
        }";
    assert_eq!(simulate(no_else, &[1]), [1, 0]);
}

#[test]
fn typed_constants_in_conditions_are_hardware() {
    let module = |ty: &str, body: &str| {
        format!(
            "module T(a: in u<4>) -> (y: out bool) {{
                const M: {ty} = 3;
                {body}
            }}"
        )
    };

    // A `uint` `M` takes one branch, so the out-of-range `a[9]` is never elaborated.
    for body in [
        "if M == 3 { y = a[0]; } else { y = a[9]; }",
        "comb { if M == 3 { y = a[0]; } else { y = a[9]; } }",
        "y = if M == 3 { a[0] } else { a[9] };",
    ] {
        let source = module("uint", body);
        assert_eq!(simulate(&source, &[1]), [1], "{source}");
        assert_eq!(simulate(&source, &[2]), [0], "{source}");
    }

    // A `u<8>` `M` is hardware, so both branches are elaborated.
    let comb = module(
        "u<8>",
        "comb { if M == 3 { y = a[0]; } else { y = a[3]; } }",
    );
    assert_eq!(simulate(&comb, &[1]), [1], "{comb}");
    let mux = module("u<8>", "y = if M == 3 { a[0] } else { a[9] };");
    assert!(
        matches!(
            lower_error(&mux),
            ElabErrorKind::IndexOutOfRange { index: 9, .. }
        ),
        "{mux}"
    );
}

#[test]
fn comb_locals_hide_constants_in_conditions() {
    let flag = "const FLAG: bool = true;
        module M(a: in bool) -> (y: out u<8>) {
            comb { let FLAG = a; if FLAG { y = 1; } else { y = 0; } }
        }";
    let design = lower_source(flag).unwrap();
    assert!(
        design
            .top()
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::Mux { .. })),
        "{flag}"
    );
    assert_eq!(simulate(flag, &[0]), [0]);
    assert_eq!(simulate(flag, &[1]), [1]);

    // If claiming read `FLAG` as the constant, it would skip the else branch and miss `r.next`.
    let next = "const FLAG: bool = true;
        module M(a: in bool) -> (y: out u<8>, q: out bool) {
            reg r: bool = false;
            comb { let FLAG = a; if FLAG { y = 1; } else { y = 0; r.next = true; } }
            q = r;
        }";
    let design = lower_source(next).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    assert_eq!(step_u64(&mut simulator, &[1]), [1, 0]);
    assert_eq!(step_u64(&mut simulator, &[0]), [0, 0]);
    assert_eq!(step_u64(&mut simulator, &[1]), [1, 1]);
}

#[test]
fn errors_in_defaults_carry_the_trace() {
    let source = "module D<const W: uint = 8 / 0>(d: in u<8>) -> (q: out u<8>) { q = d; }
        #[top]
        module T(a: in u<8>) -> (y: out u<8>) { y = D(a); }";
    assert_eq!(lower_error(source), ElabErrorKind::DivisionByZero);
    assert_eq!(
        labels(source),
        [("D", "in `D`, instantiated here".to_string())]
    );
}

#[test]
fn dontcare_is_not_compile_time() {
    assert_eq!(
        lower_error("module M(a: in u<4>) -> (y: out u<dontcare>) { y = a; }"),
        ElabErrorKind::NotComptime(Symbol::from("`dontcare`"))
    );
}
