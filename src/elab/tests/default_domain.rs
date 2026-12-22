use super::*;
use crate::compile::{Source, check_sources};
use crate::elab::error::DomainClash;
use crate::verilog::emit_verilog;

const PIXEL: &str = "domain Pixel { clock: pclk, reset: none }";

const TICK: &str = "module Tick() -> (n: u<4>) {
    reg r: u<4> = 0;
    r.next = r +% 1;
    n = r;
}";

/// How messages name each module of `source`'s design.
fn written(source: &str) -> Vec<String> {
    let design = lower_source(source).unwrap();
    let modules = design.modules.iter();
    modules.map(|module| module.written.to_string()).collect()
}

/// Each emitted module's Verilog name with its clock and reset inputs.
fn clocked(source: &str) -> Vec<(String, Vec<String>)> {
    let design = lower_source(source).unwrap();
    emit_verilog(&design)
        .into_iter()
        .map(|(name, text)| {
            let ports = text
                .lines()
                .filter_map(|line| line.trim().strip_prefix("input wire "))
                .map(|port| port.trim_end_matches(',').to_owned())
                .filter(|port| ["clk", "rst", "pclk", "prst"].contains(&port.as_str()))
                .collect();
            (name.to_string(), ports)
        })
        .collect()
}

fn module(name: &str, ports: &[&str]) -> (String, Vec<String>) {
    let ports = ports.iter().map(|port| (*port).to_owned()).collect();
    (name.to_owned(), ports)
}

/// Each error `wire check` finds in `source`: its kind and the text its span covers.
fn errors(source: &str) -> Vec<(&'static str, String)> {
    let sources = [Source {
        package: Vec::new(),
        id: SourceId::new(0),
        text: source,
        directory: std::path::PathBuf::new(),
        file: Symbol::from(""),
    }];
    let mut found: Vec<(u32, &'static str, String)> = check_sources(&sources, None, None)
        .errors
        .into_iter()
        .map(crate::diagnostics::Diagnostic::from)
        .map(|diagnostic| {
            let span = diagnostic.span;
            let text = &source[span.start as usize..span.end as usize];
            (span.start, diagnostic.code, text.to_owned())
        })
        .collect();
    found.sort();
    found.dedup();
    found
        .into_iter()
        .map(|(_, kind, text)| (kind, text))
        .collect()
}

#[test]
fn a_module_without_a_domain_runs_in_its_users_default_domain() {
    let source = format!(
        "{PIXEL} {TICK}
        #[top] module Top() -> (y: u<4>) @Pixel {{ y = Tick().n; }}"
    );
    assert_eq!(written(&source), ["Tick @Pixel", "Top"]);
    assert_eq!(
        clocked(&source),
        [module("Tick", &["pclk"]), module("Top", &["pclk"])]
    );

    // Nothing connects to the instance, so nothing but the default decides.
    let unused = format!(
        "{PIXEL} {TICK}
        #[top] module Top(a: bool) -> (y: bool) @Pixel {{ let tick = Tick(); y = a; }}"
    );
    assert_eq!(written(&unused), ["Tick @Pixel", "Top"]);
}

#[test]
fn the_top_module_without_a_domain_is_in_sys() {
    let source = format!("{PIXEL} #[top] {TICK}");
    assert_eq!(written(&source), ["Tick"]);
    assert_eq!(clocked(&source), [module("Tick", &["clk", "rst"])]);

    let source = format!(
        "{TICK}
        #[top] module Top() -> (y: u<4>) {{ y = Tick().n; }}"
    );
    assert_eq!(written(&source), ["Tick", "Top"]);
    assert_eq!(
        clocked(&source),
        [
            module("Tick", &["clk", "rst"]),
            module("Top", &["clk", "rst"])
        ]
    );
}

#[test]
fn a_connected_value_decides_before_the_default() {
    // An output's reader.
    let source = format!(
        "{PIXEL} {TICK}
        #[top] module Top() -> (y: u<4> @Pixel) {{ y = Tick().n; }}"
    );
    assert_eq!(written(&source), ["Tick @Pixel", "Top"]);
    assert_eq!(
        clocked(&source),
        [module("Tick", &["pclk"]), module("Top", &["pclk"])]
    );

    // An input's driver.
    let source = format!(
        "{PIXEL}
        module Hold(a: u<4>) -> (y: u<4>) {{ reg r: u<4> = 0; r.next = a; y = r; }}
        #[top] module Top(a: u<4> @Pixel) -> () {{ let held = Hold(a); }}"
    );
    assert_eq!(written(&source), ["Hold @Pixel", "Top"]);

    // A `let` with a domain.
    let source = format!(
        "{PIXEL} {TICK}
        #[top] module Top() -> () @Pixel {{ let n: u<4> @Sys = Tick().n; }}"
    );
    assert_eq!(written(&source), ["Tick", "Top"]);
}

#[test]
fn a_module_in_two_domains_is_two_instances() {
    let source = format!(
        "{PIXEL} {TICK}
        #[top] module Top() -> (y: u<4> @Pixel, z: u<4>) {{ y = Tick().n; z = Tick().n; }}"
    );
    assert_eq!(written(&source), ["Tick @Pixel", "Tick", "Top"]);
    assert_eq!(
        clocked(&source),
        [
            module("Tick__domain_Pixel", &["pclk"]),
            module("Tick", &["clk", "rst"]),
            module("Top", &["clk", "rst", "pclk"]),
        ]
    );
    assert_eq!(simulate(&source, &[]), [0, 0]);
}

#[test]
fn the_domain_follows_the_generic_arguments_in_names() {
    let source = format!(
        "{PIXEL}
        module Delay<const N: uint>(d: u<4>) -> (q: u<4>) {{
            reg r: u<4> = N;
            r.next = d;
            q = r;
        }}
        #[top]
        module Top(a: u<4>, b: u<4> @Pixel) -> (x: u<4>, y: u<4> @Pixel, z: u<4> @Pixel) {{
            x = Delay::<2>(a);
            y = Delay::<2>(b);
            z = Delay::<3>(b);
        }}"
    );
    assert_eq!(
        written(&source),
        [
            "Delay::<2>",
            "Delay::<2> @Pixel",
            "Delay::<3> @Pixel",
            "Top"
        ]
    );
    let names: Vec<String> = clocked(&source).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        names,
        [
            "Delay__N_2",
            "Delay__N_2__domain_Pixel",
            "Delay__N_3__domain_Pixel",
            "Top"
        ]
    );
}

