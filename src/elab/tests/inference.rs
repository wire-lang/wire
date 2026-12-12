use super::*;
use crate::elab::error::{DomainClash, GenericProblem};

const BOARD: &str = "domain Board { clock: bclk, reset: none }";

const INV: &str = "module Inv<domain D>(a: bool @D) -> (y: bool @D) { y = !a; }";

const FLOP: &str = "module Flop<domain D>(a: bool) -> (y: bool) @D {
    reg r: bool = false;
    r.next = a;
    y = r;
}";

fn names(design: &Design) -> Vec<&str> {
    design
        .modules
        .iter()
        .map(|module| module.name.as_str())
        .collect()
}

/// How messages name each module: `Delay::<8>`.
fn written(design: &Design) -> Vec<&str> {
    design
        .modules
        .iter()
        .map(|module| module.written.as_str())
        .collect()
}

fn text(source: &str, span: Span) -> &str {
    &source[span.start as usize..span.end as usize]
}

fn uninferred(parameter: &str) -> ElabErrorKind {
    ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred(Symbol::from(parameter)))
}

fn mismatch(expected: &str, actual: &str) -> ElabErrorKind {
    ElabErrorKind::DomainMismatch(DomainClash::Driver {
        expected: Symbol::from(expected),
        actual: Symbol::from(actual),
    })
}

#[test]
fn infers_domains_from_inputs() {
    let board = format!(
        "{BOARD} {INV}
        #[top] module Top(x: bool @Board) -> (y: bool @Board) {{ y = Inv(x); }}"
    );
    assert_eq!(
        written(&lower_source(&board).unwrap()),
        ["Inv::<Board>", "Top"]
    );
    assert_eq!(simulate(&board, &[1]), [0]);

    let sys = format!("{INV} #[top] module Top(b: bool) -> (z: bool) {{ z = Inv(b); }}");
    assert_eq!(written(&lower_source(&sys).unwrap()), ["Inv::<Sys>", "Top"]);

    let both = format!(
        "{BOARD} {INV}
        #[top]
        module Top(x: bool @Board, b: bool) -> (y: bool @Board, z: bool) {{
            y = Inv(x);
            z = Inv(b);
        }}"
    );
    assert_eq!(
        names(&lower_source(&both).unwrap()),
        ["Inv__D_Board", "Inv__D_Sys", "Top"]
    );

    let nested = format!(
        "{BOARD} {INV}
        #[top] module Top(x: bool @Board) -> (y: bool @Board) {{ y = Inv(Inv(x)); }}"
    );
    let design = lower_source(&nested).unwrap();
    assert_eq!(written(&design), ["Inv::<Board>", "Top"]);
    assert_eq!(design.top().instances.len(), 2);
    assert_eq!(simulate(&nested, &[1]), [1]);
}

#[test]
fn infers_domains_from_outside_the_instance() {
    let output = format!(
        "{BOARD}
        module Lfsr<domain D>() -> (state: u<8>) @D {{
            reg s: u<8> = 1;
            s.next = (s << 1) | ((s[7] ^ s[5] ^ s[4] ^ s[3]) as u<8>);
            state = s;
        }}
        #[top] module Top() -> (state: u<8> @Board) {{ state = Lfsr(); }}"
    );
    let design = lower_source(&output).unwrap();
    assert_eq!(written(&design), ["Lfsr::<Board>", "Top"]);
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert!(design.top().reset_domains().is_empty());

    let operation = format!(
        "{BOARD} {INV}
        #[top] module Top(b: bool @Board) -> (y: bool @Board) {{ y = Inv(true) & b; }}"
    );
    assert_eq!(
        written(&lower_source(&operation).unwrap()),
        ["Inv::<Board>", "Top"]
    );
}

