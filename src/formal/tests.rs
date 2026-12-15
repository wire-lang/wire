use std::fs;

use super::*;
use crate::bits::Bits;
use crate::compile::compile;
use crate::sim::AssertionPoison::{Condition, Enclosing};
use crate::sim::Simulator;
use crate::source::SourceId;
use crate::testbench::random::random_design;
use crate::testbench::scratch_directory;
use crate::testbench::tests::Rng;
use eval::Data;
use system::Term;

/// `source` compiled, with its extern modules replaced.
fn design(source: &str) -> Design {
    compile(SourceId::new(0), source)
        .expect("source compiles")
        .simulation()
        .expect("every extern module has a model")
}

/// The flattened top module of `design`, which uses one domain, and its model.
fn built(design: &Design) -> (Module, Model) {
    let (module, _) = design.flatten();
    let [(domain, _)] = used_domains(&module)[..] else {
        panic!("the design uses one domain");
    };
    let model = model::build(design, &module, domain);
    (module, model)
}

/// The position of the input or state `term` among the model's inputs or states.
fn position(model: &Model, term: TermId) -> usize {
    match model.system.terms[term.0 as usize] {
        Term::Input(index) | Term::State(index) => index,
        ref term => panic!("{term:?} is neither an input nor a state"),
    }
}

/// A run in which the reset is asserted at each step where `resets` holds 1.
fn with_resets(model: &Model, resets: &[u64]) -> Witness {
    let mut witness = Witness::default();
    let reset = position(model, model.reset.expect("the domain has a reset"));
    for (step, &level) in resets.iter().enumerate() {
        witness.set_input(step, reset, Data::Bits(Bits::from_u64(level, 1)));
    }
    witness
}

/// The steps of `witness` at which `term` holds.
fn holding(model: &Model, witness: &Witness, term: TermId) -> Vec<usize> {
    let mut replay = Replay::start(&model.system, witness);
    let mut steps = Vec::new();
    loop {
        if replay.holds(term) {
            steps.push(replay.step());
        }
        if replay.step() + 1 == witness.steps() {
            return steps;
        }
        replay.advance();
    }
}

/// The steps of `witness` at which a constraint is broken.
fn broken(model: &Model, witness: &Witness) -> Vec<usize> {
    let mut replay = Replay::start(&model.system, witness);
    let mut steps = Vec::new();
    loop {
        let constraints = &model.system.constraints;
        if !constraints.iter().all(|&term| replay.holds(term)) {
            steps.push(replay.step());
        }
        if replay.step() + 1 == witness.steps() {
            return steps;
        }
        replay.advance();
    }
}

/// The value state of the register named `name`.
fn register(module: &Module, model: &Model, name: &str) -> TermId {
    let node = module
        .nodes
        .iter()
        .position(|node| {
            matches!(node.kind, NodeKind::Reg { .. })
                && node
                    .name
                    .as_ref()
                    .is_some_and(|named| named.as_str() == name)
        })
        .expect("the register exists");
    model.values[node].expect("a register has a value")
}

#[test]
fn an_assert_fails_where_its_condition_is_false_outside_reset() {
    let design = design(
        "module T() -> (y: u<4>) {
            reg n: u<4> = 0;
            n.next = n +% 1;
            y = n;
            assert n < 3;
        }",
    );
    let (_, model) = built(&design);
    let [
        (Failure::Poisoned(0, Enclosing), enclosing),
        (Failure::Poisoned(0, Condition), poisoned),
        (Failure::Assert(0), fails),
    ] = model.failures[..]
    else {
        panic!("one assert");
    };
    let released = with_resets(&model, &[1, 0, 0, 0, 0, 0]);
    assert_eq!(holding(&model, &released, fails), [4, 5]);
    assert_eq!(holding(&model, &released, poisoned), [] as [usize; 0]);
    assert_eq!(holding(&model, &released, enclosing), [] as [usize; 0]);
    let again = with_resets(&model, &[1, 0, 0, 0, 1, 0]);
    assert_eq!(holding(&model, &again, fails), [] as [usize; 0]);
}

#[test]
fn a_poisoned_condition_is_observed_at_an_assert_and_hits_no_cover() {
    // `r` holds poison, whatever value the model chooses for it.
    let design = design(
        "module T() -> (y: bool) {
            reg r: bool;
            r.next = r;
            y = r;
            assert r;
            assume r;
            cover r;
        }",
    );
    let (module, model) = built(&design);
    let [
        (Failure::Poisoned(0, Enclosing), _),
        (Failure::Poisoned(0, Condition), poisoned),
        (Failure::Assert(0), fails),
        (Failure::Poisoned(1, Enclosing), _),
        (Failure::Poisoned(1, Condition), assumed),
    ] = model.failures[..]
    else {
        panic!("one assert and one assume: {:?}", model.failures);
    };
    let [(2, hit)] = model.covers[..] else {
        panic!("one cover");
    };
    let state = position(&model, register(&module, &model, "r"));
    let none: Vec<usize> = Vec::new();
    for chosen in [0, 1] {
        let mut witness = with_resets(&model, &[1, 0, 0]);
        witness.set_state(0, state, Data::Bits(Bits::from_u64(chosen, 1)));
        assert_eq!(holding(&model, &witness, poisoned), [1, 2], "r = {chosen}");
        assert_eq!(holding(&model, &witness, assumed), [1, 2], "r = {chosen}");
        assert_eq!(holding(&model, &witness, fails), none, "r = {chosen}");
        assert_eq!(holding(&model, &witness, hit), none, "r = {chosen}");
        assert_eq!(broken(&model, &witness), none, "r = {chosen}");
    }
}

