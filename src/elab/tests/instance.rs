use super::*;
use crate::elab::error::Valueless;

const COUNTER: &str = "module Counter(en: in bool) -> (count: out u<4>) {
    reg c: u<4> = 0;
    c.next = if en { c +% 1 } else { c };
    count = c;
}";

#[test]
fn instances_connect_by_name_and_position() {
    let source = "module Add(a: in u<4>, b: in u<4>) -> (sum: out u<5>) { sum = a + b; }
        module Pair(x: in u<4>, y: in u<4>) -> (lo: out u<4>, hi: out u<4>) { lo = x; hi = y; }
        #[top]
        module Top(p: in u<4>, q: in u<4>)
            -> (named: out u<5>, positional: out u<5>, high: out u<4>, low: out u<4>) {
            let pair = Pair(y: q, x: p);
            named = Add(a: p, b: q);
            positional = Add(p, q);
            high = Pair(p, q).hi;
            low = pair.lo;
        }";
    assert_eq!(simulate(source, &[3, 5]), vec![8, 8, 5, 3]);
}

#[test]
fn instances_can_be_read_before_they_are_declared() {
    let source = "module Inv(a: in bool) -> (y: out bool) { y = !a; }
        #[top]
        module Top(a: in bool) -> (y: out bool) {
            y = inv;
            let inv = Inv(a);
        }";
    assert_eq!(simulate(source, &[1]), vec![0]);
    assert_eq!(simulate(source, &[0]), vec![1]);
}

#[test]
fn instances_have_separate_state() {
    let source = format!(
        "{COUNTER}
        #[top]
        module Top(en: in bool) -> (a: out u<4>, b: out u<4>) {{
            a = Counter(en);
            let second = Counter(en: !en);
            b = second;
        }}"
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(design.modules.len(), 2);
    assert_eq!(design.top().clocked_domains(), [SYS]);
    assert_eq!(design.top().reset_domains(), [SYS]);

    let mut simulator = crate::sim::Simulator::new(&design);
    assert_eq!(step_u64(&mut simulator, &[1]), vec![0, 0]);
    assert_eq!(step_u64(&mut simulator, &[1]), vec![1, 0]);
    assert_eq!(step_u64(&mut simulator, &[0]), vec![2, 0]);
    assert_eq!(step_u64(&mut simulator, &[0]), vec![2, 1]);
}

#[test]
fn loops_through_instances() {
    let error = lower_error(
        "module Pass(a: in bool) -> (y: out bool) { y = a; }
        #[top]
        module Top() -> (y: out bool) { let p = Pass(a: !p); y = p; }",
    );
    assert!(
        matches!(error, ElabErrorKind::CombinationalLoop { .. }),
        "{error:?}"
    );

    let source =
        "module Delay(a: in bool) -> (y: out bool) { reg r: bool = false; r.next = a; y = r; }
        #[top]
        module Top() -> (y: out bool) { let d = Delay(a: !d); y = d; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.modules[0].summary, vec![Vec::<usize>::new()]);

    let mut simulator = crate::sim::Simulator::new(&design);
    let outputs: Vec<u64> = (0..4).map(|_| step_u64(&mut simulator, &[])[0]).collect();
    assert_eq!(outputs, vec![0, 1, 0, 1]);
}

#[test]
fn rejects_bad_connections_and_reads() {
    let library = "module Add(a: in u<4>, b: in u<4>) -> (sum: out u<5>) { sum = a + b; }
        module Pair(x: in u<4>) -> (lo: out u<4>, hi: out u<4>) { lo = x; hi = x; }";
    let source = |body: &str| {
        format!("{library} #[top] module Top(p: in u<4>, q: in u<4>) -> (y: out u<5>) {{ {body} }}")
    };
    let cases = [
        (
            "y = Add(a: p);",
            ElabErrorKind::MissingArgument {
                instance: Symbol::from("Add"),
                port: Symbol::from("b"),
                inout: false,
            },
        ),
        (
            "y = Add(a: p, a: q, b: p);",
            ElabErrorKind::MultipleDrivers(Symbol::from("Add.a")),
        ),
        (
            "y = Add(p, q, p);",
            ElabErrorKind::ArgumentCount {
                callee: Symbol::from("Add"),
                expected: 2,
                found: 3,
            },
        ),
        (
            "y = Add(a: p, c: q);",
            ElabErrorKind::UnknownInput {
                module: Symbol::from("Add"),
                port: Symbol::from("c"),
            },
        ),
        (
            "let pair = Pair(p); y = pair;",
            ElabErrorKind::NotAValue {
                name: Symbol::from("pair"),
                what: Valueless::Instance { outputs: 2 },
            },
        ),
        (
            "let pair = Pair(p); y = pair.mid;",
            ElabErrorKind::UnknownOutput {
                module: Symbol::from("Pair"),
                port: Symbol::from("mid"),
            },
        ),
        (
            "let pair = Pair(p); pair.lo = p; y = Add(p, q);",
            ElabErrorKind::NotAssignable(Symbol::from("pair.lo")),
        ),
        (
            "y = Add(a: p, b: true);",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(4),
                actual: Ty::Bool,
            },
        ),
        (
            "y = Missing(p);",
            ElabErrorKind::UnknownName(Symbol::from("Missing")),
        ),
        (
            "let pair = Pair(p); y = pair.0;",
            ElabErrorKind::UnknownOutput {
                module: Symbol::from("Pair"),
                port: Symbol::from("0"),
            },
        ),
        (
            "let sum: u<4> = Add(p, q); y = p;",
            ElabErrorKind::TypeMismatch {
                expected: Ty::U(4),
                actual: Ty::U(5),
            },
        ),
    ];

    for (body, expected) in cases {
        let source = source(body);
        assert_eq!(lower_error(&source), expected, "{source}");
    }
}

