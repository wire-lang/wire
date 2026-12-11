use super::*;
use crate::elab::error::GenericProblem;
use crate::elab::error::TypeWidth;

const DELAY: &str = "module Delay<const W: uint>(d: in u<W>) -> (q: out u<W>) {
    reg r: u<W> = 0;
    r.next = d;
    q = r;
}";

const INV: &str = "module Inv<domain D>(a: in bool @D) -> (y: out bool @D) { y = !a; }";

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

fn invalid(problem: GenericProblem) -> ElabErrorKind {
    ElabErrorKind::InvalidGenericArgument(problem)
}

#[test]
fn each_argument_list_is_one_module() {
    let source = format!(
        "{DELAY}
        #[top]
        module Top(a: in u<8>, b: in u<4>) -> (x: out u<8>, y: out u<8>, z: out u<4>) {{
            x = Delay::<8>(a);
            y = Delay::<8>(x);
            z = Delay::<4>(b);
        }}"
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(names(&design), ["Delay__W_8", "Delay__W_4", "Top"]);

    let mut simulator = crate::sim::Simulator::new(&design);
    assert_eq!(step_u64(&mut simulator, &[5, 3]), [0, 0, 0]);
    assert_eq!(step_u64(&mut simulator, &[6, 2]), [5, 0, 3]);
    assert_eq!(step_u64(&mut simulator, &[7, 1]), [6, 5, 2]);
}

#[test]
fn defaults_and_values() {
    let source = "module Offset<const K: int = -3, const ON: bool = true>(a: in s<8>)
            -> (y: out s<8>, on: out bool) {
            y = a +% K;
            on = ON;
        }
        #[top]
        module Top(a: in s<8>) -> (p: out s<8>, q: out s<8>, on: out bool) {
            let d = Offset(a);
            let e = Offset::<5, false>(a);
            p = d.y;
            q = e.y;
            on = e.on;
        }";
    let design = lower_source(source).unwrap();
    assert_eq!(
        names(&design),
        ["Offset__K_n3__ON_true", "Offset__K_5__ON_false", "Top"]
    );
    assert_eq!(simulate(source, &[10]), [7, 15, 0]);
}

#[test]
fn parameters_in_types_indices_and_reset_values() {
    let source = "module Pick<const N: uint>(a: in [u<4>; N], i: in Index<N>) -> (y: out u<4>) {
            y = a[i];
        }
        module Wrap<const N: uint>(a: in [u<4>; N], i: in Index<N>) -> (y: out u<4>) {
            y = Pick::<N>(a, i);
        }
        module Bit<const K: uint>(a: in u<8>) -> (y: out bool, c: out u<8>) {
            reg r: u<8> = K;
            y = a[K];
            c = r;
        }
        #[top]
        module Top(a: in [u<4>; 3], i: in Index<3>, b: in u<8>)
            -> (y: out u<4>, set: out bool, k: out u<8>) {
            let bit = Bit::<3>(b);
            y = Wrap::<3>(a, i);
            set = bit.y;
            k = bit.c;
        }";
    let design = lower_source(source).unwrap();
    assert_eq!(
        written(&design),
        ["Bit::<3>", "Pick::<3>", "Wrap::<3>", "Top"]
    );
    assert_eq!(simulate(source, &[0x321, 2, 0b1000]), [3, 1, 3]);
    assert_eq!(simulate(source, &[0x321, 0, 0]), [1, 0, 3]);
}

#[test]
fn domain_parameters() {
    let source = format!(
        "domain Board {{ clock: bclk, reset: none }}
        {INV}
        module Flop<domain D>(a: in bool) -> (y: out bool) @D {{
            reg r: bool = false;
            r.next = a;
            y = r;
        }}
        #[top]
        module Top(a: in bool @Board, b: in bool) -> (y: out bool @Board, z: out bool) {{
            y = Flop::<Board>(Inv::<Board>(a));
            z = Inv::<Sys>(b);
        }}"
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        names(&design),
        ["Flop", "Inv__D_Board", "Inv__D_Sys", "Top"]
    );
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert!(design.top().reset_domains().is_empty());
}

