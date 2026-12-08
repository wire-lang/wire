use super::*;
use crate::elab::error::DomainClash;
use crate::ir::{Edge, Reset, ResetKind, ResetPolarity};

const OTHER: &str = "domain Other { clock: clk2, reset: rst2 sync high }";

const SLOW: &str =
    "module Slow(a: in bool) -> (y: out bool) @Other { reg r: bool = false; r.next = a; y = r; }";

fn mismatch(expected: &str, actual: &str) -> ElabErrorKind {
    ElabErrorKind::DomainMismatch(DomainClash::Driver {
        expected: Symbol::from(expected),
        actual: Symbol::from(actual),
    })
}

#[test]
fn modules_default_to_sys() {
    let design = lower_source(
        "module M(a: in bool) -> (y: out bool) { reg r: bool = false; r.next = a; y = r; }",
    )
    .unwrap();
    assert_eq!(design.domains[0].name, Symbol::from("Sys"));
    assert_eq!(design.top().clocked_domains(), [SYS]);
    assert_eq!(design.top().reset_domains(), [SYS]);
    assert_eq!(design.top().inputs[0].domain, SYS);
}

#[test]
fn domain_settings() {
    let design = lower_source(
        "domain Fast { clock: fclk, reset: frst_n async low, edge: falling, init: defined, period_ps: 2_500 }
        module M(a: in bool) -> (y: out bool) @Fast { reg r: bool = false; r.next = a; y = r; }",
    )
    .unwrap();
    let fast = &design.domains[1];
    assert_eq!(fast.clock, Symbol::from("fclk"));
    assert_eq!(
        fast.reset,
        Some(Reset {
            name: Symbol::from("frst_n"),
            kind: ResetKind::Async,
            polarity: ResetPolarity::Low,
        })
    );
    assert_eq!(fast.edge, Edge::Falling);
    assert_eq!(fast.period_ps, 2_500);
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert_eq!(design.top().reset_domains(), [DomainId(1)]);
}

#[test]
fn rejects_invalid_domains() {
    let module = "module M() -> (y: out bool) { y = true; }";
    let invalid = [
        ("domain D { reset: none }", "clock"),
        ("domain D { clock: c, reset: r sync }", "reset"),
        ("domain D { clock: c, reset: r high }", "reset"),
        ("domain D { clock: c, reset: none async high }", "reset"),
        ("domain D { clock: c, edge: sideways }", "edge"),
        ("domain D { clock: c, init: 3 }", "init"),
        ("domain D { clock: c, period_ps: 0 }", "period_ps"),
    ];
    for (domain, setting) in invalid {
        let error = lower_error(&format!("{domain} {module}"));
        assert!(
            matches!(&error, ElabErrorKind::InvalidDomainSetting { setting: s, .. } if s.as_str() == setting),
            "{domain}: {error:?}"
        );
    }

    let error = |domain: &str| lower_error(&format!("{domain} {module}"));
    assert_eq!(
        error("domain D { clock: c, phase: 90 }"),
        ElabErrorKind::UnknownName(Symbol::from("phase"))
    );
    assert_eq!(
        error("domain D { clock: c, phase: 90, phase: 180 }"),
        ElabErrorKind::UnknownName(Symbol::from("phase"))
    );
    assert_eq!(
        error("domain D { clock: c, clock: d }"),
        ElabErrorKind::DuplicateName(Symbol::from("clock"))
    );
    assert_eq!(
        error("domain D { clock: c, reset: c sync high }"),
        ElabErrorKind::DuplicateName(Symbol::from("c"))
    );
    assert_eq!(
        error("domain Sys { clock: c }"),
        ElabErrorKind::DuplicateName(Symbol::from("Sys"))
    );
    assert_eq!(
        error("domain M { clock: c }"),
        ElabErrorKind::DuplicateName(Symbol::from("M"))
    );
}