#[test]
fn an_assert_under_a_poisoned_condition_is_observed_unless_it_holds() {
    // `r` holds poison and `k` is a defined `false`. `n` is 2 at step 3.
    let design = design(
        "module T() -> (y: u<2>) {
            reg r: bool;
            r.next = r;
            reg k: bool = false;
            k.next = k;
            reg n: u<2> = 0;
            n.next = n +% 1;
            y = n;
            comb {
                if r {
                    assert n != 2;
                    if k {
                        assert n != 2;
                    }
                }
            }
        }",
    );
    let (module, model) = built(&design);
    let [
        (Failure::Poisoned(0, Enclosing), enclosing),
        (Failure::Poisoned(0, Condition), poisoned),
        (Failure::Assert(0), fails),
        (Failure::Poisoned(1, Enclosing), stopped),
        (Failure::Poisoned(1, Condition), _),
        (Failure::Assert(1), _),
    ] = model.failures[..]
    else {
        panic!("two asserts: {:?}", model.failures);
    };
    let state = position(&model, register(&module, &model, "r"));
    let none: Vec<usize> = Vec::new();
    for chosen in [0, 1] {
        let mut witness = with_resets(&model, &[1, 0, 0, 0, 0]);
        witness.set_state(0, state, Data::Bits(Bits::from_u64(chosen, 1)));
        assert_eq!(holding(&model, &witness, enclosing), [3], "r = {chosen}");
        assert_eq!(holding(&model, &witness, poisoned), none, "r = {chosen}");
        assert_eq!(holding(&model, &witness, fails), none, "r = {chosen}");
        assert_eq!(holding(&model, &witness, stopped), none, "r = {chosen}");
    }
}

#[test]
fn assumptions_constrain_only_defined_conditions() {
    let design = design(
        "module T(a: u<4>) -> (y: u<4>) {
            reg r: u<4>;
            r.next = r;
            y = r;
            assume a != 3;
            assume r != 5;
        }",
    );
    let (module, model) = built(&design);
    let input = position(&model, model.ports[0]);
    let state = position(&model, register(&module, &model, "r"));
    let mut witness = with_resets(&model, &[1, 0, 0, 0]);
    witness.set_state(0, state, Data::Bits(Bits::from_u64(5, 4)));
    for (step, value) in [3, 1, 3, 2].into_iter().enumerate() {
        witness.set_input(step, input, Data::Bits(Bits::from_u64(value, 4)));
    }
    assert_eq!(broken(&model, &witness), [2]);
}

#[test]
fn a_poisoned_condition_fails_only_at_a_write_port() {
    let design = design(
        "module T() -> (y: u<4>) {
            reg r: bool;
            r.next = r;
            reg n: u<4> = 0;
            mem m: [u<4>; 2] = [1, 2];
            comb { n.next = n; if r { n.next = 1; m.write(0, 3); } }
            y = n;
        }",
    );
    let (_, model) = built(&design);
    let [
        (Failure::WriteEnable { .. }, enable),
        (Failure::WriteAddress { .. }, address),
    ] = model.failures[..]
    else {
        panic!("one write port: {:?}", model.failures);
    };
    let witness = with_resets(&model, &[1, 0, 0]);
    assert_eq!(holding(&model, &witness, enable), [1, 2]);
    assert_eq!(holding(&model, &witness, address), [] as [usize; 0]);
}

#[test]
fn a_poisoned_read_address_fails_only_where_a_write_uses_it() {
    // `r` holds poison, so both reads of `m` are poison.
    let design = design(
        "module T(we: bool) -> (y: u<2>) {
            reg r: u<2>;
            r.next = r;
            #[read(async)]
            mem m: [u<2>; 4] = [1, 2, 3, 0];
            mem n: [u<2>; 4] = [1, 2, 3, 0];
            comb { if we { n.write(m.read(r), 1); } }
            y = m.read(r);
        }",
    );
    let (_, model) = built(&design);
    let [
        (Failure::WriteEnable { .. }, enable),
        (Failure::WriteAddress { .. }, address),
    ] = model.failures[..]
    else {
        panic!("one write port: {:?}", model.failures);
    };

    let input = position(&model, model.ports[0]);
    let mut witness = with_resets(&model, &[1, 0, 0, 0]);
    for (step, value) in [1, 0, 1, 0].into_iter().enumerate() {
        witness.set_input(step, input, Data::Bits(Bits::from_u64(value, 1)));
    }
    let none: Vec<usize> = Vec::new();
    assert_eq!(holding(&model, &witness, enable), none);
    assert_eq!(holding(&model, &witness, address), [2]);
}

#[test]
fn the_reset_is_held_for_its_cycles() {
    let design = design(
        "#[formal(reset_cycles = 2)]
        module T() -> (y: bool) {
            reg r: bool = false;
            r.next = !r;
            y = r;
        }",
    );
    let (_, model) = built(&design);
    let none: Vec<usize> = Vec::new();
    for (resets, steps) in [
        (vec![1, 1, 0, 0], none.clone()),
        (vec![1, 1, 1, 1, 0], none.clone()),
        (vec![1, 1, 0, 1, 1, 0], none.clone()),
        (vec![1, 0, 0], vec![1]),
        (vec![0, 1], vec![0]),
        (vec![1, 1, 0, 1, 0], vec![4]),
    ] {
        let witness = with_resets(&model, &resets);
        assert_eq!(broken(&model, &witness), steps, "{resets:?}");
    }
}