#[test]
fn the_domain_passes_down_a_chain() {
    let source = format!(
        "{PIXEL} {TICK}
        module Mid() -> (n: u<4>) {{ n = Tick().n; }}
        module Outer() -> (n: u<4>) {{ n = Mid().n; }}
        #[top] module Top() -> (y: u<4> @Pixel, z: u<4>) {{ y = Outer().n; z = Outer().n; }}"
    );
    assert_eq!(
        written(&source),
        [
            "Tick @Pixel",
            "Mid @Pixel",
            "Outer @Pixel",
            "Tick",
            "Mid",
            "Outer",
            "Top"
        ]
    );
}

#[test]
fn a_module_that_names_its_domain_is_instantiated_without_naming_it() {
    let source = "domain Pixel { clock: pclk, reset: prst sync high }
        domain Free { clock: fclk, reset: none }
        module Leaf<domain D>(a: bool) -> (guarded: bool) @D {
            reg r: bool = false;
            r.next = a && !D.in_reset;
            if D.has_reset { guarded = r; } else { guarded = false; }
        }
        module Mid(a: bool) -> (guarded: bool) { guarded = Leaf(a).guarded; }
        #[top]
        module Top(a: bool @Pixel, b: bool @Free) -> (y: bool @Pixel, z: bool @Free) {
            y = Mid(a).guarded;
            z = Mid(b).guarded;
        }";
    assert_eq!(
        written(source),
        [
            "Leaf::<Pixel>",
            "Mid @Pixel",
            "Leaf::<Free>",
            "Mid @Free",
            "Top"
        ]
    );
}