#[test]
fn unknown_domains() {
    assert_eq!(
        lower_error("module M() -> (y: out bool) @Nope { y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("Nope"))
    );
    assert_eq!(
        lower_error("module M(a: in bool @Nope) -> (y: out bool) { y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("Nope"))
    );
}

#[test]
fn domains_only_on_declared_types() {
    let pinned = "module M(a: in bool) -> (y: out bool) { let b: bool @Sys = a; y = b; }";
    assert_eq!(simulate(pinned, &[1]), [1]);

    for source in [
        "struct P { x: bool @Sys } module M(p: in P) -> (y: out bool) { y = p.x; }",
        "const C: bool @Sys = true; module M() -> (y: out bool) { y = C; }",
        "module M(a: in [bool @Sys; 2]) -> (y: out bool) { y = a[0]; }",
    ] {
        assert_eq!(
            lower_error(source),
            ElabErrorKind::UnexpectedDomain,
            "{source}"
        );
    }
}

#[test]
fn rejects_mixed_domains() {
    let operation = "module M(a: in bool, b: in bool @Other) -> (y: out bool) { y = a & b; }";
    assert_eq!(
        lower_error(&format!("{OTHER} {operation}")),
        ElabErrorKind::DomainMismatch(DomainClash::Operands(
            Symbol::from("Sys"),
            Symbol::from("Other")
        ))
    );

    let output = "module M(b: in bool @Other) -> (y: out bool) { y = b; }";
    assert_eq!(
        lower_error(&format!("{OTHER} {output}")),
        mismatch("Sys", "Other")
    );

    let next = "module M(b: in bool @Other) -> (y: out bool) {
        reg r: bool = false; r.next = b; y = r;
    }";
    assert_eq!(
        lower_error(&format!("{OTHER} {next}")),
        mismatch("Sys", "Other")
    );

    // The `if` becomes a mux whose select is in `Other`.
    let comb = "module M(a: in u<4>, b: in bool @Other) -> (y: out u<4>) {
        reg r: u<4> = 0; comb { if b { r.next = a; } } y = r;
    }";
    assert!(matches!(
        lower_error(&format!("{OTHER} {comb}")),
        ElabErrorKind::DomainMismatch { .. }
    ));
}

#[test]
fn constants_combine_with_any_domain() {
    lower_source(&format!(
        "{OTHER} module M(b: in u<4> @Other) -> (y: out u<4> @Other) {{ y = b +% 3; }}"
    ))
    .unwrap();
}

#[test]
fn domains_match_by_item_not_by_settings() {
    assert_eq!(
        lower_error(
            "domain A { clock: clk } domain B { clock: clk }
            module M(a: in bool @A) -> (y: out bool @B) { y = a; }"
        ),
        mismatch("B", "A")
    );
}

#[test]
fn instance_ports_keep_their_domains() {
    let top = |ports: &str| format!("{OTHER} {SLOW} #[top] module Top{ports} {{ y = Slow(a); }}");

    let design = lower_source(&top("(a: in bool @Other) -> (y: out bool @Other)")).unwrap();
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert_eq!(design.top().reset_domains(), [DomainId(1)]);

    // A `Sys` value can't drive an `Other` input.
    assert_eq!(
        lower_error(&top("(a: in bool) -> (y: out bool @Other)")),
        mismatch("Other", "Sys")
    );
    // An `Other` instance output can't drive a `Sys` output.
    assert_eq!(
        lower_error(&top("(a: in bool @Other) -> (y: out bool)")),
        mismatch("Sys", "Other")
    );
}

#[test]
fn ports_alone_put_no_domain_in_use() {
    let design = lower_source(&format!(
        "{OTHER} module M(b: in bool @Other) -> (y: out bool @Other) {{ y = b; }}"
    ))
    .unwrap();
    assert!(design.top().clocked_domains().is_empty());
    assert!(design.top().reset_domains().is_empty());
}

#[test]
fn clock_ports_of_two_domains_clash() {
    assert_eq!(
        lower_error(
            "domain A { clock: clk }
            module M(a: in bool) -> (x: out bool, y: out bool @A) {
                reg p: bool = false;
                reg q: bool @A = false;
                p.next = a;
                q.next = q;
                x = p;
                y = q;
            }"
        ),
        ElabErrorKind::DuplicateName(Symbol::from("clk"))
    );
}

const SYNC2: &str = "#[crossing]
module Sync2(a: in bool) -> (y: out bool @Other) {
    reg s1: bool @Other = false;
    reg s2: bool @Other = false;
    s1.next = a;
    s2.next = s1;
    y = s2;
}";

#[test]
fn crossing_modules_read_other_domains_into_registers() {
    let design = lower_source(&format!("{OTHER} {SYNC2}")).unwrap();
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert_eq!(design.top().reset_domains(), [DomainId(1)]);
}

#[test]
fn only_crossing_modules_cross() {
    let plain = SYNC2.replacen("#[crossing]\n", "", 1);
    assert_eq!(
        lower_error(&format!("{OTHER} {plain}")),
        mismatch("Other", "Sys")
    );
}