#[test]
fn instances_feeding_each_other() {
    let source = |outputs: &str, body: &str| {
        format!(
            "{BOARD} {FLOP}
            #[top]
            module Top() -> ({outputs}) {{ let f = Flop(g.y); let g = Flop(f.y); {body} }}"
        )
    };

    // Nothing else determines their domain, so it is the module's default.
    let alone = source("", "");
    let design = lower_source(&alone).unwrap();
    assert_eq!(written(&design), ["Flop::<Sys>", "Top"]);
    let board = alone.replace("Top() -> ()", "Top() -> () @Board");
    let design = lower_source(&board).unwrap();
    assert_eq!(written(&design), ["Flop::<Board>", "Top"]);

    let read = source("z: bool @Board", "z = f.y;");
    let design = lower_source(&read).unwrap();
    assert_eq!(written(&design), ["Flop::<Board>", "Top"]);
    assert_eq!(design.top().instances.len(), 2);
}

#[test]
fn conflicting_connections() {
    let source = format!(
        "{BOARD}
        module Both<domain D>(a: bool @D, b: bool @D) -> (y: bool @D) {{ y = a & b; }}
        #[top]
        module Top(xb: bool @Board, ys: bool) -> (y: bool @Board) {{
            let both = Both(xb, ys);
            y = xb;
        }}"
    );
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.kind, mismatch("Board", "Sys"));
    assert_eq!(text(&source, error.span), "ys");
    let labels: Vec<(&str, &str)> = error
        .labels
        .iter()
        .map(|(span, label)| (text(&source, *span), label.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            ("Both(xb, ys)", "`both.b` is in domain `Board`"),
            ("xb", "`D` of `Both` inferred as `Board` here"),
        ]
    );

    let explicit = format!(
        "{BOARD} {INV}
        #[top] module Top(xb: bool @Board) -> (y: bool) {{ y = Inv::<Sys>(xb); }}"
    );
    let error = lower_source(&explicit).unwrap_err();
    assert_eq!(error.kind, mismatch("Sys", "Board"));
    assert!(
        error
            .labels
            .iter()
            .all(|(_, label)| !label.contains("inferred")),
        "{:?}",
        error.labels
    );
}

#[test]
fn operations_infer_before_instance_inputs() {
    let source = format!(
        "{BOARD} {INV}
        #[top] module Top(xb: bool @Board, ys: bool) -> (y: bool) {{ y = Inv(xb) & ys; }}"
    );
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.kind, mismatch("Sys", "Board"));
    assert_eq!(text(&source, error.span), "xb");
    let labels: Vec<(&str, &str)> = error
        .labels
        .iter()
        .map(|(span, label)| (text(&source, *span), label.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            ("Inv(xb)", "`Inv::<Sys>.a` is in domain `Sys`"),
            ("Inv(xb) & ys", "`D` of `Inv` inferred as `Sys` here"),
        ]
    );
}

#[test]
fn explicit_instances_are_named_as_written() {
    let source = format!(
        "domain Fast {{ clock: fclk, reset: none }}
        {INV}
        #[crossing]
        module Sync2<domain Src, domain Dst>(a: bool @Src) -> (y: bool @Dst) {{
            reg s1: bool @Dst = false;
            reg s2: bool @Dst = false;
            s1.next = a;
            s2.next = s1;
            y = s2;
        }}
        #[top]
        module Top(go: bool) -> (seen: bool @Fast) {{ seen = Sync2(Inv::<Fast>(go)); }}"
    );
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.kind, mismatch("Fast", "Sys"));
    assert_eq!(text(&source, error.span), "go");
    let labels: Vec<(&str, &str)> = error
        .labels
        .iter()
        .map(|(span, label)| (text(&source, *span), label.as_str()))
        .collect();
    assert_eq!(
        labels,
        [("Inv::<Fast>(go)", "`Inv::<Fast>.a` is in domain `Fast`")]
    );
}

#[test]
fn inferred_instances_are_named_with_their_domains() {
    let source = format!(
        "{BOARD} {INV}
        #[top] module Top(xs: bool) -> (y: bool @Board) {{ y = Inv(xs); }}"
    );
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.kind, mismatch("Board", "Sys"));
    assert_eq!(text(&source, error.span), "xs");
    let labels: Vec<(&str, &str)> = error
        .labels
        .iter()
        .map(|(span, label)| (text(&source, *span), label.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            ("Inv(xs)", "`Inv::<Board>.a` is in domain `Board`"),
            ("y", "`D` of `Inv` inferred as `Board` here"),
        ]
    );
}

