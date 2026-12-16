use std::path::Path;

use super::*;
use crate::compile::compile_tests;
use crate::elab::error::ClockClash;
use crate::ir::{Clocking, Signal};

/// A board whose PLL sources `Sys`'s clock and whose synchronizer drives
/// `Sys`'s reset once the PLL locks.
const BOARD: &str = "
    domain Osc { clock: clk_100, reset: none, period_ps: 10_000 }
    module PllModel() -> (lock: bool) @Osc { lock = true; }
    #[sim(PllModel)]
    extern module Pll(ref_clk: clock @Osc) -> (out: clock @Sys, lock: bool) @Osc;
    module Board(button: bool) -> (leds: u<4>) {
        let pll = Pll();
        let sync = std::reset::Synchronizer::<Sys>(!pll.lock);
        reg c: u<4> = 0;
        c.next = if button { c +% 1 } else { c };
        leds = c;
    }";

/// The design of `source`'s only test, or its first error.
fn lower_test(source: &str) -> ElabResult<Design> {
    let mut tests = compile_tests(SourceId::new(0), source, Path::new(""), "").unwrap();
    assert_eq!(tests.len(), 1);
    match tests.remove(0).result.map_err(first_error) {
        Ok((design, _)) => Ok(design),
        Err(CompileError::Elab(error)) => Err(error),
        Err(error) => panic!("source should lex and parse: {error}"),
    }
}

/// The error of `source`'s only test.
fn test_error(source: &str) -> ElabError {
    lower_test(source).expect_err("the test should fail to lower")
}

/// The text `span` covers in `source`.
fn text(source: &str, span: Span) -> &str {
    &source[span.start as usize..span.end as usize]
}

/// The clock and reset of `domain`.
fn clock_and_reset(design: &Design, domain: &str) -> [Clocking; 2] {
    let id = (0..design.domains.len())
        .map(|id| DomainId(id as u32))
        .find(|&id| design.domain(id).name.as_str() == domain)
        .expect("the domain exists");
    [
        Clocking::new(id, Signal::Clock),
        Clocking::new(id, Signal::Reset),
    ]
}

#[test]
fn a_test_uses_the_clock_and_reset_an_instance_sources() {
    let source = format!(
        "{BOARD}
        #[test(cycles = 8)]
        module t() {{
            let button: bool = std::test::stimuli([true]);
            let board = Board(button);
            reg seen: u<4> = 0;
            seen.next = seen +% 1;
            assert board.leds == seen;
        }}"
    );
    let design = lower_test(&source).unwrap();
    let [clock, reset] = clock_and_reset(&design, "Sys");
    let top = design.top();
    assert!(top.needs.contains(&clock) && top.needs.contains(&reset));
    assert_eq!(top.inherited, [clock]);
    assert!(top.driver(reset.domain).is_some());
    assert!(top.clock_ports().all(|port| port.domain != clock.domain));

    // The board passes its reset up as `rst`.
    let board = (top.instances.iter())
        .map(|instance| design.module(instance.module))
        .find(|module| module.name.as_str() == "Board")
        .expect("the test instantiates `Board`");
    let passed: Vec<&str> = (board.outputs.iter())
        .filter(|output| output.passed)
        .map(|output| output.name.as_str())
        .collect();
    assert_eq!(passed, ["rst"]);

    // Simulation drives the PLL's clock as a port of the test.
    let simulated = design.simulation().unwrap();
    assert!(simulated.top().inherited.is_empty());
    assert!(simulated.top().clock_ports().any(|port| port == clock));
    assert!(simulated.top().clock_ports().all(|port| port != reset));
}

#[test]
fn a_reset_passes_up_through_every_module_on_the_way() {
    let source = format!(
        "{BOARD}
        module Shell() -> (leds: u<4>) {{ leds = Board(true).leds; }}
        #[test(cycles = 8)]
        module t() {{
            let shell = Shell();
            assert shell.leds == shell.leds;
        }}"
    );
    let design = lower_test(&source).unwrap();
    let top = design.top();
    let shell = design.module(top.instances[0].module);
    let board = design.module(shell.instances[0].module);
    for module in [shell, board] {
        let passed = module.outputs.iter().filter(|output| output.passed);
        assert_eq!(passed.count(), 1, "{}", module.name);
    }
    // `Shell` reads the reset from its instance only to pass it up.
    let [_, reset] = clock_and_reset(&design, "Sys");
    assert!(shell.driver(reset.domain).is_some());
    assert!(shell.clock_ports().all(|port| port != reset));
}