#[test]
fn crossing_modules_only_cross_at_registers() {
    let operation =
        "#[crossing] module M(a: in bool, b: in bool @Other) -> (y: out bool) { y = a & b; }";
    assert!(matches!(
        lower_error(&format!("{OTHER} {operation}")),
        ElabErrorKind::DomainMismatch(DomainClash::Operands(..))
    ));

    let output = "#[crossing] module M(b: in bool @Other) -> (y: out bool) { y = b; }";
    assert_eq!(
        lower_error(&format!("{OTHER} {output}")),
        mismatch("Sys", "Other")
    );
}

/// The text under the span of the error lowering `source` gives.
fn error_text(source: &str) -> String {
    let span = lower_source(source).expect_err("source should fail").span;
    source[span.start as usize..span.end as usize].to_owned()
}

fn operands(left: &str, right: &str) -> ElabErrorKind {
    ElabErrorKind::DomainMismatch(DomainClash::Operands(
        Symbol::from(left),
        Symbol::from(right),
    ))
}

/// A crossing module whose register in `Other` loads `next`, with `d` in
/// `Sys` and `take` and `at` in `Other`.
fn crossing(next: &str) -> String {
    format!(
        "{OTHER} #[crossing]
        module M(d: in [u<4>; 4], take: in bool @Other, at: in u<2> @Other, slow: in bool)
            -> (y: out u<4> @Other) {{
            reg r: u<4> @Other = 0;
            {next}
            y = r;
        }}"
    )
}

#[test]
fn a_crossing_register_chooses_by_its_own_domain() {
    for next in [
        "r.next = if take { d[0] } else { r };",
        "r.next = match at { 0 => d[1], 1 => r, _ => 7 };",
        "comb { if take { r.next = d[2]; } }",
        "r.next = d[at];",
        "let chosen = if take { d[at] } else { r }; r.next = chosen;",
        "r.next = if take { if at == 1 { d[0] } else { d[1] } } else { r };",
    ] {
        lower_source(&crossing(next)).unwrap_or_else(|error| panic!("{next}: {error:?}"));
    }
}

#[test]
fn a_choice_by_another_domain_does_not_cross() {
    let source = crossing("r.next = if slow { d[0] } else { r };");
    assert_eq!(lower_error(&source), operands("Other", "Sys"));
    assert_eq!(error_text(&source), "if slow { d[0] } else { r }");
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.labels[0].1, "this chooses in domain `Sys`");
    assert_eq!(error.labels[1].1, "the register is in domain `Other`");

    let index = crossing("r.next = d[(slow as u<2>)];");
    assert_eq!(lower_error(&index), operands("Other", "Sys"));
}

#[test]
fn a_let_declared_in_a_domain_is_no_choice() {
    let pinned = crossing("let v: u<4> @Other = d[0]; r.next = v;");
    assert_eq!(lower_error(&pinned), mismatch("Other", "Sys"));
    assert_eq!(error_text(&pinned), "d[0]");

    let chosen = crossing("let v: u<4> @Other = if take { d[0] } else { r }; r.next = v;");
    assert_eq!(lower_error(&chosen), operands("Other", "Sys"));

    lower_source(&crossing("let v: u<4> @Sys = d[0]; r.next = v;")).unwrap();
}

#[test]
fn a_choice_that_crosses_is_used_only_as_next() {
    let source = format!(
        "{OTHER} #[crossing]
        module M(d: in u<4>, take: in bool @Other) -> (y: out u<4> @Other, z: out u<4> @Other) {{
            reg r: u<4> @Other = 0;
            let chosen = if take {{ d }} else {{ r }};
            r.next = chosen;
            y = r;
            z = chosen;
        }}"
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(DomainClash::Operands(..))
    ));
    assert_eq!(error_text(&source), "if take { d } else { r }");

    let operation = crossing("r.next = if take { d[0] } else { r } +% 1;");
    assert!(matches!(
        lower_error(&operation),
        ElabErrorKind::DomainMismatch(DomainClash::Operands(..))
    ));
}

#[test]
fn only_crossing_modules_choose_across_domains() {
    let plain = crossing("r.next = if take { d[0] } else { r };").replacen("#[crossing]", "", 1);
    assert!(matches!(
        lower_error(&plain),
        ElabErrorKind::DomainMismatch(..)
    ));
}

#[test]
fn a_period_is_a_compile_time_expression() {
    let source = "const P: uint = 2_500;
        domain F { clock: fclk, reset: none, period_ps: P * 2 }
        module M(a: in bool) -> (y: out bool) @F { y = a; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.domains[1].period_ps, 5_000);

    let negative = "domain F { clock: fclk, reset: none, period_ps: 1 - 2 }
        module M(a: in bool) -> (y: out bool) @F { y = a; }";
    assert!(matches!(
        lower_error(negative),
        ElabErrorKind::InvalidDomainSetting { .. }
    ));
}