#[test]
fn a_pipeline_without_a_domain_runs_in_its_callers() {
    let source = format!(
        "{PIXEL}
        pipeline inc(x: u<4>) -> u<4> latency 1 {{
            let y = x +% 1;
            stage;
            y
        }}
        #[top] module Top(a: u<4>) -> (y: u<4>) @Pixel {{ y = inc(a); }}"
    );
    assert_eq!(written(&source), ["inc @Pixel", "Top"]);
    assert_eq!(
        clocked(&source),
        [module("inc", &["pclk"]), module("Top", &["pclk"])]
    );
}

#[test]
fn an_extern_module_and_its_model_follow_the_instance() {
    let source = format!(
        "{PIXEL}
        #[sim(MacModel)]
        extern module Mac(clk: clock, a: u<4>) -> (p: u<4>);
        module MacModel(a: u<4>) -> (p: u<4>) {{ reg r: u<4> = 0; r.next = a; p = r; }}
        #[top] module Top(a: u<4>) -> (y: u<4>) @Pixel {{ y = Mac(a).p; }}"
    );
    assert_eq!(written(&source), ["MacModel @Pixel", "Mac @Pixel", "Top"]);
    let design = lower_source(&source).unwrap();
    let text = &emit_verilog(&design)[0].1;
    assert!(
        text.contains("Mac Mac_0 (.clk(pclk), .a(a), .p(Mac_0_p));"),
        "{text}"
    );

    // An extern module that writes its domain gives it to its model.
    let fixed = source.replace("-> (p: u<4>);", "-> (p: u<4>) @Pixel;");
    assert_eq!(written(&fixed), ["MacModel @Pixel", "Mac", "Top"]);
}

#[test]
fn a_module_that_takes_its_default_domain_nowhere_has_none() {
    // Every port names its domain, and there is nothing else.
    let source = format!(
        "{PIXEL}
        module Inv<domain D>(a: bool @D) -> (y: bool @D) {{ y = !a; }}
        module Inner(a: bool) -> (y: bool) {{ y = Inv(a); }}
        #[top]
        module Top(a: bool, b: bool @Pixel) -> (x: bool, y: bool @Pixel, z: bool) {{
            x = Inner(a);
            y = Inv(b);
            z = Inv::<Sys>(a);
        }}"
    );
    assert_eq!(
        written(&source),
        ["Inv::<Sys>", "Inner", "Inv::<Pixel>", "Top"]
    );

    // A register without a domain takes it.
    let source = format!(
        "{PIXEL}
        module Flop<domain D>(a: bool @D) -> (y: bool @D) {{
            reg r: bool = false;
            y = a;
        }}
        #[top] module Top(a: bool) -> (y: bool) @Pixel {{ y = Flop::<Pixel>(a); }}"
    );
    assert_eq!(written(&source), ["Flop::<Pixel> @Pixel", "Top"]);

    // So does an instance that nothing places, if it takes its own. `Bare`
    // decides the clock of the `Tick` two levels down.
    let source = format!(
        "{PIXEL} {TICK}
        module Shell(a: bool @Pixel) -> (y: bool @Pixel) {{ let tick = Tick(); y = a; }}
        module Bare(a: bool @Pixel) -> (y: bool @Pixel) {{ y = Shell(a); }}
        #[top] module Top(a: bool) -> (y: bool) @Pixel {{ y = Bare(a); }}"
    );
    assert_eq!(
        written(&source),
        ["Tick @Pixel", "Shell @Pixel", "Bare @Pixel", "Top"]
    );
}

#[test]
fn an_instance_nothing_places_follows_a_default_other_than_sys() {
    let source = format!(
        "use std::cdc::SyncBits;
        {PIXEL} {TICK}
        #[top] module Top() -> (y: u<4>) @Pixel {{ y = SyncBits(Tick().n); }}"
    );
    let design = lower_source(&source).unwrap();
    let named: Vec<&str> = design
        .modules
        .iter()
        .map(|module| module.written.as_str())
        .filter(|name| name.starts_with("Tick") || name.starts_with("SyncBits"))
        .collect();
    assert_eq!(named, ["Tick @Pixel", "SyncBits::<4, Pixel, Pixel>"]);

    let pinned = source.replace(
        "module Tick() -> (n: u<4>) {",
        "module Tick() -> (n: u<4>) @Sys {",
    );
    let design = lower_source(&pinned).unwrap();
    assert!(
        design
            .modules
            .iter()
            .any(|module| module.written.as_str() == "Tick")
    );
    assert!(
        design
            .modules
            .iter()
            .any(|module| module.written.as_str() == "SyncBits::<4, Sys, Pixel>")
    );
}

