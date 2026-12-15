use super::*;
use crate::ir::{DomainId, Param, ReadDuringWrite, ReadKind};

/// The text `source` holds under the span of `source`'s error.
fn error_text(source: &str) -> String {
    let span = lower_source(source).expect_err("source should fail").span;
    source[span.start as usize..span.end as usize].to_owned()
}

#[test]
fn the_prelude_names_std_items_in_every_file() {
    let source = "module T(a: u<8>) -> (
            d: u<8>, e: u<8>, w: u<clog2(5)>, x: u<std::math::clog2(17)>, m: u<{max(2, 4)}>
        ) {
            d = delay::<0>(a);
            e = std::delay::<0>(a);
            w = 7;
            x = 31;
            m = pow2(3) + min(2, 7);
        }";
    assert_eq!(simulate(source, &[9]), [9, 9, 7, 31, 10]);
}

#[test]
fn sys_is_the_std_domain() {
    let source = "use std::Sys as Base;
        module T(a: bool @Base) -> (y: bool @Sys) { y = a; }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.domains.len(), 1);
    assert_eq!(design.domains[0].name.as_str(), "Sys");

    let import = "use std::Sys;
        module T(a: bool @Sys) -> (y: bool) { y = a; }";
    lower_source(import).unwrap();
}

#[test]
fn sys_names_only_std_sys() {
    for (source, text) in [
        (
            "domain Sys { clock: c } module T(a: bool) -> (y: bool) { y = a; }",
            "Sys",
        ),
        (
            "use std::delay as Sys; module T(a: bool) -> (y: bool) { y = a; }",
            "Sys",
        ),
        (
            "fn Sys() -> u<2> { 1 } module T(a: bool) -> (y: bool) { y = a; }",
            "Sys",
        ),
    ] {
        let error = lower_source(source).unwrap_err();
        assert_eq!(
            error.kind,
            ElabErrorKind::DuplicateName(Symbol::from("Sys"))
        );
        assert_eq!(error_text(source), text);
        assert_eq!(error.labels[0].1, "`Sys` is the default domain `std::Sys`");
    }
}

#[test]
fn items_hide_prelude_names() {
    let source = "fn max(a: u<8>, b: u<8>) -> u<8> { if a < b { a } else { b } }
        module delay(x: u<8>) -> (y: u<8>) { y = x +% 1; }
        #[top]
        module T(a: u<8>, b: u<8>) -> (m: u<8>, d: u<8>, s: u<8>) {
            m = max(a, b);
            d = delay(a);
            s = std::delay::<0>(a);
        }";
    assert_eq!(simulate(source, &[3, 5]), [3, 4, 3]);
}

#[test]
fn std_items_follow_visibility() {
    let private = "module T(a: u<8>) -> (y: u<8>) {
            y = std::reduce::tree_part([a, a], add, 0, 2);
        }
        fn add(a: u<8>, b: u<8>) -> u<8> { a +% b }";
    assert_eq!(
        lower_error(private),
        ElabErrorKind::PrivateItem(Symbol::from("tree_part"))
    );
    assert_eq!(error_text(private), "tree_part");

    let unknown = "module T(a: u<8>) -> (y: u<8>) { y = std::nope(a); }";
    assert_eq!(
        lower_error(unknown),
        ElabErrorKind::UnknownName(Symbol::from("nope"))
    );
    assert_eq!(error_text(unknown), "nope");
}

#[test]
fn a_std_domain_that_nothing_determines_is_the_modules_default() {
    let source = "domain Board { clock: bclk, reset: brst sync high }
        module T(a: u<4>) -> (y: u<4>) @Board {
            let unused: u<4> = std::test::stimuli([1, 2]);
            y = a;
        }";
    let design = lower_source(source).unwrap();
    let written: Vec<&str> = design
        .modules
        .iter()
        .map(|module| module.written.as_str())
        .collect();
    assert_eq!(written, ["stimuli::<u<4>, 2, Board>", "T"]);

    // Instances that connect only to each other take it too.
    let chained = "module T() -> () {
            let button = std::test::stimuli([false, true, true]);
            std::test::expect(button, [false, true, true]);
        }";
    let design = lower_source(chained).unwrap();
    assert!(
        design
            .modules
            .iter()
            .any(|module| module.written.as_str() == "stimuli::<bool, 3, Sys>")
    );
}