#[test]
fn chooses_the_top_module() {
    let two = "module A() -> (y: out bool) { y = true; }
        module B() -> (y: out bool) { y = false; }";
    assert_eq!(lower_error(two), ElabErrorKind::AmbiguousTop(None));

    let marked = "module A() -> (y: out bool) { y = true; }
        #[top] module B() -> (y: out bool) { y = false; }";
    let design = lower_source(marked).unwrap();
    assert_eq!(design.top().name, Symbol::from("B"));
    assert_eq!(design.modules.len(), 1, "unused modules are not elaborated");

    let both = "#[top] module A() -> (y: out bool) { y = true; }
        #[top] module B() -> (y: out bool) { y = false; }";
    assert_eq!(lower_error(both), ElabErrorKind::AmbiguousTop(None));
}

#[test]
fn rejects_recursive_instances() {
    let recursive = "module A() -> (y: out bool) { y = B(); }
        module B() -> (y: out bool) { y = A(); }
        #[top] module T() -> (y: out bool) { y = A(); }";
    assert_eq!(
        lower_error(recursive),
        ElabErrorKind::ElaborationLimit(Limit::Instantiation(Symbol::from("A")))
    );
}

#[test]
fn rejects_duplicate_modules() {
    let duplicate = "module A() -> (y: out bool) { y = true; }
        module A() -> (y: out bool) { y = false; }";
    assert_eq!(
        lower_error(duplicate),
        ElabErrorKind::DuplicateName(Symbol::from("A"))
    );
}

#[test]
fn rejects_clock_port_names_from_instances() {
    let clock = format!(
        "{COUNTER} #[top] module Top(clk: in bool) -> (y: out u<4>) {{ y = Counter(clk); }}"
    );
    assert_eq!(
        lower_error(&clock),
        ElabErrorKind::DuplicateName(Symbol::from("clk"))
    );
}

#[test]
fn output_named_next() {
    let library = "module N(a: in bool) -> (next: out bool) { next = !a; }";
    let read = format!(
        "{library} #[top] module Top(a: in bool) -> (y: out bool) {{ let n = N(a); y = n.next; }}"
    );
    assert_eq!(simulate(&read, &[1]), vec![0]);
    assert_eq!(simulate(&read, &[0]), vec![1]);

    let assigned = format!(
        "{library} #[top] module Top(a: in bool) -> (y: out bool) {{ let n = N(a); n.next = a; y = a; }}"
    );
    assert_eq!(
        lower_error(&assigned),
        ElabErrorKind::NotAssignable(Symbol::from("n.next"))
    );

    let in_comb = format!(
        "{library} #[top] module Top(a: in bool) -> (y: out bool) {{ let n = N(a); comb {{ n.next = a; y = a; }} }}"
    );
    assert_eq!(
        lower_error(&in_comb),
        ElabErrorKind::NotAssignable(Symbol::from("n.next"))
    );
}

