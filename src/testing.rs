//! Runs test modules: in the simulator with the reset schedule of their
//! settings, and optionally in Verilator on the emitted Verilog.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use crate::bits::Bits;
use crate::diagnostics::Diagnostic;
use crate::elab::TestSettings;
use crate::ir::{Assertion, AssertionKind, Design, DomainId, MissingModel};
use crate::lexer::Symbol;
use crate::sim::{SimError, Simulator, failed, reported};
use crate::source::Span;
use crate::testbench::{Event, level, run, scratch_directory, testbench};
use crate::verilog::emit_files;

/// Why a test failed.
pub enum Failure {
    Diagnostic(Diagnostic),
    /// The Verilator run, with what it printed.
    Verilator(String),
}

/// What a test's run found.
pub struct Tested {
    /// Every failure, none if the test passed.
    pub failures: Vec<Failure>,
    /// Whether the simulator ran the test and wrote its trace.
    pub traced: bool,
}

/// Runs the test `design` with `settings` in the simulator, then, if
/// `verilator`, in Verilator. With `trace`, writes the simulator's trace
/// there: up to the first edge not simulated, or to the edge the run
/// stopped at. Fails only if the trace cannot be written.
pub fn run_test(
    design: &Design,
    settings: TestSettings,
    verilator: bool,
    trace: Option<&Path>,
) -> io::Result<Tested> {
    let design = match design.simulation() {
        Ok(design) => design,
        Err(missing) => {
            return Ok(Tested {
                failures: vec![Failure::Diagnostic(missing_model(&missing))],
                traced: false,
            });
        }
    };
    let design = &design;
    let mut simulator = Simulator::new(design);
    if let Some(path) = trace {
        simulator.vcd(design, path)?;
    }
    let (events, error) = simulate(design, settings, &mut simulator);
    if trace.is_some() {
        if error.is_none()
            && let Some((time, _)) = simulator.next_edge()
        {
            // No edge comes before `time`, so this commits nothing.
            simulator
                .run_for(time - simulator.time())
                .expect("no edge to check");
        }
        simulator.close_vcd()?;
    }

    let mut failures = Vec::new();
    if let Some(error) = error {
        failures.push(Failure::Diagnostic(sim_diagnostic(&error)));
    }
    if failures.is_empty() {
        for (domain, span) in simulator.unreleased() {
            let name = &design.domain(domain).name;
            failures.push(Failure::Diagnostic(not_released(name, span)));
        }
    }
    let covers = simulator.covers();
    if failures.is_empty() {
        for assertion in simulator.unchecked() {
            failures.push(Failure::Diagnostic(never_checked(assertion)));
        }
        for (cover, _) in covers.iter().filter(|(_, hits)| *hits == 0) {
            failures.push(Failure::Diagnostic(never_hit(cover)));
        }
    }
    if verilator && let Err(failure) = run_verilator(design, &events, covers.len()) {
        failures.push(Failure::Verilator(failure));
    }
    Ok(Tested {
        failures,
        traced: trace.is_some(),
    })
}

/// The resets a run asserts at its start, each with the edges of its
/// domain it is still held for.
pub struct Held(Vec<(DomainId, u64)>);

impl Held {
    /// Asserts each of `design`'s resets whose domain has a clock and that
    /// `kept` does not name, to hold it for `cycles` of its domain's edges.
    pub fn assert(
        design: &Design,
        simulator: &mut Simulator,
        cycles: u64,
        kept: impl Fn(&str) -> bool,
    ) -> Self {
        let top = design.top();
        let clocked = top.clocked_domains();
        let mut held = Vec::new();
        // A reset is held for edges of its domain, so only if the domain has a clock.
        for id in top.reset_domains() {
            let name = reset_name(design, id);
            if cycles > 0 && clocked.contains(&id) && !kept(name) {
                drive(design, simulator, id, true);
                held.push((id, cycles));
            }
        }
        Self(held)
    }

    /// Whether every reset is released.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the reset of `domain` is still held.
    pub fn holds(&self, domain: DomainId) -> bool {
        self.0.iter().any(|&(id, _)| id == domain)
    }