#[test]
fn std_modules_are_named_like_other_modules() {
    let source = "module T(a: u<8>) -> (y: u<8>) { y = past::<2>(a); }";
    let design = lower_source(source).unwrap();
    let names: Vec<&str> = design
        .modules
        .iter()
        .map(|module| module.name.as_str())
        .collect();
    assert_eq!(names, ["delay", "past", "T"]);
}

#[test]
fn reductions_group_as_documented() {
    let source = "fn mix(a: u<16>, b: u<16>) -> u<16> { a *% 3 +% b }
        module T(a: u<16>) -> (t: u<16>, c: u<16>, one: u<16>) {
            t = std::reduce::tree([a, 2, 3, 4, 5], mix);
            c = std::reduce::chain([a, 2, 3, 4, 5], mix);
            one = std::reduce::chain([a], mix);
        }";
    assert_eq!(simulate(source, &[1]), [71, 179, 1]);
}

#[test]
fn popcount_counts_the_set_bits_of_every_width() {
    let source = "use std::bits::popcount;
        module T(a: u<9>) -> (
            c1: u<1>, c2: u<2>, c3: u<2>, c4: u<3>, c5: u<3>, c6: u<3>, c7: u<3>, c8: u<4>, c9: u<4>
        ) {
            c1 = popcount(a[0:0]);
            c2 = popcount(a[1:0]);
            c3 = popcount(a[2:0]);
            c4 = popcount(a[3:0]);
            c5 = popcount(a[4:0]);
            c6 = popcount(a[5:0]);
            c7 = popcount(a[6:0]);
            c8 = popcount(a[7:0]);
            c9 = popcount(a);
        }";
    let module = lower_source(source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&module);
    for a in 0..512u64 {
        let expected: Vec<u64> = (1..=9)
            .map(|width| u64::from((a & mask(width)).count_ones()))
            .collect();
        assert_eq!(step_u64(&mut simulator, &[a]), expected, "a = {a}");
    }
}

#[test]
fn popcount_takes_only_u() {
    for source in [
        "module T(a: s<8>) -> (y: u<4>) { y = std::bits::popcount(a); }",
        "module T(a: bool) -> (y: u<1>) { y = std::bits::popcount(a); }",
    ] {
        assert_eq!(
            lower_error(source),
            ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred("N".into()))
        );
        assert_eq!(error_text(source), "std::bits::popcount");
    }
    let bits = "module T(a: s<8>) -> (y: u<4>) { y = std::bits::popcount(a.bits()); }";
    assert_eq!(simulate(bits, &[0x81]), [2]);
}

#[test]
fn names_std_lacks_are_unknown() {
    let unknown = "module T(a: bool) -> (y: bool) { y = std::other::X(a); }";
    assert_eq!(
        lower_error(unknown),
        ElabErrorKind::UnknownName(Symbol::from("other"))
    );
}

#[test]
fn the_prelude_is_a_package_of_re_exports() {
    let source = "use std::prelude::delay as later;
        module T(a: u<8>) -> (y: u<8>, z: u<8>) {
            y = later::<0>(a);
            z = std::prelude::delay::<0>(a);
        }";
    assert_eq!(simulate(source, &[4]), [4, 4]);
}

/// The message of `source`'s `StaticAssertFailed`.
fn static_assert(source: &str) -> String {
    let error = lower_source(source).unwrap_err();
    assert!(
        matches!(error.kind, ElabErrorKind::StaticAssertFailed { .. }),
        "{error:?}"
    );
    error.to_string()
}

#[test]
fn a_fifo_holds_at_least_one_word() {
    let source = "module T(a: std::stream::Stream<u<8>>) -> (y: std::stream::Stream<u<8>>) {
            y <> std::stream::Fifo::<_, 0>(a);
        }";
    assert!(static_assert(source).contains("a `Fifo` holds at least one word"));
}

#[test]
fn an_async_fifo_holds_a_power_of_two_words() {
    for depth in [0, 1, 3, 6] {
        let source = format!(
            "domain F {{ clock: fclk }}
            module T(a: std::stream::Stream<u<8>>) -> (y: std::stream::Stream<u<8>> @F) {{
                y <> std::cdc::AsyncFifo::<_, {depth}, Sys, F>(a);
            }}"
        );
        assert!(static_assert(&source).contains("a power of two words, at least 2"));
    }
}