/// `check` on `source`, `depth` cycles past the reset, writing its files
/// to a scratch directory. Returns the report's lines, each diagnostic as
/// its kind and message, whether it passed, and the trace's path.
fn formal(source: &str, depth: u64, vcd: bool) -> (Vec<String>, bool, std::path::PathBuf) {
    let directory = scratch_directory();
    let btor2 = directory.join("formal.btor2");
    let trace = directory.join("formal.vcd");
    let settings = Settings {
        depth,
        btor2: &btor2,
        vcd: vcd.then_some(trace.as_path()),
    };
    let design = compile(SourceId::new(0), source).expect("source compiles");
    let report = check(&design, &settings).unwrap_or_else(|error| panic!("{}", error.message));
    let lines = report
        .lines
        .iter()
        .map(|line| match line {
            Line::Text(text) | Line::At(_, text) => text.clone(),
            Line::Diagnostic(diagnostic) => format!("{}: {}", diagnostic.code, diagnostic.message),
            Line::Result {
                passed: true,
                summary,
            } => format!("formal result: ok. {summary}"),
            Line::Result {
                passed: false,
                summary,
            } => format!("formal result: FAILED. {summary}"),
        })
        .collect();
    (lines, report.passed, trace)
}

#[test]
fn a_design_without_a_domain_has_nothing_to_check() {
    let source = "module T(a: u<4>) -> (y: u<4>) { y = a; }";
    let (lines, passed, _) = formal(source, 4, false);
    assert_eq!(lines, ["formal result: ok. nothing to check"]);
    assert!(passed);
}

#[test]
fn a_design_with_two_domains_is_rejected() {
    let source = "domain Fast { clock: fclk, period_ps: 3000 }
        module T() -> (y: bool) {
            reg a: bool = false;
            a.next = !a;
            reg b: bool @Fast = false;
            b.next = !b;
            y = a;
        }";
    let design = compile(SourceId::new(0), source).expect("source compiles");
    let directory = scratch_directory();
    let btor2 = directory.join("formal.btor2");
    let settings = Settings {
        depth: 4,
        btor2: &btor2,
        vcd: None,
    };
    let Err(error) = check(&design, &settings) else {
        panic!("two domains are rejected");
    };
    assert_eq!(error.code, "FormalMultipleDomains");
    assert_eq!(
        error.message,
        "`wire formal` checks a design with one domain, but this one uses `Sys` and `Fast`"
    );
    let text = |span: Span| &source[span.start as usize..span.end as usize];
    assert_eq!(text(error.span), "reg b: bool @Fast = false;");
    let [(label, note)] = &error.labels[..] else {
        panic!("one label");
    };
    assert_eq!(text(*label), "reg a: bool = false;");
    assert_eq!(note, "`Sys` is used here");
    assert!(!btor2.exists());
}

#[test]
fn a_memory_read_in_another_domain_uses_two_domains() {
    let source = "domain Rd { clock: rclk, period_ps: 3000 }
        #[crossing]
        module T(we: bool, wd: bool, ra: u<1> @Rd) -> (y: bool @Rd) {
            mem m: [bool; 2];
            comb { if we { m.write(0, wd); } }
            y = m.read(ra);
        }";
    let design = compile(SourceId::new(0), source).expect("source compiles");
    let directory = scratch_directory();
    let btor2 = directory.join("formal.btor2");
    let settings = Settings {
        depth: 4,
        btor2: &btor2,
        vcd: None,
    };
    let Err(error) = check(&design, &settings) else {
        panic!("two domains are rejected");
    };
    assert_eq!(error.code, "FormalMultipleDomains");
    let text = |span: Span| &source[span.start as usize..span.end as usize];
    assert_eq!(text(error.span), "m.read(ra)");
}

/// A PLL without a model: it takes `Sys`'s clock and sources `Pix`'s.
const PLL: &str = "domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }
    extern module Pll(clk_in: clock @Sys) -> (clk_out: clock @Pix, rst_out: reset @Pix);";

#[test]
fn a_clock_that_only_feeds_an_extern_module_is_not_a_domain_in_use() {
    let source = format!(
        "{PLL}
        module T() -> (count: u<4> @Pix) {{
            let pll = Pll();
            reg c: u<4> @Pix = 0;
            c.next = c +% 1;
            count = c;
            assert c < 3;
        }}"
    );
    let design = design(&source);
    let (module, _) = design.flatten();
    assert_eq!(module.clocked_domains().len(), 2);
    let domains: Vec<DomainId> = used_domains(&module)
        .iter()
        .map(|&(domain, _)| domain)
        .collect();
    let pix = design
        .domains
        .iter()
        .position(|domain| domain.name.as_str() == "Pix")
        .expect("`Pix` is declared");
    assert_eq!(domains, [DomainId(pix as u32)]);

    let source = format!("{PLL} module T() -> (y: bool) {{ let pll = Pll(); y = true; }}");
    let (lines, passed, _) = formal(&source, 4, false);
    assert_eq!(lines, ["formal result: ok. nothing to check"]);
    assert!(passed);
}