    /// Counts the committed edges of `edges` and releases each reset held
    /// for long enough.
    pub fn committed(&mut self, design: &Design, simulator: &mut Simulator, edges: &[DomainId]) {
        for (id, left) in &mut self.0 {
            if edges.contains(id) {
                *left -= 1;
            }
            if *left == 0 {
                drive(design, simulator, *id, false);
            }
        }
        self.0.retain(|(_, left)| *left > 0);
    }
}

/// The name of the reset of `domain`, which has one.
fn reset_name(design: &Design, domain: DomainId) -> &str {
    let reset = design.domain(domain).reset.as_ref();
    reset.expect("the domain has a reset").name.as_str()
}

/// Asserts or releases the reset of `domain`, one of `design`'s resets.
fn drive(design: &Design, simulator: &mut Simulator, domain: DomainId, asserted: bool) {
    let reset = design.domain(domain).reset.as_ref();
    let reset = reset.expect("the domain has a reset");
    simulator
        .set(reset.name.as_str(), Bits::from_bool(level(reset, asserted)))
        .expect("the top module has the reset port of each domain in use");
}

/// Holds each domain's reset for `settings.reset_cycles` of its edges, then
/// runs `settings.cycles` edges of the fastest domain. Returns the edge
/// times it ran, and the error that stopped it, if one did.
fn simulate(
    design: &Design,
    settings: TestSettings,
    simulator: &mut Simulator,
) -> (Vec<Event>, Option<SimError>) {
    let clocked = design.top().clocked_domains();
    let mut held = Held::assert(design, simulator, settings.reset_cycles, |_| false);

    // The smallest period, the first declared on a tie.
    let fastest = clocked
        .iter()
        .copied()
        .min_by_key(|&id| (design.domain(id).period_ps, id.0));
    let mut events = Vec::new();
    let mut ran = 0;
    loop {
        let running = held.is_empty();
        if running && (fastest.is_none() || ran == settings.cycles) {
            return (events, None);
        }
        let (_, edges) = simulator.next_edge().expect("a domain is in use");
        let resets = (0..design.domains.len())
            .map(|id| held.holds(DomainId(id as u32)))
            .collect();
        events.push(Event {
            inputs: Vec::new(),
            resets,
            outputs: Vec::new(),
            edges: edges.clone(),
        });
        if let Err(error) = simulator.step(edges[0]) {
            return (events, Some(error));
        }

        if running && edges.iter().any(|&id| Some(id) == fastest) {
            ran += 1;
        }
        held.committed(design, simulator, &edges);
    }
}

/// Labels each instance site of `instances`, innermost first.
fn with_instances(mut diagnostic: Diagnostic, instances: &[(Option<Symbol>, Span)]) -> Diagnostic {
    for (name, span) in instances.iter().rev() {
        let label = match name {
            Some(name) => format!("in `{name}`, instantiated here"),
            None => "in this instance".to_string(),
        };
        diagnostic.labels.push((*span, label));
    }
    diagnostic
}

/// `MissingSimModel` for an extern instance a simulation can't replace.
pub fn missing_model(missing: &MissingModel) -> Diagnostic {
    let message = format!(
        "`{}` is an extern module without a `#[sim]` model, so it can't be simulated",
        missing.module
    );
    Diagnostic::new("MissingSimModel", message, missing.span)
}

/// The diagnostic for an error that stopped the simulator.
pub fn sim_diagnostic(error: &SimError) -> Diagnostic {
    match error {
        SimError::PoisonObserved { span, .. } => {
            Diagnostic::new("PoisonObserved", error.to_string(), *span)
        }
        SimError::PoisonedAssertion {
            span, instances, ..
        } => with_instances(
            Diagnostic::new("PoisonObserved", error.to_string(), *span),
            instances,
        ),
        SimError::AssertionFailed {
            span, instances, ..
        } => with_instances(
            Diagnostic::new("AssertionFailed", error.to_string(), *span),
            instances,
        ),
        _ => unreachable!("a test drives only reset ports, with their own values"),
    }
}