#[test]
fn an_interface_port_resolves_in_its_module_s_file() {
    // `Stream` is not in this file's scope, only in that of `Fifo`.
    let source = "module Src() -> (out: std::stream::Stream<u<8>>) {
            out.valid = true;
            out.data = 5;
        }
        #[top]
        module T() -> (valid: bool, data: u<8>) {
            let fifo = std::stream::Fifo::<_, 2>(Src());
            fifo.dst.ready = true;
            valid = fifo.dst.valid;
            data = fifo.dst.data;
        }";
    lower_source(source).unwrap();
}

/// A top module that counts in `D` while `std::reset::Synchronizer` with
/// `arguments` drives `D`'s reset from input `raw`.
fn synchronized(domain: &str, arguments: &str) -> String {
    format!(
        "domain D {{ clock: dclk, reset: drst {domain}, period_ps: 5_000 }}
        #[top]
        module T(raw: bool) -> (count: u<4> @D) {{
            let sync = std::reset::Synchronizer::<{arguments}>(raw);
            reg c: u<4> @D = 0;
            c.next = c +% 1;
            count = c;
        }}"
    )
}

const D: DomainId = DomainId(1);

/// Runs a design, setting `raw` before each edge of `D` and taking the
/// count before it, `None` while it is poison.
fn counts(source: &str, raw: &[bool]) -> Vec<Option<u32>> {
    let design = lower_source(source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    let mut counts = Vec::new();
    for &raw in raw {
        simulator.set("raw", Bits::from_bool(raw)).unwrap();
        let count = simulator.peek("count").unwrap();
        counts.push(count.poison.is_zero().then(|| count.bits.to_u32().unwrap()));
        simulator.step(D).unwrap();
    }
    counts
}

#[test]
fn an_async_reset_synchronizer_asserts_at_once_and_releases_in_step() {
    let source = synchronized("async high", "D");
    let design = lower_source(&source).unwrap();
    assert_eq!(design.top().reset_domains(), []);

    // It starts asserted and releases at the second edge after `raw` is.
    let raw = [
        false, false, false, false, true, true, false, false, false, false,
    ];
    let count = |n| Some(n);
    assert_eq!(
        counts(&source, &raw),
        [0, 0, 0, 1, 0, 0, 0, 0, 0, 1].map(count)
    );

    // Three stages release it an edge later.
    let source = synchronized("async low", "D, Sys, 3");
    assert_eq!(counts(&source, &[false; 6]), [0, 0, 0, 0, 1, 2].map(count));
}

#[test]
fn a_sync_reset_synchronizer_delays_both_edges() {
    let source = synchronized("sync high", "D");
    let raw = [false, false, false, false, true, false, false, false, false];
    let count = |n| Some(n);
    // The reset is `raw` as sampled two edges earlier.
    assert_eq!(
        counts(&source, &raw),
        [0, 0, 0, 1, 2, 3, 4, 0, 1].map(count)
    );
}

#[test]
fn an_unknown_init_synchronizer_is_poison_until_raw_resets_it() {
    let poison = |source: &str| source.replace("period_ps", "init: unknown, period_ps");

    // Async: poison until `raw` is asserted.
    let source = poison(&synchronized("async high", "D"));
    let raw = [false, false, true, false, false, false, false];
    assert_eq!(
        counts(&source, &raw),
        [None, None, Some(0), Some(0), Some(0), Some(0), Some(1)]
    );

    // Without `raw`, released after two edges: `z` loads `false` from then
    // on, but the count stays poison, since nothing reset it.
    let source = source.replace(
        "count = c;",
        "count = c; reg z: bool @D = true; z.next = false; zero = z;",
    );
    let source = source.replace("(count: u<4> @D)", "(count: u<4> @D, zero: bool @D)");
    let design = lower_source(&source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    simulator.set("raw", Bits::from_bool(false)).unwrap();
    let mut zero = Vec::new();
    for _ in 0..4 {
        let value = simulator.peek("zero").unwrap();
        zero.push(value.poison.is_zero().then(|| value.bits.to_u32().unwrap()));
        simulator.step(D).unwrap();
    }
    assert_eq!(zero, [None, None, None, Some(0)]);
    assert!(!simulator.peek("count").unwrap().poison.is_zero());

    // Sync: poison for the first two edges, whatever `raw` is.
    let source = poison(&synchronized("sync high", "D"));
    let raw = [true, true, false, false, false, false];
    assert_eq!(
        counts(&source, &raw),
        [None, None, None, Some(0), Some(0), Some(1)]
    );
}

#[test]
fn a_reset_synchronizer_has_at_least_two_stages() {
    let source = synchronized("async high", "D, Sys, 1");
    assert!(static_assert(&source).contains("a `Synchronizer` has at least 2 stages"));
}

/// Two domains with async active-low resets, `A` every 10 ns and `B` every
/// 14 ns, and a top module with `body`.
fn two_domains(ports: &str, body: &str) -> crate::sim::Simulator {
    let source = format!(
        "use std::cdc::{{GrayCount, SyncBits}};
        domain A {{ clock: aclk, reset: arst_n async low }}
        domain B {{ clock: bclk, reset: brst_n async low, period_ps: 14_000 }}
        #[top]
        module Top({ports}) -> (y: u<4> @B) {{ {body} }}"
    );
    let design = lower_source(&source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    simulator.set("arst_n", Bits::from_bool(true)).unwrap();
    simulator.set("brst_n", Bits::from_bool(true)).unwrap();
    simulator
}

const A: DomainId = DomainId(1);

/// Asserts `A`'s reset for 2 ns, between two of its edges.
fn pulse_a(simulator: &mut crate::sim::Simulator) {
    simulator.run_for(2_000).unwrap();
    simulator.set("arst_n", Bits::from_bool(false)).unwrap();
    simulator.run_for(2_000).unwrap();
    simulator.set("arst_n", Bits::from_bool(true)).unwrap();
}

#[test]
fn gray_count_ignores_a_reset_of_its_source() {
    let mut simulator = two_domains(
        "",
        "reg n: u<4> @A = 0; n.next = n +% 1; y = GrayCount::<4, A, B>(n);",
    );
    for _ in 0..5 {
        simulator.step(A).unwrap();
    }
    pulse_a(&mut simulator);
    for _ in 0..20 {
        simulator.step(A).unwrap();
    }
}

#[test]
fn gray_count_catches_a_jump_right_after_a_reset() {
    // `skip` steps the count by two.
    let mut simulator = two_domains(
        "skip: bool @A",
        "reg n: u<4> @A = 0;
        n.next = if skip { n +% 2 } else { n +% 1 };
        y = GrayCount::<4, A, B>(n);",
    );
    simulator.set("skip", Bits::from_bool(false)).unwrap();
    for _ in 0..5 {
        simulator.step(A).unwrap();
    }
    pulse_a(&mut simulator);

    // Edge 0 after the reset is not checked, and moves the count from 0 to 2.
    simulator.set("skip", Bits::from_bool(true)).unwrap();
    simulator.step(A).unwrap();
    simulator.set("skip", Bits::from_bool(false)).unwrap();
    let error = simulator.step(A).unwrap_err();
    let crate::sim::SimError::AssertionFailed { message, cycle, .. } = error else {
        panic!("expected a failed assertion, found {error:?}");
    };
    assert_eq!(
        message.as_deref(),
        Some("the count changes by more than one between edges")
    );
    // Edges 0 to 4, the edge after the pulse, then this one.
    assert_eq!(cycle, 6);
}

/// Steps `A` once with each of `values` on `v`, then runs `B` until `y`
/// has passed on the last one.
fn sync_bits(values: &[u64]) -> Result<u32, crate::sim::SimError> {
    let mut simulator = two_domains("v: u<4> @A", "y = SyncBits::<4, A, B>(v);");
    for &value in values {
        simulator.set("v", Bits::from_u64(value, 4))?;
        simulator.step(A)?;
    }
    simulator.run_for(40_000)?;
    let y = simulator.peek("y")?;
    assert!(y.is_defined());
    Ok(y.bits.to_u32().unwrap())
}

#[test]
fn sync_bits_passes_one_bit_at_a_time() {
    // Held still, then one bit per edge, held again, and down by one bit.
    assert_eq!(sync_bits(&[5, 5, 5, 4, 6, 14, 14, 10]).unwrap(), 10);
}

#[test]
fn sync_bits_catches_two_bits_changing() {
    let error = sync_bits(&[0, 1, 3, 0]).unwrap_err();
    let crate::sim::SimError::AssertionFailed { message, cycle, .. } = error else {
        panic!("expected a failed assertion, found {error:?}");
    };
    assert_eq!(
        message.as_deref(),
        Some("more than one bit changes between edges")
    );
    assert_eq!(cycle, 3);
}

/// A counter in `Sys` that asserts it steps by one, with `Sys`'s reset
/// asserted for the first `reset` edges and the edges in `again`.
fn steps(reset: u64, again: &[u64], edges: u64) -> Result<(), crate::sim::SimError> {
    let design = lower_source(
        "module Top() -> (y: u<4>) {
            reg n: u<4> = 0;
            n.next = n +% 1;
            assert !elapsed() || n == past(n) +% 1, \"steps by one\";
            assert !elapsed::<2>() || n == past::<2>(n) +% 2, \"steps by two in two edges\";
            y = n;
        }",
    )
    .unwrap();
    let sys = DomainId(0);
    let mut simulator = crate::sim::Simulator::new(&design);
    for edge in 0..edges {
        let asserted = edge < reset || again.contains(&edge);
        simulator.set("rst", Bits::from_bool(asserted))?;
        simulator.step(sys)?;
    }
    Ok(())
}

#[test]
fn elapsed_guards_past_after_each_sync_reset() {
    // The first reset, as `wire test` gives it.
    steps(1, &[], 6).unwrap();
    // One edge and three edges of reset in mid-run.
    steps(1, &[5], 12).unwrap();
    steps(2, &[5, 6, 7], 14).unwrap();
}

#[test]
fn past_is_poison_for_n_edges_after_a_reset() {
    let design = lower_source(
        "domain A { clock: aclk, reset: arst_n async low }
        #[top]
        module Top(x: u<4> @A) -> (one: u<4> @A, two: u<4> @A) {
            one = past(x);
            two = past::<2>(x);
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    simulator.set("arst_n", Bits::from_bool(true)).unwrap();
    let mut seen = Vec::new();
    let read = |simulator: &mut crate::sim::Simulator, port: &str| {
        let value = simulator.peek(port).unwrap();
        value.poison.is_zero().then(|| value.bits.to_u32().unwrap())
    };
    for edge in 0..8 {
        if edge == 4 {
            pulse_a(&mut simulator);
        }
        simulator.set("x", Bits::from_u64(edge, 4)).unwrap();
        seen.push((read(&mut simulator, "one"), read(&mut simulator, "two")));
        simulator.step(A).unwrap();
    }
    assert_eq!(
        seen,
        [
            (None, None),
            (Some(0), None),
            (Some(1), Some(0)),
            (Some(2), Some(1)),
            (None, None),
            (Some(4), None),
            (Some(5), Some(4)),
            (Some(6), Some(5)),
        ]
    );
}

#[test]
fn past_ignores_power_on_in_a_domain_without_a_reset() {
    let source = "domain F { clock: fclk, init: unknown }
        #[top]
        module Top(x: u<4> @F) -> (y: u<4> @F, s: bool @F) {
            y = past(x);
            s = stable(x);
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    let f = DomainId(1);
    let mut seen = Vec::new();
    simulator.set("x", Bits::from_u64(7, 4)).unwrap();
    for _ in 0..3 {
        let y = simulator.peek("y").unwrap();
        let s = simulator.peek("s").unwrap();
        seen.push((
            y.poison.is_zero().then(|| y.bits.to_u32().unwrap()),
            s.poison.is_zero().then(|| s.bits.to_u32().unwrap()),
        ));
        simulator.step(f).unwrap();
    }
    assert_eq!(seen, [(None, None), (Some(7), Some(1)), (Some(7), Some(1))]);
}

#[test]
fn edges_of_a_bool_are_defined_right_after_a_reset() {
    let design = lower_source(
        "domain A { clock: aclk, reset: arst_n async low }
        #[top]
        module Top(x: bool @A) -> (r: bool @A, f: bool @A, s: bool @A) {
            r = rose(x);
            f = fell(x);
            s = stable(x);
        }",
    )
    .unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    simulator.set("arst_n", Bits::from_bool(true)).unwrap();
    let mut seen = Vec::new();
    let x = [true, false, true, true, false, true, false];
    for (edge, &level) in x.iter().enumerate() {
        if edge == 4 {
            pulse_a(&mut simulator);
        }
        simulator.set("x", Bits::from_bool(level)).unwrap();
        let mut row = Vec::new();
        for port in ["r", "f", "s"] {
            let value = simulator.peek(port).unwrap();
            assert!(value.poison.is_zero(), "`{port}` at edge {edge}");
            row.push(value.bits.to_u32() == Some(1));
        }
        seen.push(row);
        simulator.step(A).unwrap();
    }
    // Edge 0 and the edge after the pulse are first edges.
    assert_eq!(
        seen,
        [
            [false, false, true],
            [false, true, false],
            [true, false, false],
            [false, false, true],
            [false, false, true],
            [true, false, false],
            [false, true, false],
        ]
    );
}

#[test]
fn a_fifo_may_hold_more_bits_than_a_type() {
    let fifo = |depth: u64| {
        format!(
            "module T(a: std::stream::Stream<u<8>>) -> (y: std::stream::Stream<u<8>>) {{
                y <> std::stream::Fifo::<_, {depth}>(a);
            }}"
        )
    };
    lower_source(&fifo(16384)).unwrap();

    let error = lower_source(&fifo(1 << 25)).unwrap_err();
    assert_eq!(
        error.message,
        "memory `words` holds 33554432 words, more than 16777216"
    );
    let labels: Vec<&str> = error
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(
        labels,
        ["in `Fifo::<u<8>, 33554432, Sys>`, instantiated here"]
    );
}

#[test]
fn a_fifo_reads_its_words_at_the_edge() {
    // A sync read port is what lets synthesis put the words in block RAM.
    let source = "module T(a: std::stream::Stream<u<32>>) -> (y: std::stream::Stream<u<32>>) {
            y <> std::stream::Fifo::<_, 512>(a);
        }";
    let design = lower_source(source).unwrap();
    let fifo = design
        .modules
        .iter()
        .find(|module| module.written.as_str() == "Fifo::<u<32>, 512, Sys>")
        .expect("the design has the `Fifo`");
    let sizes: Vec<(u32, u32)> = fifo
        .memories
        .iter()
        .map(|memory| (memory.width, memory.depth))
        .collect();
    assert_eq!(sizes, [(32, 512)]);
    let kinds: Vec<ReadKind> = fifo
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            NodeKind::MemRead { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [ReadKind::Sync(ReadDuringWrite::New)]);
}

#[test]
fn an_async_fifo_reads_its_words_at_the_edge_of_the_read_domain() {
    // A sync read port in `R` is what lets synthesis put the words in block
    // RAM with two clocks.
    let source = "domain F { clock: fclk }
        module T(a: std::stream::Stream<u<32>>) -> (y: std::stream::Stream<u<32>> @F) {
            y <> std::cdc::AsyncFifo::<_, 512, Sys, F>(a);
        }";
    let design = lower_source(source).unwrap();
    let fifo = design
        .modules
        .iter()
        .find(|module| module.written.as_str() == "AsyncFifo::<u<32>, 512, Sys, F>")
        .expect("the design has the `AsyncFifo`");
    let name = |domain: DomainId| design.domains[domain.0 as usize].name.as_str();
    let sizes: Vec<(u32, u32, &str)> = fifo
        .memories
        .iter()
        .map(|memory| (memory.width, memory.depth, name(memory.domain)))
        .collect();
    assert_eq!(sizes, [(32, 512, "Sys")]);
    let reads: Vec<(ReadKind, &str)> = fifo
        .nodes
        .iter()
        .filter_map(|node| match node.kind {
            NodeKind::MemRead { kind, .. } => Some((kind, name(node.domain?))),
            _ => None,
        })
        .collect();
    assert_eq!(reads, [(ReadKind::Sync(ReadDuringWrite::Old), "F")]);
}

#[test]
fn the_synchronizers_of_std_mark_their_registers_in_the_destination() {
    let source = "domain Fast { clock: fclk, reset: frst sync high }
        #[top]
        module Top(a: bool, b: u<4>) -> (y: bool @Fast, z: u<4> @Fast, c: u<4> @Fast) {
            y = std::cdc::Sync2(a);
            z = std::cdc::SyncBits(b);
            c = std::cdc::GrayCount(b);
        }";
    let design = lower_source(source).unwrap();
    let synchronizers: Vec<&Module> = design
        .modules
        .iter()
        .filter(|module| ["Sync2", "SyncBits", "GrayCount"].contains(&module.declared.as_str()))
        .collect();
    assert_eq!(synchronizers.len(), 3);
    for module in synchronizers {
        let marked: Vec<String> = module
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeKind::Reg { .. }))
            .filter(|node| !node.attributes.is_empty())
            .map(|node| node.name.as_ref().unwrap().to_string())
            .collect();
        assert_eq!(marked, ["first", "second"], "{}", module.written);
        for node in module
            .nodes
            .iter()
            .filter(|node| !node.attributes.is_empty())
        {
            let attribute = &node.attributes[..];
            assert_eq!(attribute.len(), 1);
            assert_eq!(attribute[0].name.as_str(), "ASYNC_REG");
            assert_eq!(attribute[0].value, Some(Param::Str("TRUE".into())));
        }
    }
}