#[test]
fn a_reset_an_extern_module_sources_is_a_reset_of_the_simulated_design() {
    let source = "domain Osc { clock: clk_100, reset: none, period_ps: 10_000 }
        extern module Pll(ref_clk: clock @Osc) -> (out: clock @Sys, rst: reset @Sys) @Osc;
        module Board() -> (leds: u<4>) {
            let pll = Pll();
            reg c: u<4> = 0;
            c.next = c +% 1;
            leds = c;
        }
        #[test(cycles = 4)]
        module t() {
            reg seen: u<4> = 0;
            seen.next = seen +% 1;
            assert Board().leds == seen;
        }";
    let design = lower_test(source).unwrap();
    let [clock, reset] = clock_and_reset(&design, "Sys");
    assert_eq!(design.top().inherited, [clock, reset]);
    assert_eq!(design.top().clock_ports().count(), 1);

    let simulated = design.simulation().unwrap();
    let ports: Vec<Clocking> = simulated.top().clock_ports().collect();
    assert!(ports.contains(&clock) && ports.contains(&reset));
}

#[test]
fn two_instances_that_source_a_clock_are_two_sources_in_a_test() {
    let source = format!(
        "{BOARD}
        #[test(cycles = 8)]
        module t() {{
            let a = Board(true);
            let b = Board(true);
            assert a.leds == b.leds;
        }}"
    );
    let failure = test_error(&source);
    assert_eq!(
        failure.kind,
        ElabErrorKind::MultipleClockSources(ClockClash::Sources("the clock of `Sys`".into()))
    );
    assert_eq!(text(&source, failure.span), "Board(true)");
}

#[test]
fn only_a_test_uses_what_an_instance_sources() {
    let source = format!(
        "{BOARD}
        #[top]
        module Top() -> (same: bool) {{
            let board = Board(true);
            reg seen: u<4> = 0;
            seen.next = seen +% 1;
            same = board.leds == seen;
        }}"
    );
    let failure = lower_source(&source).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::MultipleClockSources(ClockClash::Port("the clock of `Sys`".into()))
    );
}

#[test]
fn a_carried_reset_clashes_with_a_data_port() {
    let source = format!(
        "{BOARD}
        module Shell(x: bool) -> (leds: u<4>, rst: bool) {{
            leds = Board(true).leds;
            rst = x;
        }}
        #[test(cycles = 8)]
        module t() {{
            let shell = Shell(true);
            assert shell.leds == shell.leds;
        }}"
    );
    let failure = test_error(&source);
    assert_eq!(failure.kind, ElabErrorKind::DuplicateName("rst".into()));
    assert_eq!(text(&source, failure.span), "rst");
    let (at, label) = &failure.labels[0];
    assert_eq!(text(&source, *at), "Shell(true)");
    assert_eq!(
        label,
        "the test uses the reset of `Sys` from inside this instance, which reaches it through `Shell` as `rst`"
    );
}

#[test]
fn a_carried_reset_clashes_with_a_pinned_name() {
    let source = format!(
        "{BOARD}
        module Shell(x: bool) -> (leds: u<4>, y: bool) {{
            #[name(\"rst\")]
            let keep = !x;
            leds = Board(true).leds;
            y = keep;
        }}
        #[test(cycles = 8)]
        module t() {{
            let shell = Shell(true);
            assert shell.leds == shell.leds;
        }}"
    );
    let failure = test_error(&source);
    assert_eq!(failure.kind, ElabErrorKind::DuplicateName("rst".into()));
    assert_eq!(text(&source, failure.span), "keep");
    assert_eq!(text(&source, failure.labels[0].0), "Shell(true)");
}