#[test]
fn generic_top_modules_use_their_defaults() {
    let design =
        lower_source("module M<const W: uint = 3>(a: in u<W>) -> (y: out u<W>) { y = a; }")
            .unwrap();
    assert_eq!(design.top().name.as_str(), "M");
    assert_eq!(design.top().inputs[0].width, 3);

    assert_eq!(
        lower_error("module M<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }"),
        invalid(GenericProblem::Missing(Symbol::from("W")))
    );
    assert_eq!(
        lower_error("module M<domain D>(a: in bool @D) -> (y: out bool @D) { y = a; }"),
        invalid(GenericProblem::Missing(Symbol::from("D")))
    );
}

#[test]
fn rejects_invalid_arguments() {
    let top = |call: &str| {
        format!(
            "{DELAY} {INV}
            #[top] module Top(a: in u<8>, b: in bool) -> (y: out u<8>, z: out bool) {{ {call} }}"
        )
    };
    let with_delay = |call: &str| top(&format!("y = {call}; z = b;"));
    let with_inv = |call: &str| top(&format!("y = a; z = {call};"));

    assert_eq!(
        lower_error(&with_delay("Delay::<8, 4>(a)")),
        invalid(GenericProblem::TooMany {
            module: Symbol::from("Delay"),
            count: 1
        })
    );
    // A comptime argument binds nothing, and a named instance has no expected type.
    assert_eq!(
        lower_error(&top("let d = Delay(3); y = d; z = b;")),
        invalid(GenericProblem::Uninferred(Symbol::from("W")))
    );
    for argument in ["-1", "true"] {
        assert_eq!(
            lower_error(&with_delay(&format!("Delay::<{argument}>(a)"))),
            invalid(GenericProblem::WrongKind {
                parameter: Symbol::from("W"),
                expected: "a `uint`"
            }),
            "{argument}"
        );
    }
    assert_eq!(
        lower_error(&with_inv("Inv::<8>(b)")),
        invalid(GenericProblem::WrongKind {
            parameter: Symbol::from("D"),
            expected: "a domain"
        })
    );
    assert_eq!(
        lower_error(&with_inv("Inv::<Nope>(b)")),
        ElabErrorKind::UnknownName(Symbol::from("Nope"))
    );
}

#[test]
fn rejects_clashing_names() {
    assert_eq!(
        lower_error("module M<const a: uint = 1>(a: in bool) -> (y: out bool) { y = a; }"),
        ElabErrorKind::DuplicateName(Symbol::from("a"))
    );
}

#[test]
fn names_that_verilog_names_reserve() {
    let top = "#[top] module Top(a: in bool) -> (y: out bool) { y = a; }";
    for (source, name) in [
        (
            "module Delay__W_8(d: in u<8>) -> (q: out u<8>) { q = d; }",
            "Delay__W_8",
        ),
        (
            "module Delay_(d: in u<8>) -> (q: out u<8>) { q = d; }",
            "Delay_",
        ),
        ("domain Fast__1 { clock: fclk }", "Fast__1"),
        ("domain Fast_ { clock: fclk }", "Fast_"),
        (
            "module M<const W__2: uint>(d: in u<W__2>) -> (q: out u<W__2>) { q = d; }",
            "W__2",
        ),
        ("struct S<T_> { x: T_ }", "T_"),
        ("fn f<const N_: uint>() -> uint { N_ }", "N_"),
    ] {
        let source = format!("{source} {top}");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::ReservedName(Symbol::from(name)),
            "{source}"
        );
        let span = lower_source(&source).unwrap_err().span;
        assert_eq!(&source[span.start as usize..span.end as usize], name);
    }
    assert_eq!(
        ElabErrorKind::ReservedName(Symbol::from("A__B")).to_string(),
        "`A__B` contains `__` or ends in `_`, which generated Verilog names reserve"
    );

    // Single underscores, and a leading one, are fine anywhere else in a name.
    let allowed = "domain Fast_clk { clock: fclk }
        module Delay_line<const _W: uint, const MAX_W: uint = 1>(d: in u<_W>) -> (q: out u<_W>) { q = d; }
        #[top] module Top(a: in u<8>) -> (y: out u<8>) { y = Delay_line::<8>(a); }";
    assert!(lower_source(allowed).is_ok());
}

#[test]
fn errors_inside_instances_carry_the_trace() {
    let error = lower_source(
        "module Bad<const W: uint>(a: in u<W>) -> (y: out u<4>) { y = a; }
        #[top]
        module Top(x: in u<8>) -> (y: out u<4>) { y = Bad::<8>(x); }",
    )
    .unwrap_err();
    assert_eq!(
        error.kind,
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(4),
            actual: Ty::U(8)
        }
    );
    assert!(
        error
            .labels
            .iter()
            .any(|(_, label)| label == "in `Bad::<8>`, instantiated here"),
        "{:?}",
        error.labels
    );
}