#[test]
fn a_memory_uses_its_domain_with_a_write_port_or_contents_read_in_sync() {
    let uses = |memory: &str| {
        let source = format!(
            "domain Fast {{ clock: fclk, period_ps: 3000 }}
            module T(a: u<2> @Fast) -> (y: u<4> @Fast) {{
                {memory}
            }}"
        );
        let design = design(&source);
        let (module, _) = design.flatten();
        used_domains(&module).len()
    };
    let read = "y = ram.read(a);";
    assert_eq!(
        uses(&format!("#[read(sync)] mem ram: [u<4>; 4] @Fast; {read}")),
        0
    );
    assert_eq!(
        uses(&format!(
            "#[read(async)] mem ram: [u<4>; 4] @Fast = [1, 2, 3, 4]; {read}"
        )),
        0
    );
    let contents = "mem ram: [u<4>; 4] @Fast = [1, 2, 3, 4];";
    assert_eq!(uses(&format!("#[read(sync)] {contents} {read}")), 1);
    let written = "ram.write(a, 0);";
    assert_eq!(
        uses(&format!(
            "#[read(async)] mem ram: [u<4>; 4] @Fast; {read} {written}"
        )),
        1
    );
}

/// Runs `design` in the simulator and in its model with the same random
/// inputs and resets. Every node's poison mask, and every bit of its value
/// that is not poison, must agree at each step.
fn compare(design: &Design, module: &Module, domain: DomainId, seed: u64) {
    const STEPS: usize = 16;
    let model = model::build(design, module, domain);
    let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
    let mut simulator = Simulator::new(design);
    let reset = design.domain(domain).reset.as_ref();
    let reset_port = reset.filter(|reset| simulator.is_reset_port(reset.name.as_str()));

    let mut witness = Witness::default();
    let mut stimuli = Vec::new();
    for step in 0..STEPS {
        let inputs: Vec<Bits> = module
            .inputs
            .iter()
            .map(|port| rng.bits(port.width))
            .collect();
        for (&term, bits) in model.ports.iter().zip(&inputs) {
            witness.set_input(step, position(&model, term), Data::Bits(bits.clone()));
        }
        let asserted = reset_port.is_some() && (step == 0 || rng.next().is_multiple_of(4));
        if let Some(term) = model.reset {
            let level = Data::Bits(Bits::from_bool(asserted));
            witness.set_input(step, position(&model, term), level);
        }
        stimuli.push((inputs, asserted));
    }

    let mut replay = Replay::start(&model.system, &witness);
    for (step, (inputs, asserted)) in stimuli.into_iter().enumerate() {
        for (port, bits) in module.inputs.iter().zip(inputs) {
            simulator.set(port.name.as_str(), bits).unwrap();
        }
        if let Some(reset) = reset_port {
            let level = asserted == (reset.polarity == ResetPolarity::High);
            simulator
                .set(reset.name.as_str(), Bits::from_bool(level))
                .unwrap();
        }
        for (index, node) in module.nodes.iter().enumerate() {
            let simulated = simulator.node(NodeId(index as u32));
            let mask = replay.bits(model.masks[index]);
            let at = format!("seed {seed}, step {step}, node {index}: {:?}", node.kind);
            assert_eq!(mask, &simulated.poison, "poison of {at}");
            if let Some(term) = model.values[index] {
                let defined = replay.bits(term).and(&mask.not());
                assert_eq!(defined, simulated.bits, "value of {at}");
            }
        }
        simulator.step(domain).unwrap();
        if step + 1 < STEPS {
            replay.advance();
        }
    }
}

#[test]
fn the_model_computes_what_the_simulator_does() {
    let mut compared = 0;
    for seed in 0..300 {
        let design = random_design(seed).simulation().unwrap();
        let (module, _) = design.flatten();
        let [(domain, _)] = used_domains(&module)[..] else {
            continue;
        };
        compare(&design, &module, domain, seed);
        compared += 1;
    }
    assert!(compared >= 30, "only {compared} designs with one domain");
}