#[test]
fn a_carried_clock_or_extern_reset_clashes_with_a_data_port() {
    // Simulation gives `Shell` an input for the PLL's clock, named `clk`.
    let source = format!(
        "{BOARD}
        module Shell(x: bool) -> (leds: u<4>, clk: bool) {{
            leds = Board(true).leds;
            clk = x;
        }}
        #[test(cycles = 8)]
        module t() {{
            let shell = Shell(true);
            assert shell.clk;
        }}"
    );
    let failure = test_error(&source);
    assert_eq!(failure.kind, ElabErrorKind::DuplicateName("clk".into()));
    assert_eq!(text(&source, failure.span), "clk");
    let (at, label) = &failure.labels[0];
    assert_eq!(text(&source, *at), "Shell(true)");
    assert_eq!(
        label,
        "the test uses the clock of `Sys` from inside this instance, which reaches it through `Shell` as `clk`"
    );

    // And one for the reset the PLL sources, named `rst`.
    let source = "domain Osc { clock: clk_100, reset: none, period_ps: 10_000 }
        extern module Pll(ref_clk: clock @Osc) -> (out: clock @Sys, rst: reset @Sys) @Osc;
        module Board() -> (leds: u<4>) {
            let pll = Pll();
            reg c: u<4> = 0;
            c.next = c +% 1;
            leds = c;
        }
        module Shell(x: bool) -> (leds: u<4>, rst: bool) {
            leds = Board().leds;
            rst = x;
        }
        #[test(cycles = 4)]
        module t() {
            let shell = Shell(true);
            reg seen: u<4> = 0;
            seen.next = seen +% 1;
            assert shell.leds == seen;
        }";
    let failure = test_error(source);
    assert_eq!(failure.kind, ElabErrorKind::DuplicateName("rst".into()));
    assert_eq!(text(source, failure.span), "rst");
}

#[test]
fn a_carried_reset_clashes_with_a_clock_of_another_domain() {
    let source = format!(
        "{BOARD}
        domain Fast {{ clock: rst, period_ps: 5_000 }}
        extern module Gen(ref_clk: clock @Osc) -> (out: clock @Fast) @Osc;
        module Shell() -> (leds: u<4>) {{
            let generator = Gen();
            reg f: bool @Fast = false;
            f.next = !f;
            leds = Board(true).leds;
        }}
        #[test(cycles = 8)]
        module t() {{
            let shell = Shell();
            assert shell.leds == shell.leds;
        }}"
    );
    let failure = test_error(&source);
    assert_eq!(failure.kind, ElabErrorKind::DuplicateName("rst".into()));
    assert_eq!(text(&source, failure.span), "Shell()");
    let (at, label) = &failure.labels[0];
    assert_eq!(text(&source, *at), "Shell");
    assert_eq!(
        label,
        "`Shell` also uses the clock of `Fast`, which is named `rst`, and carries the reset of `Sys` to the test"
    );
}

#[test]
fn a_reset_a_model_drives_inside_an_instance_is_not_supported_yet() {
    let source = "domain Osc { clock: clk_100, reset: none, period_ps: 10_000 }
        module PllModel() -> (rst: reset @Sys) { rst = false; }
        #[sim(PllModel)]
        extern module Pll(ref_clk: clock @Osc) -> (out: clock @Sys, rst: reset @Sys) @Osc;
        module Board() -> (leds: u<4>) {
            let pll = Pll();
            reg c: u<4> = 0;
            c.next = c +% 1;
            leds = c;
        }
        #[test(cycles = 4)]
        module t() {
            let board = Board();
            assert board.leds == board.leds;
        }";
    let failure = test_error(source);
    assert!(matches!(failure.kind, ElabErrorKind::Unsupported(_)));
    assert_eq!(text(source, failure.span), "Board()");
}

#[test]
fn a_loop_through_a_passed_async_reset_is_found() {
    let source = "domain Core { clock: cclk, reset: crst async high, period_ps: 10_000 }
        module Board(raw: bool @Core) -> (leds: u<4>) @Core {
            let sync = std::reset::Synchronizer::<Core, Core>(raw);
            reg c: u<4> = 0;
            c.next = c +% 1;
            leds = c;
        }
        #[test(cycles = 4)]
        module t() {
            reg r: bool @Core = true;
            r.next = false;
            let board = Board(r);
            assert board.leds == board.leds;
        }";
    let failure = test_error(source);
    assert!(matches!(
        failure.kind,
        ElabErrorKind::CombinationalLoop { .. }
    ));
    assert_eq!(text(source, failure.span), "Board(r)");
}