#[test]
fn a_mismatch_says_where_the_domain_was_inferred() {
    let source = format!(
        "{PIXEL}
        module Add(a: u<4>, b: u<4>) -> (y: u<4>) {{ y = a +% b; }}
        #[top] module Top(a: u<4>, b: u<4> @Pixel) -> () {{ let sum = Add(a, b); }}"
    );
    let failure = lower_source(&source).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::DomainMismatch(DomainClash::Driver {
            expected: "Sys".into(),
            actual: "Pixel".into()
        })
    );
    assert_eq!(
        &source[failure.span.start as usize..failure.span.end as usize],
        "b"
    );
    let labels: Vec<&str> = failure
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "`sum.b` is in domain `Sys`",
            "the domain of `Add` inferred as `Sys` here"
        ]
    );
    // An unnamed instance is named without its domain, which the label gives.
    let unnamed = source
        .replace(
            "(a: u<4>, b: u<4> @Pixel) -> ()",
            "(a: u<4> @Pixel, b: u<4>) -> (y: u<4> @Pixel)",
        )
        .replace("let sum = Add(a, b);", "y = Add(a, b);");
    let failure = lower_source(&unnamed).unwrap_err();
    let labels: Vec<&str> = failure
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "`Add.b` is in domain `Pixel`",
            "the domain of `Add` inferred as `Pixel` here"
        ]
    );
}

#[test]
fn a_body_that_names_sys_is_checked_in_each_domain() {
    let source = format!(
        "{PIXEL}
        module Hold(a: bool) -> (y: bool) {{ reg r: bool = false; r.next = a && !Sys.in_reset; y = r; }}
        #[top] module Top(a: bool) -> (y: bool) {{ y = Hold(a); }}"
    );
    assert!(lower_source(&source).is_ok());

    let pixel = source.replace("(y: bool) { y = Hold", "(y: bool) @Pixel { y = Hold");
    let failure = lower_source(&pixel).unwrap_err();
    assert!(matches!(failure.kind, ElabErrorKind::DomainMismatch(_)));
    let labels: Vec<&str> = failure
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(labels.last(), Some(&"in `Hold @Pixel`, instantiated here"));
}

#[test]
fn an_instance_is_checked_when_its_user_has_an_error() {
    let source = format!(
        "{PIXEL}
        module Narrow(a: u<8>) -> (y: u<4>) {{ y = a; }}
        module Mid(a: u<8>) -> (y: u<4>) {{ y = Narrow(a); }}
        #[top]
        module Top(a: u<8>) -> (y: u<4>) @Pixel {{
            let wide: u<4> = 300;
            y = Mid(a);
        }}"
    );
    assert_eq!(
        errors(&source),
        [
            ("TypeMismatch", "a".to_owned()),
            ("ValueOutOfRange", "300".to_owned())
        ]
    );

    // The domain is a guess, so the labels name the instances without one.
    let sources = [Source {
        package: Vec::new(),
        id: SourceId::new(0),
        text: &source,
        directory: std::path::PathBuf::new(),
        file: Symbol::from(""),
    }];
    let found = check_sources(&sources, None, None).errors;
    let mismatch = found
        .iter()
        .find_map(|failure| match failure {
            CompileError::Elab(failure)
                if matches!(failure.kind, ElabErrorKind::TypeMismatch { .. }) =>
            {
                Some(failure)
            }
            _ => None,
        })
        .unwrap();
    let labels: Vec<&str> = mismatch
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "in `Narrow`, instantiated here",
            "in `Mid`, instantiated here"
        ]
    );
}

const HOLD: &str = "module Hold(a: bool) -> (y: bool) {
    reg r: bool = false;
    r.next = a && !Pixel.in_reset;
    y = r;
}";