#[test]
fn the_model_computes_what_the_simulator_does_with_reset_sources() {
    let sources = [
        // Own resets in a sync domain.
        "module T(go: bool, d: u<4>) -> (a: u<4>, b: u<4>, c: u<4>, n: u<4>) {
            reg r: [bool; 2] = [false, true];
            r.next = [!r[1], r[0]];
            #[reset(go)]
            reg x: u<4> = 3;
            x.next = x +% d;
            #[reset(r[1] || !go)]
            reg y: u<4> = 5;
            y.next = y +% 1;
            #[reset(false)]
            reg z: u<4> = 9;
            z.next = z ^ d;
            #[reset(true)]
            reg w: u<4> = 6;
            w.next = d;
            a = x;
            b = y;
            c = z;
            n = w;
        }",
        // Own resets in an async domain, with unknown init.
        "domain A { clock: aclk, reset: arst_n async low, init: unknown }
        module T(go: bool @A, d: u<4> @A) -> (a: u<4> @A, b: u<4> @A) {
            reg tick: u<2> @A = 0;
            tick.next = tick +% 1;
            #[reset(!tick[1] || go)]
            reg x: u<4> @A = 3;
            x.next = x +% d;
            reg y: u<4> @A = 7;
            y.next = y ^ d;
            a = x;
            b = y;
        }",
        // A driven sync reset.
        "module Watchdog(kick: bool) -> (expired: reset @Sys) {
            reg idle: u<2> = 0;
            idle.next = if kick { 0 } else { idle.sat_add(1) };
            expired = idle == 3;
        }
        #[top]
        module T(kick: bool) -> (c: u<4>) {
            let w = Watchdog(kick);
            reg count: u<4> = 0;
            count.next = count +% 1;
            c = count;
        }",
        // Driven async resets from a synchronizer, defined and unknown at power-on.
        "domain A { clock: aclk, reset: arst async high }
        #[top]
        module T(raw: bool) -> (c: u<4> @A) {
            let sync = std::reset::Synchronizer::<A>(raw);
            reg count: u<4> @A = 0;
            count.next = count +% 1;
            c = count;
        }",
        "domain A { clock: aclk, reset: arst async high, init: unknown }
        #[top]
        module T(raw: bool) -> (c: u<4> @A) {
            let sync = std::reset::Synchronizer::<A, Sys, 3>(raw);
            reg count: u<4> @A = 0;
            count.next = count +% 1;
            c = count;
        }",
        "domain S { clock: sclk, reset: srst_n sync low, init: unknown }
        #[top]
        module T(raw: bool) -> (c: u<4> @S) {
            let sync = std::reset::Synchronizer::<S>(raw);
            reg count: u<4> @S = 0;
            count.next = count +% 1;
            c = count;
        }",
        // Resets read as values: a sync one, an async active-low one, one
        // the design drives and one of a domain it doesn't use.
        "domain B { clock: bclk, reset: brst sync high }
        #[top]
        module T(we: bool) -> (c: u<4>, r: bool, b: bool @B) {
            #[read(async)]
            mem m: [u<4>; 1] = [0];
            comb { if we && !Sys.in_reset { m.write(0, m.read(0) +% 1); } }
            c = m.read(0);
            r = Sys.in_reset;
            b = B.in_reset;
        }",
        "domain A { clock: aclk, reset: arst_n async low }
        #[top]
        module T(we: bool @A) -> (c: u<4> @A, n: u<4> @A) {
            #[read(async)]
            mem m: [u<4>; 1] @A = [0];
            comb { if we && !A.in_reset { m.write(0, m.read(0) +% 1); } }
            c = m.read(0);
            reg count: u<4> @A = 0;
            count.next = if A.in_reset { 7 } else { count +% 1 };
            n = count;
        }",
        "module Watchdog(kick: bool) -> (expired: reset @Sys) {
            reg idle: u<2> = 0;
            idle.next = if kick { 0 } else { idle.sat_add(1) };
            expired = idle == 3;
        }
        #[top]
        module T(kick: bool) -> (c: u<4>) {
            let w = Watchdog(kick);
            reg held: u<4>;
            held.next = if Sys.in_reset { held } else { held +% 1 };
            c = held;
        }",
    ];
    for source in sources {
        let design = design(source);
        let (module, _) = design.flatten();
        let [(domain, _)] = used_domains(&module)[..] else {
            panic!("the design uses one domain: {source}");
        };
        for seed in 0..8 {
            compare(&design, &module, domain, seed);
        }
    }
}

#[test]
fn the_model_computes_what_the_simulator_does_with_poisoned_selects() {
    // `p` and `s` are poison until `go`. The arms they select between agree in
    // some bits, in all of them, or are partly poison.
    let design = design(
        "module T(go: bool, d: u<4>, e: u<70>) -> (
            some: u<4>, all: u<4>, partly: u<4>, wide: u<70>, chain: u<4>,
        ) {
            reg p: bool;
            p.next = if go { d[0] } else { p };
            reg s: u<2>;
            s.next = if go { d[1:0] } else { s };
            let t: u<2> = dontcare;
            some = if p { d } else { 0b1010 };
            all = if p { d } else { d };
            partly = if p { d[1:0] ++ t } else { 0b0110 };
            wide = if p { e } else { e ^ 5 };
            chain = match s { 0 => 8, 1 => d, 2 => 9, _ => 12 };
        }",
    );
    let (module, _) = design.flatten();
    let (domain, _) = used_domains(&module)[0];
    for seed in 0..8 {
        compare(&design, &module, domain, seed);
    }
}

#[test]
fn the_model_computes_what_the_simulator_does_with_masked_writes() {
    // Two masked writes that may share elements of a word, a write of whole
    // words, and reads of each kind. Words without contents start as poison.
    // `w` has 52-bit elements, so its second element spans the first two limbs
    // and its third the last two.
    let source = "type W = [u<2>; 3];
        type K = [bool; 3];
        type L = [u<52>; 3];
        module T(
            we: bool, a: u<2>, d: u<6>, k: u<3>,
            b: u<2>, e: u<6>, j: u<3>, ra: u<2>,
            f: u<156>, g: u<156>,
        ) -> (x: u<6>, y: u<6>, z: u<6>, v: u<156>) {
            #[read(sync), read_during_write(new)]
            mem n: [W; 4];
            comb { if we { n.write(a, W::from_bits(d), K::from_bits(k)); } }
            n.write(b, W::from_bits(e), K::from_bits(j));
            x = n.read(ra).bits();

            #[read(sync), read_during_write(old)]
            mem o: [W; 4] = [[0, 1, 2], [3, 0, 1], [2, 3, 0], [1, 2, 3]];
            comb { if we { o.write(a, W::from_bits(d), K::from_bits(k)); } }
            o.write(b, W::from_bits(e));
            y = o.read(ra).bits();

            #[read(async)]
            mem c: [W; 1];
            c.write(0, W::from_bits(d), K::from_bits(k));
            c.write(0, W::from_bits(e), K::from_bits(j));
            z = c.read(0).bits();

            // Words of three limbs.
            #[read(async)]
            mem w: [L; 2];
            comb { if we { w.write(a[0:0], L::from_bits(f), K::from_bits(k)); } }
            w.write(b[0:0], L::from_bits(g), K::from_bits(j));
            v = w.read(ra[0:0]).bits();
        }";
    let design = design(source);
    let (module, _) = design.flatten();
    let [(domain, _)] = used_domains(&module)[..] else {
        panic!("the design uses one domain");
    };
    for seed in 0..16 {
        compare(&design, &module, domain, seed);
    }
}