#[test]
fn a_let_with_a_domain_is_in_that_domain() {
    let source = |body: &str| {
        format!("{OTHER} module M(a: in bool, b: in bool @Other) -> (y: out bool) {{ {body} }}")
    };
    assert_eq!(
        lower_error(&source("let v: bool @Other = a; y = a;")),
        mismatch("Other", "Sys")
    );
    let error = lower_source(&source("let v: bool @Other = a; y = a;")).unwrap_err();
    assert_eq!(error.labels[0].1, "`v` is in domain `Other`");

    assert_eq!(
        lower_error(&source("let v: bool @Other = b; y = v;")),
        mismatch("Sys", "Other")
    );
    assert_eq!(
        lower_error(&source("let v: bool @Other; v = a; y = a;")),
        mismatch("Other", "Sys")
    );
    assert_eq!(
        lower_error(&source("comb { let v: bool @Other = a; y = a; }")),
        mismatch("Other", "Sys")
    );
    assert_eq!(
        lower_error(&source("let (v, w): (bool, bool) @Other = (a, a); y = a;")),
        mismatch("Other", "Sys")
    );
}

#[test]
fn a_let_in_a_compile_time_function_has_no_domain() {
    let source = |ty: &str| {
        format!(
            "fn f(const n: uint) -> uint {{ let m: {ty} = n; m }}
            module M() -> (y: out u<4>) {{ y = f(2); }}"
        )
    };
    for ty in ["uint @Sys", "u<4> @Sys"] {
        let source = source(ty);
        let error = lower_source(&source).unwrap_err();
        assert_eq!(error.kind, ElabErrorKind::UnexpectedDomain, "{ty}");
        assert_eq!(
            &source[error.span.start as usize..error.span.end as usize],
            ty
        );
    }

    let hardware = "fn f(x: u<4>) -> u<4> { let m: u<4> @Sys = x; m }
        module M(a: in u<4>) -> (y: out u<4>) { y = f(a); }";
    assert_eq!(simulate(hardware, &[3]), [3]);
}

#[test]
fn memories_and_registers_without_a_reset_value_need_no_reset() {
    let design = lower_source(
        "module M(we: in bool, a: in u<2>, d: in u<8>) -> (y: out u<8>, z: out u<8>) {
            mem m: [u<8>; 4];
            comb { if we { m.write(a, d); } }
            y = m.read(a);
            reg free: u<8>;
            free.next = d;
            z = free;
        }",
    )
    .unwrap();
    assert_eq!(design.top().clocked_domains(), [SYS]);
    assert!(design.top().reset_domains().is_empty());
}

#[test]
fn registers_with_a_reset_value_and_assertions_need_the_reset() {
    let register = lower_source(
        "module M(d: in u<8>) -> (y: out u<8>) { reg kept: u<8> = 0; kept.next = d; y = kept; }",
    )
    .unwrap();
    assert_eq!(register.top().reset_domains(), [SYS]);

    let assertion = lower_source("module M(d: in u<8>) -> () { assert d != 3; }").unwrap();
    assert_eq!(assertion.top().reset_domains(), [SYS]);
}

#[test]
fn an_instance_passes_up_only_the_resets_it_reads() {
    let hold = "module Hold(d: in u<8>) -> (y: out u<8>) { reg r: u<8>; r.next = d; y = r; }
        module Count() -> (y: out u<8>) { reg c: u<8> = 0; c.next = c +% 1; y = c; }";
    let design = lower_source(&format!(
        "{hold} #[top] module Top(d: in u<8>) -> (y: out u<8>) {{ y = Hold(d); }}"
    ))
    .unwrap();
    assert!(
        design
            .modules
            .iter()
            .all(|module| module.reset_domains().is_empty())
    );
    assert_eq!(design.top().clocked_domains(), [SYS]);

    let design = lower_source(&format!(
        "{hold} #[top] module Top(d: in u<8>) -> (y: out u<8>) {{ y = Hold(d) +% Count(); }}"
    ))
    .unwrap();
    assert_eq!(design.top().reset_domains(), [SYS]);
    let hold = design
        .modules
        .iter()
        .find(|module| module.name == Symbol::from("Hold"));
    assert!(hold.expect("Hold is elaborated").reset_domains().is_empty());
}