#[test]
fn a_guessed_domain_gives_no_domain_error() {
    // `Hold` is right in `Pixel`, where the connection places it. `Top` has
    // an error, so `Hold` is checked in `Sys`, a guess.
    let source = format!(
        "domain Pixel {{ clock: pclk, reset: prst sync high }}
        {HOLD}
        #[top]
        module Top(a: bool @Pixel) -> (y: bool @Pixel) {{
            let wide: u<4> = 300;
            y = Hold(a);
        }}"
    );
    assert_eq!(errors(&source), [("ValueOutOfRange", "300".to_owned())]);
    assert!(lower_source(&source.replace("let wide: u<4> = 300;", "")).is_ok());
}

#[test]
fn a_domain_error_waits_for_its_users_error() {
    let source = format!(
        "domain Pixel {{ clock: pclk, reset: prst sync high }}
        {HOLD}
        #[top]
        module Top(a: bool) -> (y: bool) {{
            let wide: u<4> = 300;
            y = Hold(a);
        }}"
    );
    assert_eq!(errors(&source), [("ValueOutOfRange", "300".to_owned())]);
    assert_eq!(
        errors(&source.replace("let wide: u<4> = 300;", "")),
        [("DomainMismatch", "a && !Pixel.in_reset".to_owned())]
    );
}

#[test]
fn a_guessed_domain_needs_no_reset() {
    // In `Pixel`, the guess, `Pulse` would source a reset the domain lacks.
    let source = format!(
        "{PIXEL}
        module Pulse(a: bool) -> (r: reset) {{ r = a; }}
        #[top]
        module Top(a: bool @Sys) -> () @Pixel {{
            let wide: u<4> = 300;
            let pulse = Pulse(a);
        }}"
    );
    assert_eq!(errors(&source), [("ValueOutOfRange", "300".to_owned())]);
}

#[test]
fn an_extern_module_in_a_guessed_domain_has_its_names_checked() {
    let source = format!(
        "{PIXEL}
        #[sim(Model)]
        extern module Mac(clk: clock, #[name(\"clk\")] a: u<4>) -> (p: u<4>);
        module Model(a: u<4>) -> (p: u<4>) {{
            reg r: u<4> = 0;
            r.next = if Pixel.in_reset {{ 0 }} else {{ a }};
            p = r;
        }}
        #[top]
        module Top(a: u<4> @Pixel) -> (y: u<4> @Pixel) {{
            let wide: u<4> = 300;
            y = Mac(a).p;
        }}"
    );
    let found = errors(&source);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].0, "DuplicateName");
    assert_eq!(found[1], ("ValueOutOfRange", "300".to_owned()));

    // The model is right in `Pixel` and probed in `Sys`. Its own errors show.
    let named = source.replace("#[name(\"clk\")] ", "");
    assert_eq!(errors(&named), [("ValueOutOfRange", "300".to_owned())]);
    let narrow = named.replace("reg r: u<4> = 0;", "reg r: u<2> = 0;");
    let kinds: Vec<&str> = errors(&narrow).into_iter().map(|(kind, _)| kind).collect();
    assert_eq!(kinds, ["TypeMismatch", "TypeMismatch", "ValueOutOfRange"]);
}

#[test]
fn a_guessed_domain_without_a_reset_still_checks_the_body() {
    let source = format!(
        "{PIXEL}
        module Pulse(a: bool) -> (r: reset) {{ let narrow: u<2> = 9; r = a; }}
        #[top]
        module Top(a: bool @Sys) -> () @Pixel {{
            let wide: u<4> = 300;
            let pulse = Pulse(a);
        }}"
    );
    assert_eq!(
        errors(&source),
        [
            ("ValueOutOfRange", "9".to_owned()),
            ("ValueOutOfRange", "300".to_owned())
        ]
    );

    // A domain the port names is no guess.
    let named = source
        .replace(
            "(a: bool) -> (r: reset)",
            "(a: bool @Pixel) -> (r: reset @Pixel)",
        )
        .replace("let narrow: u<2> = 9; ", "");
    assert_eq!(
        errors(&named),
        [
            ("InvalidDomainSetting", "reset @Pixel".to_owned()),
            ("ValueOutOfRange", "300".to_owned())
        ]
    );
}