const COUNTER: &str = "module T(up: bool) -> (y: u<4>) {
        reg n: u<4> = 0;
        n.next = if up { n +% 1 } else { n };
        y = n;";

#[test]
#[ignore = "needs Pono"]
fn a_failing_assert_gives_a_shortest_counterexample() {
    let source = format!("{COUNTER} assert n < 3, \"stays small\"; }}");
    let (lines, passed, trace) = formal(&source, 10, true);
    assert!(!passed);
    assert_eq!(lines.len(), 7, "{lines:#?}");
    assert!(lines[0].starts_with("        0 ps [Sys]: rst=1 up="));
    for (step, line) in lines[1..4].iter().enumerate() {
        let time = 10_000 * (step + 1);
        assert_eq!(line, &format!("{time:>9} ps [Sys]: rst=0 up=1"));
    }
    assert!(lines[4].starts_with("    40000 ps [Sys]: rst=0 up="));
    assert_eq!(
        lines[5],
        "AssertionFailed: `assert` failed at 40000 ps, in cycle 4 of `Sys`: stays small"
    );
    assert_eq!(lines[6], "formal result: FAILED. counterexample in cycle 4");

    let trace = fs::read_to_string(trace).expect("the trace is written");
    assert!(trace.contains("$enddefinitions $end"));
    assert!(trace.trim_end().ends_with("#40000"), "{trace}");
}

#[test]
#[ignore = "needs Pono"]
fn a_counterexample_trace_holds_memory_words() {
    let source = "module T(we: bool, wa: u<1>, wd: u<4>) -> (y: u<4>) {
            #[read(async)] mem m: [u<4>; 2] = [0, 0];
            comb { if we { m.write(wa, wd); } }
            y = m.read(0);
            assert m.read(1) != 9;
        }";
    let (lines, passed, trace) = formal(source, 4, true);
    assert!(!passed, "{lines:#?}");
    let trace = fs::read_to_string(trace).expect("the trace is written");
    let code = |name: &str| {
        let line = trace
            .lines()
            .find(|line| line.contains(&format!(" {name} [3:0] $end")))
            .unwrap_or_else(|| panic!("{name} is declared: {trace}"));
        assert!(line.starts_with("$var reg 4 "), "{line}");
        line.split(' ').nth(3).unwrap().to_string()
    };
    let (first, second) = (code("m[0]"), code("m[1]"));
    // The edge at 0 writes word 1, and the initial dump holds its commit.
    let changes = trace.split_once("$enddefinitions $end\n").unwrap().1;
    let dump = changes.split_once("$end\n").unwrap().0;
    assert!(dump.contains(&format!("\nb0000 {first}\n")), "{trace}");
    assert!(dump.contains(&format!("\nb1001 {second}\n")), "{trace}");
}

#[test]
#[ignore = "needs Pono"]
fn reset_cycles_delay_the_counterexample() {
    let source = format!("#[formal(reset_cycles = 3)] {COUNTER} assert n < 3; }}");
    let (lines, passed, _) = formal(&source, 10, false);
    assert!(!passed);
    assert_eq!(
        lines.last().unwrap(),
        "formal result: FAILED. counterexample in cycle 6"
    );
    for line in &lines[..3] {
        assert!(line.contains("rst=1"), "{line}");
    }
}

#[test]
#[ignore = "needs Pono"]
fn a_property_that_reads_an_input_is_checked_up_to_the_last_step() {
    let source = format!("{COUNTER} assert !(up && n == 2), \"no third step\"; }}");
    let (lines, passed, _) = formal(&source, 3, false);
    assert!(!passed);
    assert_eq!(
        lines[lines.len() - 2..],
        [
            "AssertionFailed: `assert` failed at 30000 ps, in cycle 3 of `Sys`: no third step",
            "formal result: FAILED. counterexample in cycle 3",
        ]
    );
    let (lines, passed, _) = formal(&source, 2, false);
    assert!(passed);
    assert_eq!(lines, ["formal result: ok. no failure within 2 cycles"]);
}

#[test]
#[ignore = "needs Pono"]
fn a_design_with_a_pll_is_checked_in_the_domain_it_uses() {
    let source = format!(
        "{PLL}
        module T() -> (count: u<4> @Pix) {{
            let pll = Pll();
            reg c: u<4> @Pix = 0;
            c.next = c +% 1;
            count = c;
            assert c < 3, \"small\";
        }}"
    );
    let (lines, passed, _) = formal(&source, 6, false);
    assert!(!passed);
    assert_eq!(
        lines[lines.len() - 2..],
        [
            "AssertionFailed: `assert` failed at 160000 ps, in cycle 4 of `Pix`: small",
            "formal result: FAILED. counterexample in cycle 4",
        ]
    );
}

/// A memory without contents, written at `a` when `we` holds.
const MEMORY: &str = "module T(a: u<2>, we: bool, d: u<4>) -> (q: u<4>) {
        #[read(async)]
        mem ram: [u<4>; 4];
        q = ram.read(a);
        comb { if we { ram.write(a, d); } }";