#[test]
fn pending_instances_name_what_is_known() {
    let source = "module Delay<const W: uint, domain D>(d: u<W> @D) -> (q: u<W> @D) { q = d; }
        #[top] module Top(a: u<8>) -> (y: u<8>) { y = Delay::<8>(x: a); }";
    assert_eq!(
        lower_error(source).to_string(),
        "`Delay::<8>` has no input `x`"
    );
}

#[test]
fn constant_lets_have_no_domain() {
    // The annotation creates the let's wire before the constant that drives it.
    let source = format!(
        "{BOARD}
        #[top]
        module Top(a: u<4>, b: u<4> @Board) -> (y: u<4>, z: u<4> @Board) {{
            let k: u<4> = 3;
            y = a +% k;
            z = b +% k;
        }}"
    );
    let design = lower_source(&source).unwrap();
    let k = design
        .top()
        .nodes
        .iter()
        .position(|node| node.name.as_ref().is_some_and(|name| name.as_str() == "k"))
        .unwrap();
    let NodeKind::Wire { driver } = design.top().nodes[k].kind else {
        panic!("`k` is a wire");
    };
    assert!(driver.0 as usize > k, "the constant comes after the wire");
    assert_eq!(simulate(&source, &[1, 2]), [4, 5]);
}

#[test]
fn an_undetermined_domain_is_the_modules_default() {
    for callee in ["Inv", "Inv::<_>"] {
        let source = format!(
            "{BOARD} {INV}
            #[top] module Top() -> (y: bool) {{ let unused = {callee}(true); y = true; }}"
        );
        let design = lower_source(&source).unwrap();
        assert_eq!(written(&design), ["Inv::<Sys>", "Top"], "{callee}");

        let board = source.replace("(y: bool)", "(y: bool) @Board");
        let design = lower_source(&board).unwrap();
        assert_eq!(written(&design), ["Inv::<Board>", "Top"], "{callee}");
    }

    // Instances that only connect to each other share the default.
    let chained = format!(
        "{BOARD} {INV}
        #[top] module Top() -> () @Board {{ let a = Inv(true); let b = Inv(a); }}"
    );
    let design = lower_source(&chained).unwrap();
    assert_eq!(written(&design), ["Inv::<Board>", "Top"]);
    assert_eq!(design.top().instances.len(), 2);

    // A value of another domain still decides.
    let decided = format!(
        "{BOARD} {INV}
        #[top] module Top(x: bool @Board) -> (y: bool @Board) {{ y = Inv(x); }}"
    );
    let design = lower_source(&decided).unwrap();
    assert_eq!(written(&design), ["Inv::<Board>", "Top"]);
}

#[test]
fn underscores() {
    let domain = format!(
        "{BOARD}
        module M<domain D, const W: uint>(a: u<W> @D) -> (y: u<W> @D) {{ y = a; }}
        #[top] module Top(x: u<8> @Board) -> (y: u<8> @Board) {{ y = M::<_, 8>(x); }}"
    );
    assert_eq!(
        written(&lower_source(&domain).unwrap()),
        ["M::<Board, 8>", "Top"]
    );

    let constant = "module Delay<const W: uint>(d: u<W>) -> (q: u<W>) { q = d; }
        #[top] module Top(a: u<8>) -> (y: u<8>) { y = Delay::<_>(a); }";
    assert_eq!(
        written(&lower_source(constant).unwrap()),
        ["Delay::<8>", "Top"]
    );
    let unbound = "module Delay<const W: uint>(d: u<W>) -> (q: u<W>) { q = d; }
        #[top] module Top(a: u<8>) -> (y: u<8>) { let d = Delay::<_>(3); y = d; }";
    assert_eq!(lower_error(unbound), uninferred("W"));

    let built_in = |ty: &str, body: &str| format!("module M(a: u<8>) -> (y: {ty}) {{ {body} }}");
    for (source, parameter) in [
        (built_in("u<_>", "y = a;"), "u"),
        (built_in("s<_>", "y = a;"), "s"),
        (built_in("Index<_>", "y = a;"), "Index"),
        (built_in("u<8>", "y = a.trunc::<_>();"), "trunc"),
    ] {
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::InvalidGenericArgument(GenericProblem::WrongKind {
                parameter: Symbol::from(parameter),
                expected: "a `uint`",
            }),
            "{source}"
        );
    }
}