#[test]
fn a_guessed_domain_is_in_no_message() {
    let source = format!(
        "{PIXEL}
        module Pads(pad: inout bool) -> () {{}}
        #[top]
        module Top(pad: inout bool) -> () @Pixel {{
            let wide: u<4> = 300;
            Pads(pad);
        }}"
    );
    let sources = [Source {
        package: Vec::new(),
        id: SourceId::new(0),
        text: &source,
        directory: std::path::PathBuf::new(),
        file: Symbol::from(""),
    }];
    let found = check_sources(&sources, None, None).errors;
    let messages: Vec<String> = found.iter().map(|failure| failure.to_string()).collect();
    assert!(
        messages
            .iter()
            .any(|message| message.starts_with("`Pads` has `inout` port `pad`")),
        "{messages:?}"
    );
}

#[test]
fn an_instance_with_an_error_does_not_stop_the_others() {
    let source = format!(
        "{PIXEL}
        module Pulse(a: bool) -> (r: reset) {{ r = a; }}
        module Narrow(a: u<8>) -> (y: u<4>) {{ y = a; }}
        #[top]
        module Top(a: bool, b: u<8>) -> (y: u<4>) @Pixel {{
            let pulse = Pulse(a);
            y = Narrow(b);
        }}"
    );
    assert_eq!(
        errors(&source),
        [
            ("InvalidDomainSetting", "reset".to_owned()),
            ("TypeMismatch", "a".to_owned())
        ]
    );
}

const RESET_PIXEL: &str = "domain Pixel { clock: pclk, reset: prst sync high }";

const USER: &str = "module User(a: bool @Pixel) -> (y: bool @Pixel) { y = Hold(a); }";

const IDLE_TOP: &str = "#[top] module Top(a: bool) -> (y: bool) { y = a; }";

#[test]
fn a_module_checked_on_its_own_comes_after_the_modules_that_use_it() {
    // Nothing reaches `User` or `Hold`. `Hold` is right in `Pixel`, where
    // `User` places it, whichever is declared first.
    for (first, second) in [(HOLD, USER), (USER, HOLD)] {
        let source = format!("{RESET_PIXEL} {first} {second} {IDLE_TOP}");
        assert_eq!(errors(&source), []);
    }

    // So is a model, which its extern module places.
    let source = format!(
        "{RESET_PIXEL} {HOLD}
        #[sim(Hold)]
        extern module Mac(clk: clock, rst: reset, a: bool) -> (y: bool) @Pixel;
        {IDLE_TOP}"
    );
    assert_eq!(errors(&source), []);
}

#[test]
fn a_module_nothing_instantiates_is_checked_in_sys() {
    let source = format!("{RESET_PIXEL} {HOLD} {IDLE_TOP}");
    assert_eq!(
        errors(&source),
        [("DomainMismatch", "a && !Pixel.in_reset".to_owned())]
    );

    // A module does not count as its own user.
    let recursive = source.replace(
        "reg r: bool = false;",
        "if false { let again = Hold(a); } reg r: bool = false;",
    );
    assert_eq!(
        errors(&recursive),
        [("DomainMismatch", "a && !Pixel.in_reset".to_owned())]
    );
}

#[test]
fn a_module_no_user_compiled_is_checked_up_to_domain_inference() {
    // The only instances are in a branch that is not taken.
    let source = format!(
        "{RESET_PIXEL} {HOLD}
        module Narrow(a: u<8>) -> (y: u<4>) {{ y = a; }}
        module User(a: bool @Pixel, b: u<8> @Pixel) -> (y: bool @Pixel) {{
            if false {{
                let held = Hold(a);
                let narrow = Narrow(b);
            }}
            y = a;
        }}
        {IDLE_TOP}"
    );
    assert_eq!(errors(&source), [("TypeMismatch", "a".to_owned())]);

    // The user is under an instance that an error leaves out.
    let source = format!(
        "{RESET_PIXEL} {HOLD}
        module Wrap<domain D>(a: bool @D) -> (y: bool @D) @D {{ y = Hold(a); }}
        #[top]
        module Top(a: bool @Pixel) -> (y: bool @Pixel) {{
            let wide: u<4> = 300;
            y = Wrap(a);
        }}"
    );
    assert_eq!(errors(&source), [("ValueOutOfRange", "300".to_owned())]);
}