/// Checks the error's labels, each as the source text it points at.
fn assert_labels(source: &str, expected: &[(&str, &str)]) {
    let error = lower_source(source).unwrap_err();
    let labels: Vec<(&str, &str)> = error
        .labels
        .iter()
        .map(|(span, label)| {
            let text = &source[span.start as usize..span.end as usize];
            (text, label.as_str())
        })
        .collect();
    assert_eq!(labels, expected);
}

fn wrong_kind(parameter: &str, expected: &'static str) -> ElabErrorKind {
    invalid(GenericProblem::WrongKind {
        parameter: Symbol::from(parameter),
        expected,
    })
}

#[test]
fn parameters_in_bit_ranges_shifts_and_trunc() {
    let source = "module M<const W: uint>(a: in u<8>) -> (y: out u<W>, z: out u<8>, t: out u<W>) {
            y = a[W:1];
            z = a << W;
            t = a.trunc::<W>();
        }
        #[top]
        module Top(a: in u<8>) -> (y: out u<4>, z: out u<8>, t: out u<4>) {
            let m = M::<4>(a);
            y = m.y;
            z = m.z;
            t = m.t;
        }";
    assert_eq!(simulate(source, &[181]), [10, 80, 5]);
}

#[test]
fn signed_widths() {
    let source = "module Sign<const W: uint>(a: in s<W>) -> (y: out s<W>, negative: out bool) {
            y = a;
            negative = a < 0;
        }
        #[top]
        module Top(a: in s<4>) -> (y: out s<4>, negative: out bool) {
            let sign = Sign::<4>(a);
            y = sign.y;
            negative = sign.negative;
        }";
    assert_eq!(simulate(source, &[bits(-3, 4)]), [bits(-3, 4), 1]);
}

#[test]
fn domain_parameters_on_registers_and_passed_through() {
    let source = "domain Board { clock: bclk, reset: none }
        module Flop<domain D>(a: in bool @D) -> (y: out bool @D) {
            reg r: bool @D = false;
            r.next = a;
            y = r;
        }
        module Pass<domain E>(a: in bool @E) -> (y: out bool @E) { y = Flop::<E>(a); }
        #[top]
        module Top(a: in bool @Board) -> (y: out bool @Board) { y = Pass::<Board>(a); }";
    let design = lower_source(source).unwrap();
    assert_eq!(written(&design), ["Flop::<Board>", "Pass::<Board>", "Top"]);

    let flop = &design.modules[0];
    assert!(
        flop.nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::Reg { domain, .. } if domain == DomainId(1)))
    );
    assert_eq!(flop.clocked_domains(), [DomainId(1)]);
    assert!(flop.reset_domains().is_empty());
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert!(design.top().reset_domains().is_empty());
}

#[test]
fn every_spelling_of_the_same_arguments_is_one_module() {
    let source = "module D<const W: uint = 8>(d: in u<W>) -> (q: out u<W>) { q = d; }
        module P<const W: uint>(d: in u<W>) -> (q: out u<W>) { q = D::<W>(d); }
        #[top]
        module Top(a: in u<8>) -> (x: out u<8>, y: out u<8>, z: out u<8>, w: out u<8>) {
            x = D::<8>(a);
            y = D(a);
            z = P::<8>(a);
            w = D::<0x08>(a);
        }";
    let design = lower_source(source).unwrap();
    assert_eq!(written(&design), ["D::<8>", "P::<8>", "Top"]);
}

#[test]
fn defaults_see_earlier_parameters() {
    let source =
        "module R<const A: uint, const B: uint = A>(d: in u<A>) -> (q: out u<B>) { q = d; }
        #[top]
        module Top(a: in u<5>) -> (y: out u<5>) { y = R::<5>(a); }";
    let design = lower_source(source).unwrap();
    assert_eq!(written(&design), ["R::<5, 5>", "Top"]);
}

#[test]
fn negative_explicit_arguments() {
    let source = "module Add<const K: int>(a: in s<8>) -> (y: out s<8>) { y = a +% K; }
        #[top]
        module Top(a: in s<8>) -> (y: out s<8>) { y = Add::<-2>(Add::<3>(a)); }";
    let design = lower_source(source).unwrap();
    assert!(names(&design).contains(&"Add__K_n2"));
    assert_eq!(simulate(source, &[10]), [11]);
}