#[test]
#[ignore = "needs Pono"]
fn an_assert_that_reads_words_without_contents_observes_poison() {
    let source = format!(
        "{MEMORY}
        let b = a +% 1;
        assert !(ram.read(a) == 5 && ram.read(b) == 6), \"not both\";
    }}"
    );
    let (lines, passed, _) = formal(&source, 2, false);
    assert!(!passed);
    assert_eq!(
        lines[lines.len() - 2..],
        [
            "PoisonObserved: the condition of this `assert` is poison at 10000 ps, in cycle 1 of `Sys`: not both",
            "formal result: FAILED. counterexample in cycle 1",
        ]
    );
}

#[test]
#[ignore = "needs Pono"]
fn a_cover_is_hit_through_a_memory_write() {
    let source = format!("{MEMORY} cover q == 9, \"reads a 9\"; }}");
    let (lines, passed, _) = formal(&source, 4, false);
    assert!(passed);
    assert_eq!(
        lines,
        [
            "`cover` hit at 10000 ps, in cycle 1 of `Sys`: reads a 9",
            "formal result: ok. no failure within 4 cycles; 1 of 1 covers hit",
        ]
    );
}

#[test]
#[ignore = "needs Pono"]
fn covers_are_hit_within_the_depth_or_not_at_all() {
    let source = format!("{COUNTER} cover n == 2, \"reaches 2\"; cover n == 9; }}");
    let (lines, passed, _) = formal(&source, 5, false);
    assert!(!passed);
    assert_eq!(
        lines,
        [
            "`cover` hit at 30000 ps, in cycle 3 of `Sys`: reaches 2",
            "CoverNotHit: `cover` was never hit",
            "formal result: FAILED. no failure within 5 cycles; 1 of 2 covers hit",
        ]
    );
}

#[test]
#[ignore = "needs Pono"]
fn assumptions_exclude_runs() {
    let source = format!("{COUNTER} assume !up; assert n == 0; }}");
    let (lines, passed, _) = formal(&source, 8, false);
    assert!(passed);
    assert_eq!(lines, ["formal result: ok. no failure within 8 cycles"]);
}

#[test]
#[ignore = "needs Pono"]
fn observed_poison_is_a_counterexample() {
    let source = "module T() -> (y: u<4>) {
            reg r: bool;
            r.next = r;
            reg n: u<4> = 0;
            mem m: [u<4>; 2] = [1, 2];
            comb { n.next = n; if r { n.next = 1; m.write(0, 3); } }
            y = n;
        }";
    let (lines, passed, _) = formal(source, 4, false);
    assert!(!passed);
    assert_eq!(
        lines,
        [
            "        0 ps [Sys]: rst=1",
            "    10000 ps [Sys]: rst=0",
            "PoisonObserved: the write enable is poison at 10000 ps, in cycle 1 of `Sys`",
            "formal result: FAILED. counterexample in cycle 1",
        ]
    );
}

#[test]
#[ignore = "needs Pono"]
fn an_assert_that_poison_decides_fails_as_in_the_simulator() {
    // `r` holds poison, and `n` is 2 in cycle 3.
    let source = |check: &str| {
        format!(
            "module T() -> (y: u<2>) {{
                reg r: bool;
                r.next = r;
                reg n: u<2> = 0;
                n.next = n +% 1;
                y = n;
                comb {{ {check} }}
            }}"
        )
    };
    let result = |check: &str| {
        let (lines, passed, _) = formal(&source(check), 4, false);
        assert!(!passed);
        lines[lines.len() - 2..].to_vec()
    };
    let simulated = |check: &str| {
        let design = compile(SourceId::new(0), &source(check)).expect("source compiles");
        let mut simulator = Simulator::new(&design);
        let sys = design.top().clocked_domains()[0];
        simulator.reset(sys, 1).unwrap();
        let error = (0..4).find_map(|_| simulator.step(sys).err());
        format!("PoisonObserved: {}", error.expect("poison is observed"))
    };

    let statement = "if r || n == 0 { assert n != 2; }";
    assert_eq!(
        result(statement),
        [
            "PoisonObserved: whether this `assert` runs is poison at 30000 ps, in cycle 3 of `Sys`",
            "formal result: FAILED. counterexample in cycle 3",
        ]
    );
    assert_eq!(result(statement)[0], simulated(statement));

    let expression = "assert !(r || n == 0) || n != 2;";
    assert_eq!(
        result(expression),
        [
            "PoisonObserved: the condition of this `assert` is poison at 30000 ps, in cycle 3 of `Sys`",
            "formal result: FAILED. counterexample in cycle 3",
        ]
    );
    assert_eq!(result(expression)[0], simulated(expression));
}