#[test]
fn rejects_mixed_arguments() {
    let source = |call: &str| {
        format!(
            "module Add(a: in u<4>, b: in u<4>) -> (sum: out u<5>) {{ sum = a + b; }}
            #[top] module Top(p: in u<4>, q: in u<4>) -> (y: out u<5>) {{ y = {call}; }}"
        )
    };
    for (call, mixed) in [("Add(a: p, q)", "q"), ("Add(p, b: q)", "b: q")] {
        let source = source(call);
        let error = lower_source(&source).expect_err("mixed arguments are rejected");
        assert_eq!(error.kind, ElabErrorKind::MixedArguments, "{source}");
        let start = source.find(call).unwrap() + call.find(mixed).unwrap();
        assert_eq!(
            (error.span.start as usize, error.span.end as usize),
            (start, start + mixed.len()),
            "{source}"
        );
    }
}

#[test]
fn instances_without_outputs() {
    let sink = "module Sink(a: in bool) -> () {}";
    for body in ["Sink(a); y = a;", "y = a; Sink(a)"] {
        let source = format!("{sink} #[top] module Top(a: in bool) -> (y: out bool) {{ {body} }}");
        let design = lower_source(&source).unwrap();
        assert_eq!(design.top().instances.len(), 1, "{source}");
    }

    let read = format!("{sink} #[top] module Top(a: in bool) -> (y: out bool) {{ y = Sink(a); }}");
    let error = lower_source(&read).expect_err("an instance without outputs has no value");
    assert_eq!(
        error.kind.to_string(),
        "`Sink` has no outputs; it can only be instantiated as a statement or with `let`"
    );
}

#[test]
fn unnamed_instances_read_as_their_module() {
    let undriven = format!("{COUNTER} #[top] module Top() -> (y: out u<4>) {{ y = Counter(); }}");
    assert_eq!(
        lower_error(&undriven).to_string(),
        "input `en` of `Counter` has no argument"
    );

    let other = format!(
        "domain Other {{ clock: clk2, reset: none }} {COUNTER}
        #[top] module Top(en: in bool @Other) -> (y: out u<4>) {{ y = Counter(en); }}"
    );
    let error = lower_source(&other).unwrap_err();
    let labels: Vec<&str> = error
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(labels, ["`Counter.en` is in domain `Sys`"]);
}

#[test]
fn named_instances_read_as_their_name() {
    let source = format!(
        "domain Other {{ clock: clk2, reset: none }} {COUNTER}
        #[top] module Top(en: in bool @Other) -> (y: out u<4>) {{ let ctr = Counter(en); y = ctr; }}"
    );
    let error = lower_source(&source).unwrap_err();
    let labels: Vec<&str> = error
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(labels, ["`ctr.en` is in domain `Sys`"]);
}

#[test]
fn input_counts_read_correctly() {
    let one = "module Inc(a: in u<8>) -> (y: out u<8>) { y = a; }
        #[top]
        module T(p: in u<8>, q: in u<8>) -> (y: out u<8>) { y = Inc(p, q); }";
    assert_eq!(
        lower_error(one).to_string(),
        "`Inc` takes 1 argument, found 2"
    );

    let two = "module Add(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a +% b; }
        #[top]
        module T(p: in u<8>) -> (y: out u<8>) { y = Add(p, p, p); }";
    assert_eq!(
        lower_error(two).to_string(),
        "`Add` takes 2 arguments, found 3"
    );
}

#[test]
fn a_typed_instance_let_infers_from_its_type() {
    let source = "module Pass<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }
        #[top]
        module Top(p: in u<4>) -> (y: out u<4>) { let s: u<4> = Pass(p); y = s; }";
    assert_eq!(simulate(source, &[3]), [3]);

    let late = "module Pass<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }
        #[top]
        module Top(p: in u<4>) -> (y: out u<4>) { y = s; let s: u<4> = Pass(p); }";
    assert_eq!(simulate(late, &[5]), [5]);
}