#[test]
fn trace_labels_run_innermost_first() {
    let source = "module C<const W: uint>(a: in u<W>) -> (y: out u<4>) { y = a; }
        module B<const W: uint>(a: in u<W>) -> (y: out u<4>) { y = C::<W>(a); }
        module A(a: in u<8>) -> (y: out u<4>) { y = B::<8>(a); }
        #[top]
        module T(a: in u<8>) -> (y: out u<4>) { y = A(a); }";
    assert_labels(
        source,
        &[
            ("C::<W>", "in `C::<8>`, instantiated here"),
            ("B::<8>", "in `B::<8>`, instantiated here"),
            ("A", "in `A`, instantiated here"),
        ],
    );
}

#[test]
fn elaboration_limit_adds_no_labels_of_its_own() {
    let itself = "module R(a: in bool) -> (y: out bool) { y = R(a); }";
    assert_eq!(
        lower_error(itself),
        ElabErrorKind::ElaborationLimit(Limit::Instantiation(Symbol::from("R")))
    );
    assert_labels(itself, &[]);

    let generic = "module R<const N: uint>(a: in bool) -> (y: out bool) { y = R::<N>(a); }
        #[top]
        module T(a: in bool) -> (y: out bool) { y = R::<3>(a); }";
    let error = lower_source(generic).unwrap_err();
    let start = generic.find("R::<N>").unwrap() as u32;
    assert_eq!(
        (error.span.start, error.span.end),
        (start, start + "R::<N>".len() as u32)
    );
    assert_labels(generic, &[("R::<3>", "in `R::<3>`, instantiated here")]);
}

#[test]
fn errors_in_the_signature_carry_the_trace() {
    let default =
        "module D<const A: int, const W: uint = A>(d: in u<8>) -> (q: out u<8>) { q = d; }
        #[top]
        module T(a: in u<8>) -> (y: out u<8>) { y = D::<-1>(a); }";
    assert_eq!(lower_error(default), wrong_kind("W", "a `uint`"));
    assert_labels(default, &[("D::<-1>", "in `D`, instantiated here")]);

    let parameter_type = "module M<const W: Missing>(a: in bool) -> (y: out bool) { y = a; }
        #[top]
        module T(a: in bool) -> (y: out bool) { y = M::<1>(a); }";
    assert_eq!(
        lower_error(parameter_type),
        ElabErrorKind::UnknownName(Symbol::from("Missing"))
    );
    assert_labels(parameter_type, &[("M::<1>", "in `M`, instantiated here")]);

    // An error at the call itself needs no trace.
    let extra = format!(
        "{DELAY}
        #[top]
        module T(a: in u<8>) -> (y: out u<8>) {{ y = Delay::<8, 4>(a); }}"
    );
    assert_labels(&extra, &[]);
}

#[test]
fn unknown_inputs_name_the_instance_as_written() {
    let source = format!(
        "{DELAY}
        #[top] module Top(a: in u<8>) -> (y: out u<8>) {{ y = Delay::<8>(x: a); }}"
    );
    assert_eq!(
        lower_error(&source).to_string(),
        "`Delay::<8>` has no input `x`"
    );
}

#[test]
fn messages_never_show_verilog_names() {
    let source = |body: &str| {
        format!(
            "domain Board {{ clock: bclk, reset: none }}
            {DELAY} {INV}
            #[top]
            module Top(a: in u<8>, b: in bool) -> (y: out u<8>, z: out bool @Board) {{ {body} }}"
        )
    };
    for (body, kind) in [
        ("y = a; z = Inv::<Board>(b);", "DomainMismatch"),
        ("y = a; z = Inv(b);", "DomainMismatch"),
        ("y = Delay::<8>(x: a); z = false;", "UnknownInput"),
        ("y = Delay::<8>(a, a); z = false;", "ArgumentCount"),
        ("y = Delay::<8>(); z = false;", "UndrivenSignal"),
    ] {
        let error = lower_source(&source(body)).unwrap_err();
        assert_eq!(<&str>::from(&error.kind), kind, "{body}");

        let texts: Vec<&str> = std::iter::once(error.message.as_str())
            .chain(error.labels.iter().map(|(_, label)| label.as_str()))
            .collect();
        assert!(
            texts.iter().any(|text| text.contains("::<")),
            "{body}: {texts:?}"
        );
        assert!(
            texts.iter().all(|text| !text.contains("__")),
            "{body}: {texts:?}"
        );
    }
}