#[test]
#[ignore = "needs Pono"]
fn contents_of_the_first_words_hold_and_the_rest_take_any_value() {
    let file = words_file(&["3", "6"]);
    let source = |word: u32| {
        format!(
            "module T(a: u<2>) -> (y: u<4>) {{
                #[read(async), init_file(\"{}\")]
                mem m: [u<4>; 4];
                y = m.read(a);
                assert m.read({word}) == 6;
            }}",
            file.display()
        )
    };
    let (lines, passed, _) = formal(&source(1), 4, false);
    assert!(passed, "{lines:#?}");
    let (lines, passed, _) = formal(&source(2), 4, false);
    assert!(!passed);
    assert_eq!(
        lines,
        [
            "        0 ps [Sys]: rst=1 a=0",
            "    10000 ps [Sys]: rst=0 a=0",
            "PoisonObserved: the condition of this `assert` is poison at 10000 ps, in cycle 1 of `Sys`",
            "formal result: FAILED. counterexample in cycle 1",
        ]
    );
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
#[ignore = "needs Pono"]
fn a_counterexample_trace_holds_words_of_the_contents() {
    let file = words_file(&["3", "6"]);
    let source = format!(
        "module T(we: bool, wa: u<2>, wd: u<4>) -> (y: u<4>) {{
            #[read(async), init_file(\"{}\")]
            mem m: [u<4>; 4];
            comb {{ if we {{ m.write(wa, wd); }} }}
            y = m.read(0);
            assert m.read(1) != 9;
        }}",
        file.display()
    );
    let (lines, passed, trace) = formal(&source, 4, true);
    assert!(!passed, "{lines:#?}");
    let trace = fs::read_to_string(trace).expect("the trace is written");
    let code = |name: &str| {
        let line = trace
            .lines()
            .find(|line| line.contains(&format!(" {name} [3:0] $end")))
            .unwrap_or_else(|| panic!("{name} is declared: {trace}"));
        line.split(' ').nth(3).unwrap().to_string()
    };
    let (first, second) = (code("m[0]"), code("m[1]"));
    // The edge at 0 writes word 1, and the initial dump holds its commit.
    // Word 0 is still the one the contents give.
    let changes = trace.split_once("$enddefinitions $end\n").unwrap().1;
    let dump = changes.split_once("$end\n").unwrap().0;
    assert!(dump.contains(&format!("\nb0011 {first}\n")), "{trace}");
    assert!(dump.contains(&format!("\nb1001 {second}\n")), "{trace}");
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn memory_contents_write_only_the_words_that_differ_from_the_most_common() {
    let rom = |contents: &str| {
        format!(
            "module T(a: u<4>) -> (q: u<4>) {{
                #[read(async)]
                mem rom: [u<4>; 16] = {contents};
                reg r: u<4> = 0;
                r.next = rom.read(a);
                q = r;
            }}"
        )
    };
    let varied = "[5, 5, 9, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 7]";
    let code = "[7, 0, 0, 5, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0]";
    for (contents, expected) in [("[5; 16]", 0), (varied, 2), (code, 3)] {
        let design = design(&rom(contents));
        let (module, model) = built(&design);
        let writes = model
            .system
            .terms
            .iter()
            .filter(|term| matches!(term, Term::Write { .. }))
            .count();
        assert_eq!(writes, expected, "{contents}");
        let domain = design.top().clocked_domains()[0];
        for seed in 0..4 {
            compare(&design, &module, domain, seed);
        }
    }
}

/// A file in a new scratch directory that holds `words`, one per line.
fn words_file(words: &[&str]) -> std::path::PathBuf {
    let file = scratch_directory().join("words.hex");
    fs::write(&file, words.join("\n")).expect("the file is written");
    file
}

#[test]
fn contents_of_the_first_words_write_only_the_words_that_differ() {
    let file = words_file(&["5", "5", "9", "5", "0", "5"]);
    let source = format!(
        "module T(a: u<12>) -> (q: u<8>) {{
            #[read(sync), init_file(\"{}\")]
            mem rom: [u<8>; 4096];
            q = rom.read(a);
        }}",
        file.display()
    );
    let design = design(&source);
    let (module, model) = built(&design);

    let writes = model.system.terms.iter();
    let writes = writes.filter(|term| matches!(term, Term::Write { .. }));
    assert_eq!(writes.count(), 2);

    let [(domain, _)] = used_domains(&module)[..] else {
        panic!("the design uses one domain");
    };
    for seed in 0..8 {
        compare(&design, &module, domain, seed);
    }
    let _ = fs::remove_dir_all(file.parent().unwrap());
}

#[test]
fn the_model_computes_what_the_simulator_does_with_contents_of_the_first_words() {
    // Memories of each read kind with contents for three of their eight
    // words. Masked and whole writes move words out of the contents. `c`
    // writes data read from its own words, which may be poison.
    let file = words_file(&["05", "2a", "05"]);
    let source = format!(
        "type W = [u<2>; 3];
        type K = [bool; 3];
        module T(
            we: bool, a: u<3>, d: u<6>, k: u<3>,
            b: u<3>, e: u<6>, ra: u<3>,
        ) -> (x: u<6>, y: u<6>, z: u<6>) {{
            #[read(sync), read_during_write(new), init_file(\"{file}\")]
            mem n: [W; 8];
            comb {{ if we {{ n.write(a, W::from_bits(d), K::from_bits(k)); }} }}
            n.write(b, W::from_bits(e));
            x = n.read(ra).bits();

            #[read(sync), read_during_write(old), init_file(\"{file}\")]
            mem o: [W; 8];
            comb {{ if we {{ o.write(a, W::from_bits(d), K::from_bits(k)); }} }}
            y = o.read(ra).bits();

            #[read(async), init_file(\"{file}\")]
            mem c: [W; 8];
            let word = c.read(ra);
            comb {{ if we {{ c.write(a, word, K::from_bits(k)); }} }}
            c.write(b, W::from_bits(e));
            z = c.read(b).bits();
        }}",
        file = file.display()
    );
    let design = design(&source);
    let (module, model) = built(&design);
    assert!(model.overlays.iter().all(Option::is_some));
    let [(domain, _)] = used_domains(&module)[..] else {
        panic!("the design uses one domain");
    };
    for seed in 0..32 {
        compare(&design, &module, domain, seed);
    }
    let _ = fs::remove_dir_all(file.parent().unwrap());
}