/// `ResetNotReleased` for the reset of `domain` that the instance at `span`
/// drives, which held its domain at every edge of the run.
pub fn not_released(domain: &Symbol, span: Span) -> Diagnostic {
    let message = format!(
        "this instance drives the reset of `{domain}`, which is never released at an edge of `{domain}`, so nothing in `{domain}` was checked"
    );
    Diagnostic::new("ResetNotReleased", message, span)
}

/// `AssertionNotChecked` for `assertion`, which poison skipped and no edge checked.
pub fn never_checked(assertion: &Assertion) -> Diagnostic {
    let message = reported(
        assertion.kind,
        "was never checked, only skipped for poison",
        assertion.message.as_deref(),
        &assertion.instances,
        "",
    );
    with_instances(
        Diagnostic::new("AssertionNotChecked", message, assertion.span),
        &assertion.instances,
    )
}

/// `CoverNotHit` for `cover`.
pub fn never_hit(cover: &Assertion) -> Diagnostic {
    let message = failed(
        AssertionKind::Cover,
        cover.message.as_deref(),
        &cover.instances,
        "",
    );
    with_instances(
        Diagnostic::new("CoverNotHit", message, cover.span),
        &cover.instances,
    )
}

/// Runs the Verilog of `design` through `events` in Verilator. It fails if
/// an assertion fires, or if fewer than `covers` covers report a hit.
fn run_verilator(design: &Design, events: &[Event], covers: usize) -> Result<(), String> {
    let directory = scratch_directory();
    let files: Vec<(String, String)> = emit_files(design);
    let kept = |failure: String| format!("{failure}files kept in {}", directory.display());

    let output = run(&directory, &files, &testbench(design, events)).map_err(kept)?;
    let hit: HashSet<&str> = output
        .lines()
        .filter(|line| line.starts_with("wire$cover "))
        .collect();
    if hit.len() < covers {
        return Err(kept(format!(
            "{} of {covers} covers were hit in Verilator:\n{output}",
            hit.len()
        )));
    }
    let _ = fs::remove_dir_all(&directory);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::compile::compile_tests;
    use crate::source::SourceId;

    /// The design and settings of `source`'s only test.
    fn test(source: &str) -> (Design, TestSettings) {
        let mut tests = compile_tests(SourceId::new(0), source, Path::new(""), "").unwrap();
        assert_eq!(tests.len(), 1);
        tests.remove(0).result.unwrap()
    }

    /// The codes of the failures of `source`'s only test, in the simulator alone.
    fn failures(source: &str) -> Vec<&'static str> {
        let (design, settings) = test(source);
        run_test(&design, settings, false, None)
            .unwrap()
            .failures
            .into_iter()
            .map(|failure| match failure {
                Failure::Diagnostic(diagnostic) => diagnostic.code,
                Failure::Verilator(_) => unreachable!("Verilator does not run"),
            })
            .collect()
    }

    /// Each edge time's domains and the domains held in reset then, by name.
    fn schedule(source: &str) -> Vec<(Vec<String>, Vec<String>)> {
        let (design, settings) = test(source);
        let mut simulator = Simulator::new(&design);
        let (events, error) = simulate(&design, settings, &mut simulator);
        assert!(error.is_none());
        let names = |ids: Vec<DomainId>| -> Vec<String> {
            ids.iter()
                .map(|&id| design.domain(id).name.to_string())
                .collect()
        };
        events
            .into_iter()
            .map(|event| {
                let held = (0..event.resets.len())
                    .filter(|&id| event.resets[id])
                    .map(|id| DomainId(id as u32))
                    .collect();
                (names(event.edges), names(held))
            })
            .collect()
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn reset_comes_first_then_the_cycles() {
        let source = "#[test(cycles = 3, reset_cycles = 2)]
            module t() { reg n: u<4> = 5; n.next = n +% 1; assert n < 8; }";
        let sys = names(&["Sys"]);
        assert_eq!(
            schedule(source),
            [
                (sys.clone(), sys.clone()),
                (sys.clone(), sys.clone()),
                (sys.clone(), vec![]),
                (sys.clone(), vec![]),
                (sys.clone(), vec![]),
            ]
        );
        assert!(failures(source).is_empty());
    }

    #[test]
    fn each_reset_counts_its_own_edges_and_the_fastest_domain_runs() {
        let source = "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5000 }
            #[test(cycles = 2, reset_cycles = 2)]
            module t() {
                reg a: u<4> @Fast = 0;
                a.next = a +% 1;
                reg b: u<4> = 0;
                b.next = b +% 1;
            }";
        let both = names(&["Sys", "Fast"]);
        assert_eq!(
            schedule(source),
            [
                (both.clone(), both.clone()),
                (names(&["Fast"]), both.clone()),
                (both.clone(), names(&["Sys"])),
                (names(&["Fast"]), vec![]),
                (both.clone(), vec![]),
            ]
        );
    }

    #[test]
    fn a_test_without_domains_runs_no_edges() {
        let source = "#[test(cycles = 3)] module t() { assert 1 < 2; }";
        assert!(schedule(source).is_empty());
        assert!(failures(source).is_empty());
    }

    #[test]
    fn a_reset_of_zero_cycles_is_never_asserted() {
        let source = "#[test(cycles = 2, reset_cycles = 0)]
            module t() { reg n: u<4> = 5; n.next = n +% 1; }";
        let sys = names(&["Sys"]);
        assert_eq!(schedule(source), [(sys.clone(), vec![]), (sys, vec![])]);
    }

    #[test]
    fn a_failed_assertion_fails_the_test() {
        let source = "#[test(cycles = 10)]
            module t() { reg n: u<4> = 0; n.next = n +% 1; assert n < 5; cover n == 9; }";
        assert_eq!(failures(source), ["AssertionFailed"]);
    }

    #[test]
    fn a_cover_never_hit_fails_the_test() {
        let source = "module Count(en: bool) -> (n: u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                n = c;
                cover c == 3, \"reaches 3\";
            }
            #[test(cycles = 3)]
            module t() {
                let count = Count(en: true);
                cover count.n == 2;
                cover count.n == 1;
            }";
        assert_eq!(failures(source), ["CoverNotHit"]);
        let (design, settings) = test(source);
        let Failure::Diagnostic(diagnostic) =
            &run_test(&design, settings, false, None).unwrap().failures[0]
        else {
            panic!("the simulator reports it");
        };
        assert_eq!(
            diagnostic.message,
            "`cover` was never hit, in `count`: reaches 3"
        );
        assert_eq!(diagnostic.labels.len(), 1);
    }

    #[test]
    fn a_message_names_an_unnamed_instance_as_the_verilog_does() {
        let source = "module Count(en: bool) -> (n: u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                n = c;
                cover c == 9, \"reaches 9\";
            }
            #[test(cycles = 3)]
            module t() {
                cover Count(en: true) == 2;
            }";
        let (design, settings) = test(source);
        let Failure::Diagnostic(diagnostic) =
            &run_test(&design, settings, false, None).unwrap().failures[0]
        else {
            panic!("the simulator reports it");
        };
        assert_eq!(
            diagnostic.message,
            "`cover` was never hit, in `Count_0`: reaches 9"
        );
    }

    #[test]
    fn observed_poison_fails_the_test() {
        let source = "#[test(cycles = 2)]
            module t() {
                reg r: bool;
                r.next = r;
                mem m: [u<4>; 2] = [1, 2];
                comb { if r { m.write(0, 3); } }
            }";
        assert_eq!(failures(source), ["PoisonObserved"]);
    }

    #[test]
    fn a_poisoned_assertion_fails_the_test() {
        // `r` holds poison for the whole run.
        let source = "module Check(x: bool) { assert x, \"x holds\"; }
            #[test(cycles = 3)]
            module t() {
                reg r: bool;
                r.next = r;
                let check = Check(x: r);
            }";
        assert_eq!(failures(source), ["PoisonObserved"]);
        let (design, settings) = test(source);
        let Failure::Diagnostic(diagnostic) =
            &run_test(&design, settings, false, None).unwrap().failures[0]
        else {
            panic!("the simulator reports it");
        };
        assert_eq!(
            diagnostic.message,
            "the condition of this `assert` is poison at 10000 ps, in cycle 1 of `Sys`, in `check`: x holds"
        );
        let span = diagnostic.span;
        assert_eq!(&source[span.start as usize..span.end as usize], "x");
        assert_eq!(diagnostic.labels.len(), 1);

        let assumed = "#[test(cycles = 3)]
            module t() { reg r: bool; r.next = r; assume r; }";
        assert_eq!(failures(assumed), ["PoisonObserved"]);

        // `r` decides whether it runs, and its condition does not hold.
        let enclosed = "#[test(cycles = 3)]
            module t() {
                reg r: bool;
                r.next = r;
                reg n: u<4> = 0;
                comb { n.next = n; if r { assert n == 1; } }
            }";
        assert_eq!(failures(enclosed), ["PoisonObserved"]);

        // `past` is poison at the first edge after reset.
        let unguarded = "#[test(cycles = 3)]
            module t() { reg n: u<4> = 0; n.next = n +% 1; assert n == past(n) +% 1; }";
        assert_eq!(failures(unguarded), ["PoisonObserved"]);
        let guarded = "#[test(cycles = 3)]
            module t() {
                reg n: u<4> = 0;
                n.next = n +% 1;
                assert !elapsed() || n == past(n) +% 1;
            }";
        assert!(failures(guarded).is_empty());
    }

    #[test]
    fn a_pipeline_assertion_needs_a_reset_as_long_as_its_stage_is_deep() {
        // The assertion reads a register of stage 2, which two edges load.
        let source = |attribute: &str| {
            format!(
                "pipeline p(a: u<8>) -> u<8> latency 2 {{
                    let b = a +% 1;
                  stage;
                    let c = b +% 1;
                  stage;
                    assert c != 0;
                    c
                }}
                #[test({attribute})]
                module t() {{
                    let a: u<8> = 3;
                    let y = p(a);
                }}"
            )
        };
        assert_eq!(failures(&source("cycles = 4")), ["PoisonObserved"]);
        assert!(failures(&source("cycles = 4, reset_cycles = 2")).is_empty());

        // The caller checks the result once the pipeline has filled.
        let outside = "pipeline p(a: u<8>) -> u<8> latency 2 { stage; stage; a +% 2 }
            #[test(cycles = 4, reset_cycles = 0)]
            module t() {
                let a: u<8> = 3;
                let y = p(a);
                assert !elapsed::<2>() || y == 5;
            }";
        assert!(failures(outside).is_empty());
    }

    #[test]
    fn an_assertion_only_skipped_for_poison_fails_the_test() {
        // `r` holds poison for the whole run, so the assertion never runs.
        let source = "module Check(r: bool, n: u<4>) -> (y: u<4>) {
                y = if r { assert n == 0, \"n holds\"; 1 } else { 2 };
            }
            #[test(cycles = 3)]
            module t() {
                reg r: bool;
                r.next = r;
                reg n: u<4> = 0;
                n.next = n;
                let check = Check(r: r, n: n);
            }";
        assert_eq!(failures(source), ["AssertionNotChecked"]);
        let (design, settings) = test(source);
        let Failure::Diagnostic(diagnostic) =
            &run_test(&design, settings, false, None).unwrap().failures[0]
        else {
            panic!("the simulator reports it");
        };
        assert_eq!(
            diagnostic.message,
            "`assert` was never checked, only skipped for poison, in `check`: n holds"
        );
        let span = diagnostic.span;
        assert_eq!(&source[span.start as usize..span.end as usize], "n == 0");
        assert_eq!(diagnostic.labels.len(), 1);

        let statement = "#[test(cycles = 3)]
            module t() {
                reg r: bool;
                r.next = r;
                reg n: u<4> = 0;
                comb { n.next = n; if r { assume n == 0; } }
            }";
        assert_eq!(failures(statement), ["AssertionNotChecked"]);
    }

    #[test]
    fn an_assertion_checked_once_or_never_run_passes() {
        // `r` is poison at the first edge only, so the assertion is skipped
        // there and checked from then on.
        let warming = "#[test(cycles = 3, reset_cycles = 0)]
            module t() {
                reg r: bool;
                r.next = true;
                reg n: u<4> = 0;
                n.next = n;
                reg q: u<4> = 0;
                q.next = if r { assert n == 0; 1 } else { 2 };
            }";
        assert!(failures(warming).is_empty());

        // Its condition is poison, but a defined condition keeps it from running.
        let untaken = "#[test(cycles = 3)]
            module t() {
                reg r: bool;
                r.next = r;
                reg n: u<4> = 0;
                comb { n.next = n; if n == 1 { assert r; } }
            }";
        assert!(failures(untaken).is_empty());

        // A cover that poison skips is `CoverNotHit` alone.
        let cover = "#[test(cycles = 3)]
            module t() { reg r: bool; r.next = r; cover r; }";
        assert_eq!(failures(cover), ["CoverNotHit"]);
    }

    #[test]
    fn a_driven_reset_must_be_released_at_an_edge() {
        let held = "module Hold() -> (r: reset @Sys) { r = true; }
            #[test(cycles = 3)]
            module t() {
                let hold = Hold();
                reg n: u<4> = 0;
                n.next = n +% 1;
                assert n == 0;
            }";
        assert_eq!(failures(held), ["ResetNotReleased"]);
        let (design, settings) = test(held);
        let Failure::Diagnostic(diagnostic) =
            &run_test(&design, settings, false, None).unwrap().failures[0]
        else {
            panic!("the simulator reports it");
        };
        assert_eq!(
            diagnostic.message,
            "this instance drives the reset of `Sys`, which is never released at an edge of `Sys`, so nothing in `Sys` was checked"
        );
        let span = diagnostic.span;
        assert_eq!(&held[span.start as usize..span.end as usize], "Hold()");

        // Released at the third edge, where `n` is checked and fails.
        let released = "module Hold() -> (r: reset @Sys) {
                #[reset(false)]
                reg k: u<2> = 0;
                k.next = if k == 2 { 2 } else { k +% 1 };
                r = k != 2;
            }
            #[test(cycles = 4)]
            module t() {
                let hold = Hold();
                reg n: u<4> = 0;
                n.next = n +% 1;
                assert n == 0;
            }";
        assert_eq!(failures(released), ["AssertionFailed"]);
    }

    /// A board whose PLL locks `LOCK` edges of `Osc` after power-on and
    /// sources `Sys`, which a synchronizer releases from reset after that.
    /// Its LEDs count the edges of `Sys` at which the button is held.
    fn board(lock: u32) -> String {
        format!(
            "domain Osc {{ clock: clk_100, reset: none, period_ps: 7_000 }}
            module PllModel() -> (lock: bool) @Osc {{
                reg n: u<4> = 0;
                n.next = if n == {lock} {{ n }} else {{ n +% 1 }};
                lock = n == {lock};
            }}
            #[sim(PllModel)]
            extern module Pll(ref_clk: clock @Osc) -> (out: clock @Sys, lock: bool) @Osc;
            module Board(rst_n: bool @Osc, button: bool) -> (leds: u<8>) {{
                let pll = Pll();
                let sync = std::reset::Synchronizer::<Sys>(!rst_n || !pll.lock);
                reg c: u<8> = 0;
                c.next = if button {{ c +% 1 }} else {{ c }};
                leds = c;
            }}"
        )
    }

    /// A test of `board(lock)` that holds the button and expects the LEDs
    /// to count from `first` at the first edge after reset.
    fn board_test(lock: u32, cycles: u32, first: u32) -> String {
        format!(
            "{}
            #[test(cycles = {cycles})]
            module t() {{
                let button: bool = std::test::stimuli([true]);
                let rst_n: bool @Osc = std::test::stimuli([true]);
                let board = Board(rst_n, button);
                reg seen: u<8> = {first};
                seen.next = seen +% 1;
                assert board.leds == seen, \"the LEDs count\";
            }}",
            board(lock)
        )
    }

    #[test]
    fn a_test_waits_for_the_reset_its_instance_drives() {
        assert!(failures(&board_test(9, 40, 0)).is_empty());
        assert_eq!(failures(&board_test(9, 40, 1)), ["AssertionFailed"]);

        // The run ends before the PLL locks, so nothing in `Sys` is checked.
        let short = board_test(9, 5, 1);
        let (design, settings) = test(&short);
        let failures = run_test(&design, settings, false, None).unwrap().failures;
        assert_eq!(failures.len(), 1);
        let Failure::Diagnostic(diagnostic) = &failures[0] else {
            panic!("the simulator reports it");
        };
        assert_eq!(diagnostic.code, "ResetNotReleased");
        let span = diagnostic.span;
        assert_eq!(
            &short[span.start as usize..span.end as usize],
            "std::reset::Synchronizer::<Sys>(!rst_n || !pll.lock)"
        );
    }

    #[test]
    fn the_filter_picks_tests_by_name() {
        let source = "#[test(cycles = 1)] module alpha() {}
            #[test(cycles = 1)] module beta() {}
            #[test(cycles = 1)] module alphabet() {}
            module Top() -> (y: bool) { y = true; }";
        let tests = compile_tests(SourceId::new(0), source, Path::new(""), "alpha").unwrap();
        let names: Vec<&str> = tests.iter().map(|test| test.name.as_str()).collect();
        assert_eq!(names, ["alpha", "alphabet"]);
    }

    /// The trace of `source`'s only test, and whether `run_test` wrote it.
    fn trace(source: &str, name: &str) -> (String, bool) {
        let directory =
            std::env::temp_dir().join(format!("wire-testing-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("t.vcd");
        let (design, settings) = test(source);
        let tested = run_test(&design, settings, false, Some(&path)).unwrap();
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_dir_all(&directory);
        (text, tested.traced)
    }

    #[test]
    fn a_failing_test_traces_up_to_the_edge_it_stops_at() {
        let source = "#[test(cycles = 10)]
            module t() { reg n: u<4> = 0; n.next = n +% 1; assert n < 5; }";
        assert_eq!(failures(source), ["AssertionFailed"]);
        let (text, traced) = trace(source, "failing");
        assert!(traced);
        // The edge at 60000 ps checks `n == 5`, which the trace shows last.
        assert!(text.ends_with("#55000\n0!\n#60000\n"), "{text}");
        let last = text.rfind("#50000").unwrap();
        assert!(text[last..].contains("b0101 "), "{text}");
    }

    #[test]
    fn a_passing_test_traces_up_to_the_first_edge_it_does_not_simulate() {
        let source = "#[test(cycles = 3)]
            module t() { reg n: u<4> = 0; n.next = n +% 1; assert n < 5; }";
        let (text, traced) = trace(source, "passing");
        assert!(traced);
        assert!(text.ends_with("#35000\n0!\n#40000\n"), "{text}");

        let unclocked = "#[test(cycles = 3)] module t() { let a: u<4> = 3; let b = a +% 1; }";
        let (text, traced) = trace(unclocked, "unclocked");
        assert!(traced);
        assert!(
            text.ends_with("#0\n$dumpvars\nb0011 !\nb0100 \"\n$end\n"),
            "{text}"
        );
    }

    #[test]
    fn a_test_without_a_simulation_model_has_no_trace() {
        let source = "extern module Pad(a: bool) -> (y: bool);
            #[test(cycles = 3)]
            module t() { let pad = Pad(a: true); assert pad.y; }";
        assert_eq!(failures(source), ["MissingSimModel"]);
        let (text, traced) = trace(source, "model");
        assert!(!traced);
        assert!(text.is_empty());
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn verilator_agrees_on_passing_and_failing_tests() {
        let passing = "domain Fast { clock: fclk, reset: frst sync low, period_ps: 3000 }
            module Count(en: bool) -> (n: u<4>) {
                reg c: u<4> = 0;
                c.next = if en { c +% 1 } else { c };
                n = c;
                cover c == 3, \"reaches 3 %d\";
                assert c != 15, \"say \\\"no\\\" to `15`\";
            }
            #[test(cycles = 30, reset_cycles = 2)]
            module t() {
                let slow = Count(en: true);
                reg f: u<4> @Fast = 0;
                f.next = f +% 1;
                comb {
                    if f > 2 {
                        cover f == 4;
                        assert f > 1;
                    }
                }
                cover slow.n == 2;
            }";
        let (design, settings) = test(passing);
        let failures = run_test(&design, settings, true, None).unwrap().failures;
        let text: Vec<String> = failures
            .iter()
            .map(|failure| match failure {
                Failure::Diagnostic(diagnostic) => diagnostic.message.clone(),
                Failure::Verilator(output) => output.clone(),
            })
            .collect();
        assert!(failures.is_empty(), "{text:#?}");

        let failing = "#[test(cycles = 9)]
            module t() { reg n: u<4> = 0; n.next = n +% 1; assert n < 6, \"stays small\"; }";
        let (design, settings) = test(failing);
        let failures = run_test(&design, settings, true, None).unwrap().failures;
        assert_eq!(failures.len(), 2);
        let Failure::Verilator(output) = &failures[1] else {
            panic!("Verilator fails too");
        };
        assert!(output.contains("stays small"), "{output}");

        let uncovered = "#[test(cycles = 3)]
            module t() { reg n: u<4> = 0; n.next = n +% 1; cover n == 7; }";
        let (design, settings) = test(uncovered);
        let failures = run_test(&design, settings, true, None).unwrap().failures;
        let Failure::Verilator(output) = &failures[1] else {
            panic!("Verilator misses the cover too");
        };
        assert!(output.contains("0 of 1 covers"), "{output}");
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn verilator_agrees_on_a_test_of_a_board() {
        let messages = |failures: &[Failure]| -> Vec<String> {
            failures
                .iter()
                .map(|failure| match failure {
                    Failure::Diagnostic(diagnostic) => diagnostic.message.clone(),
                    Failure::Verilator(output) => output.clone(),
                })
                .collect()
        };
        let (design, settings) = test(&board_test(9, 40, 0));
        let failures = run_test(&design, settings, true, None).unwrap().failures;
        assert!(failures.is_empty(), "{:#?}", messages(&failures));

        let (design, settings) = test(&board_test(9, 40, 1));
        let failures = run_test(&design, settings, true, None).unwrap().failures;
        assert_eq!(failures.len(), 2, "{:#?}", messages(&failures));
        let Failure::Verilator(output) = &failures[1] else {
            panic!("Verilator fails too");
        };
        assert!(output.contains("the LEDs count"), "{output}");

        // The reset passes up through `Shell` too, async and active low.
        let nested = "domain Osc { clock: clk_100, reset: none, period_ps: 7_000 }
            domain Core { clock: cclk, reset: crst_n async low, period_ps: 10_000 }
            module PllModel() -> (lock: bool) @Osc {
                reg n: u<3> = 0;
                n.next = if n == 7 { n } else { n +% 1 };
                lock = n == 7;
            }
            #[sim(PllModel)]
            extern module Pll(ref_clk: clock @Osc) -> (out: clock @Core, lock: bool) @Osc;
            module Board(lock: bool @Osc) -> (leds: u<4>) @Core {
                let sync = std::reset::Synchronizer::<Core>(!lock);
                reg c: u<4> = 0;
                c.next = c +% 1;
                leds = c;
            }
            module Shell() -> (leds: u<4>) @Core {
                let pll = Pll();
                leds = Board(pll.lock).leds;
            }
            #[test(cycles = 30)]
            module t() {
                let shell = Shell();
                reg seen: u<4> @Core = 0;
                seen.next = seen +% 1;
                assert shell.leds == seen;
                cover seen == 9;
            }";
        let (design, settings) = test(nested);
        let failures = run_test(&design, settings, true, None).unwrap().failures;
        assert!(failures.is_empty(), "{:#?}", messages(&failures));
    }
}