#[test]
fn crossing_modules_infer_both_domains() {
    let source = "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5_000 }
        module Counter(en: bool) -> (wrap: bool) {
            reg c: u<3> = 0;
            c.next = if en { c +% 1 } else { c };
            wrap = c == 7;
        }
        #[crossing]
        module Sync2<domain Src, domain Dst>(a: bool @Src) -> (y: bool @Dst) {
            reg s1: bool @Dst = false;
            reg s2: bool @Dst = false;
            s1.next = a;
            s2.next = s1;
            y = s2;
        }
        #[top]
        module Top(en: bool) -> (seen: bool @Fast) {
            let ctr = Counter(en);
            seen = Sync2(ctr.wrap);
        }";
    let design = lower_source(source).unwrap();
    assert_eq!(written(&design), ["Counter", "Sync2::<Sys, Fast>", "Top"]);
    assert_eq!(design.top().clocked_domains(), [SYS, DomainId(1)]);
    assert_eq!(design.top().reset_domains(), [SYS, DomainId(1)]);
}

#[test]
fn top_domain_parameters_are_still_missing() {
    assert_eq!(
        lower_error(INV),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(Symbol::from("D")))
    );
}

#[test]
fn comptime_array_arguments_bind_their_length() {
    let module = "module Last<T, const N: uint>(values: [T; N]) -> (y: T) {
            y = values[N - 1];
        }
        fn first<T, const N: uint>(values: [T; N]) -> T { values[0] }
        #[top]
        module Top() -> (a: u<8>, b: u<8>, c: bool) {
            a = Last(values: [1, 2, 3]);
            b = first([4, 5]);
            c = Last([true, false]);
        }";
    assert_eq!(simulate(module, &[]), [3, 4, 0]);

    // A comptime integer binds nothing, and nothing else gives `T`.
    let unbound = "module Last<T, const N: uint>(values: [T; N]) -> (y: T) {
            y = values[N - 1];
        }
        #[top]
        module Top() -> (c: u<8>) {
            let v = Last([1, 2]);
            c = v;
        }";
    assert_eq!(lower_error(unbound), uninferred("T"));
}

#[test]
fn a_comptime_bool_binds_bool() {
    let source = "module Last<T, const N: uint>(values: [T; N]) -> (y: T) {
            y = values[N - 1];
        }
        fn pick<T>(a: T, b: T, first: bool) -> T { if first { a } else { b } }
        fn same<T>(const x: T) -> T { x }
        struct Pair<T> { a: T, b: T }
        #[top]
        module Top(f: bool) -> (c: bool, d: bool, e: bool, g: bool) {
            let v = Last([false, true]);
            c = v;
            let picked = pick(true, false, f);
            d = picked;
            let kept = same(true);
            e = kept;
            let pair = Pair { a: true, b: f };
            g = pair.a && pair.b;
        }";
    assert_eq!(simulate(source, &[1]), [1, 1, 1, 1]);
    assert_eq!(simulate(source, &[0]), [1, 0, 1, 0]);

    // The expected type binds first, and the `bool` is checked against it.
    let expected = "fn pick<T>(a: T, b: T) -> T { a }
        #[top]
        module Top() -> (y: u<8>) { y = pick(true, false); }";
    assert_eq!(
        lower_error(expected),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(8),
            actual: Ty::Bool,
        }
    );
    let span = lower_source(expected).unwrap_err().span;
    assert_eq!(&expected[span.start as usize..span.end as usize], "true");

    // So does a hardware argument.
    let hardware = "fn pick<T>(a: T, b: T) -> T { a }
        #[top]
        module Top(n: u<8>) -> (y: u<8>) { y = pick(true, n); }";
    assert_eq!(
        lower_error(hardware),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(8),
            actual: Ty::Bool,
        }
    );
}