#[test]
fn names_in_type_and_argument_positions() {
    let module = |signature: &str, body: &str| {
        format!(
            "domain Board {{ clock: bclk, reset: none }}
            {DELAY}
            module M<const B: bool = true, const K: int = -2, domain D>{signature} {{ {body} }}
            #[top]
            module Top(a: in u<8>) -> (y: out u<8>) {{ let m = M::<true, -2, Sys>(a); y = a; }}"
        )
    };
    let port = |ty: &str| module(&format!("(a: in u<8>) -> (y: out {ty})"), "y = a;");
    let body = |statement: &str| module("(a: in u<8>) -> (y: out u<8>)", statement);

    for unknown in [
        port("u<X>"),
        port("s<X>"),
        port("Index<X>"),
        port("[bool; X]"),
        body("y = a.trunc::<X>();"),
        body("y = Delay::<X>(a);"),
    ] {
        assert_eq!(
            lower_error(&unknown),
            ElabErrorKind::UnknownName(Symbol::from("X")),
            "{unknown}"
        );
    }

    let default = "module M<const W: uint = Q>(a: in u<8>) -> (y: out u<8>) { y = a; }";
    assert_eq!(
        lower_error(default),
        ElabErrorKind::UnknownName(Symbol::from("Q"))
    );

    for (source, parameter) in [
        (port("u<D>"), "u"),
        (port("u<B>"), "u"),
        (port("u<K>"), "u"),
        (port("s<Board>"), "s"),
        (port("Index<B>"), "Index"),
        (port("[bool; K]"), "length"),
        (body("y = a.trunc::<D>();"), "trunc"),
        (body("y = Delay::<D>(a);"), "W"),
        (body("y = Delay::<Sys>(a);"), "W"),
        (body("y = Delay::<B>(a);"), "W"),
        (body("y = Delay::<K>(a);"), "W"),
    ] {
        assert_eq!(
            lower_error(&source),
            wrong_kind(parameter, "a `uint`"),
            "{source}"
        );
    }

    let domain_default = "module M<const W: uint = Sys>(a: in u<8>) -> (y: out u<8>) { y = a; }";
    assert_eq!(lower_error(domain_default), wrong_kind("W", "a `uint`"));

    assert_eq!(
        lower_error(&port("u<0>")),
        ElabErrorKind::InvalidWidth(Box::new(TypeWidth {
            ty: Symbol::from("u<0>"),
            width: BigInt::ZERO,
        }))
    );
}

#[test]
fn parameters_may_not_reuse_item_names() {
    let module = "module W(a: in bool) -> (y: out bool) { y = a; }
        #[top]
        module M<const W: uint = 3>(a: in bool) -> (y: out bool) { y = a; }";
    assert_eq!(
        lower_error(module),
        ElabErrorKind::DuplicateName(Symbol::from("W"))
    );
    assert_labels(module, &[("W", "first defined here")]);

    let domain = "domain Fast { clock: fclk, reset: none }
        module M<domain Fast>(a: in bool @Fast) -> (y: out bool @Fast) { y = a; }";
    assert_eq!(
        lower_error(domain),
        ElabErrorKind::DuplicateName(Symbol::from("Fast"))
    );
    assert_labels(domain, &[("Fast", "first defined here")]);

    let sys = "module M<const Sys: uint = 1>(a: in bool) -> (y: out bool) { y = a; }";
    assert_eq!(
        lower_error(sys),
        ElabErrorKind::DuplicateName(Symbol::from("Sys"))
    );
    assert_labels(sys, &[("Sys", "`Sys` is the default domain `std::Sys`")]);
}

#[test]
fn parameters_cannot_be_assigned() {
    for body in [
        "W = 3; y = a;",
        "W.next = 3; y = a;",
        "comb { W = 3; y = a; }",
        "comb { W.next = a; y = a; }",
    ] {
        let source =
            format!("module M<const W: uint = 3>(a: in u<W>) -> (y: out u<W>) {{ {body} }}");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::NotAssignable(Symbol::from("W")),
            "{body}"
        );
    }
}

#[test]
fn domains_are_not_values() {
    let parameter = "module M<domain D>(a: in bool) -> (y: out bool) { y = D; }
        #[top]
        module T(a: in bool) -> (y: out bool) { y = M::<Sys>(a); }";
    assert_eq!(
        lower_error(parameter),
        ElabErrorKind::UnknownName(Symbol::from("D"))
    );
    assert_labels(
        parameter,
        &[
            ("D", "`D` is a domain, not a value"),
            ("M::<Sys>", "in `M::<Sys>`, instantiated here"),
        ],
    );

    let item = "domain Fast { clock: fclk, reset: none }
        module M(a: in bool) -> (y: out bool) { y = Fast; }";
    assert_eq!(
        lower_error(item),
        ElabErrorKind::UnknownName(Symbol::from("Fast"))
    );
    assert_labels(item, &[("Fast", "`Fast` is a domain, not a value")]);
}

#[test]
fn const_parameters_are_not_domain_arguments() {
    let source = format!(
        "{INV}
        module M<const W: uint>(a: in bool) -> (y: out bool) {{ y = Inv::<W>(a); }}
        #[top]
        module T(a: in bool) -> (y: out bool) {{ y = M::<1>(a); }}"
    );
    assert_eq!(lower_error(&source), wrong_kind("D", "a domain"));
}

#[test]
fn comb_lets_may_not_reuse_parameter_names() {
    let source =
        "module M<const W: uint = 3>(a: in u<W>) -> (y: out u<W>) { comb { let W = a; y = W; } }";
    let error = lower_source(source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::DuplicateName(Symbol::from("W")));

    let parameter = source.find("W:").unwrap() as u32;
    assert_eq!(error.labels.len(), 1);
    assert_eq!(error.labels[0].0.start, parameter);
    assert_eq!(error.labels[0].1, "first defined here");
}

#[test]
fn argument_counts_read_correctly() {
    let one = format!(
        "{DELAY}
        #[top]
        module T(a: in u<8>) -> (y: out u<8>) {{ y = Delay::<8, 4>(a); }}"
    );
    assert_eq!(
        lower_error(&one).to_string(),
        "`Delay` takes 1 generic argument"
    );

    let two = "module P<const A: uint, const B: uint>(a: in bool) -> (y: out bool) { y = a; }
        #[top]
        module T(a: in bool) -> (y: out bool) { y = P::<1, 2, 3>(a); }";
    assert_eq!(
        lower_error(two).to_string(),
        "`P` takes 2 generic arguments"
    );
}

/// Returns `n` after 6 000 000 steps, more than half of an instance's budget.
const SPEND: &str = "fn spend(const n: uint) -> uint { for i in 0..6_000_000 {} n }";

#[test]
fn each_instance_spends_its_own_budget_on_its_ports() {
    let source = format!(
        "{SPEND}
        module Wide<const N: uint>(a: in u<spend(N)>) -> (y: out u<N>) {{ y = a; }}
        #[top]
        module Top(a: in u<8>, b: in u<9>) -> (y: out u<8>, z: out u<9>) {{
            y = Wide::<8>(a);
            z = Wide::<9>(b);
        }}"
    );
    assert_eq!(simulate(&source, &[5, 6]), vec![5, 6]);
}

#[test]
fn each_instance_spends_its_own_budget_on_its_generic_defaults() {
    let source = format!(
        "{SPEND}
        module Wide<const N: uint, const W: uint = spend(N)>(a: in u<W>) -> (y: out u<W>) {{ y = a; }}
        #[top]
        module Top(a: in u<8>, b: in u<9>) -> (y: out u<8>, z: out u<9>) {{
            y = Wide::<8>(a);
            z = Wide::<9>(b);
        }}"
    );
    assert_eq!(simulate(&source, &[5, 6]), vec![5, 6]);
}

#[test]
fn running_out_of_steps_names_the_instance_as_written() {
    let spin = "fn spin(const n: uint) -> uint { for i in 0..20_000_000 {} n }";
    for module in [
        "module Wide<const N: uint>(a: in u<spin(N)>) -> (y: out bool) { y = true; }",
        "module Wide<const N: uint, const W: uint = spin(N)>(a: in u<8>) -> (y: out u<W>) { y = 0; }",
    ] {
        let source = format!(
            "{spin}
            {module}
            #[top]
            module Top(a: in u<8>) -> (y: out bool) {{ y = Wide::<8>(a); }}"
        );
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::ElaborationLimit(Limit::Steps(Symbol::from("Wide::<8>"))),
            "{module}"
        );
    }
}
