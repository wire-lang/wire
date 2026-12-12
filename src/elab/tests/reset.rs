use super::*;
use crate::elab::error::{ClockClash, DomainClash, GenericProblem, Valueless};
use crate::ir::Signal;
use crate::sim::Simulator;

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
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

/// The value of `output` before each of `steps` edges of `domain`, with
/// the inputs `set` and the design's resets released.
fn trace(
    source: &str,
    set: &[(&str, u64)],
    domain: DomainId,
    steps: usize,
    output: &str,
) -> Vec<u64> {
    let design = lower_source(source).unwrap().simulation().unwrap();
    let mut simulator = Simulator::new(&design);
    for &(port, value) in set {
        let width = match design
            .top()
            .inputs
            .iter()
            .find(|input| input.name.as_str() == port)
        {
            Some(input) => input.width,
            None => 1,
        };
        simulator.set(port, Bits::from_u64(value, width)).unwrap();
    }
    let mut values = Vec::new();
    for _ in 0..steps {
        values.push(u64::from(
            simulator.peek(output).unwrap().bits.to_u32().unwrap(),
        ));
        simulator.step(domain).unwrap();
    }
    values
}

const FAST: DomainId = DomainId(1);

/// Holds its domain in reset while `idle` is 7: after 7 edges without `kick`.
const WATCHDOG: &str = "module Watchdog(kick: bool) -> (expired: reset @Sys) {
        reg idle: u<3> = 0;
        idle.next = if kick { 0 } else { idle.sat_add(1) };
        expired = idle == 7;
    }";

#[test]
fn a_reset_output_drives_its_domains_reset() {
    let source = format!(
        "{WATCHDOG}
        #[top]
        module Top(kick: bool) -> (c: u<4>) {{
            let w = Watchdog(kick);
            reg count: u<4> = 0;
            count.next = count +% 1;
            c = count;
        }}"
    );
    let design = lower_source(&source).unwrap();
    // The top module gets `Sys`'s reset from `w`, so it has no port for it.
    assert_eq!(design.top().reset_domains(), []);
    assert_eq!(design.top().clocked_domains(), [SYS]);
    let watchdog = design.module(design.top().instances[0].module);
    assert!(watchdog.outputs[0].reset);
    assert!(
        watchdog
            .needs
            .iter()
            .any(|clocking| clocking.signal == Signal::Reset)
    );

    assert_eq!(
        trace(&source, &[("kick", 0)], SYS, 11, "c"),
        [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2]
    );
    assert_eq!(
        trace(&source, &[("kick", 1)], SYS, 10, "c"),
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
    );
}

#[test]
fn a_reset_output_holds_the_level_of_an_active_low_reset() {
    let source = "domain D { clock: dclk, reset: drst_n sync low }
        module Gen(go: bool @D) -> (r: reset @D) {
            #[reset(false)]
            reg seen: bool @D = false;
            seen.next = go;
            r = seen;
        }
        #[top]
        module Top(go: bool @D) -> (y: u<4> @D) {
            let g = Gen(go);
            reg c: u<4> @D = 0;
            c.next = c +% 1;
            y = c;
        }";
    assert_eq!(trace(source, &[("go", 0)], FAST, 4, "y"), [0, 1, 2, 3]);
    assert_eq!(trace(source, &[("go", 1)], FAST, 4, "y"), [0, 1, 0, 0]);

    // A register the reset loads releases it again at the next edge.
    let looped = source.replace("#[reset(false)]", "");
    assert_eq!(
        trace(&looped, &[("go", 1)], FAST, 6, "y"),
        [0, 1, 0, 1, 0, 1]
    );
}

#[test]
fn a_top_level_reset_output_is_the_resets_level() {
    let source = "domain D { clock: dclk, reset: drst_n sync low }
        module Top(go: bool @D) -> (r: reset @D) { r = go; }";
    let design = lower_source(source).unwrap();
    assert!(design.top().outputs[0].reset);
    let mut simulator = Simulator::new(&design);
    simulator.set("go", Bits::from_bool(true)).unwrap();
    assert_eq!(simulator.peek("r").unwrap().bits.to_u32(), Some(0));
    simulator.set("go", Bits::from_bool(false)).unwrap();
    assert_eq!(simulator.peek("r").unwrap().bits.to_u32(), Some(1));
}

#[test]
fn a_reset_output_is_not_a_value_on_an_instance() {
    let source = format!(
        "{WATCHDOG}
        #[top]
        module Top(kick: bool) -> (y: bool) {{ let w = Watchdog(kick); y = w.expired; }}"
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotAValue {
            name: Symbol::from("w.expired"),
            what: Valueless::Clocking("reset"),
        }
    );
    assert_eq!(error_text(&source), "w.expired");
}

#[test]
fn a_reset_output_needs_a_domain_with_a_reset() {
    let source = "domain N { clock: nclk }
        module Gen(go: bool @N) -> (r: reset @N) { r = go; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidDomainSetting {
            setting: Symbol::from("reset"),
            expected: "set for a `reset` port",
        }
    );
    assert_eq!(error_text(source), "reset @N");
    assert_eq!(
        labels(source),
        [("N", "domain `N` has no reset".to_string())]
    );
}

#[test]
fn a_reset_output_is_driven_from_its_domain() {
    let source = "domain D { clock: dclk, reset: drst sync high }
        module Gen(go: bool) -> (r: reset @D) { r = go; }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::DomainMismatch(DomainClash::Driver { .. })
    ));
}

#[test]
fn each_reset_has_one_source() {
    let source = format!(
        "{WATCHDOG}
        #[top]
        module Top(kick: bool) -> () {{ let a = Watchdog(kick); let b = Watchdog(kick); }}"
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleClockSources(ClockClash::Sources("the reset of `Sys`".to_string()))
    );

    // A reset sourced inside an instance can't also come from a port.
    let source = format!(
        "{WATCHDOG}
        module Inner(kick: bool) -> (c: u<4>) {{
            let w = Watchdog(kick);
            reg count: u<4> = 0;
            count.next = count +% 1;
            c = count;
        }}
        #[top]
        module Top(kick: bool) -> (c: u<4>, d: u<4>) {{
            c = Inner(kick);
            reg other: u<4> = 0;
            other.next = other +% 1;
            d = other;
        }}"
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleClockSources(ClockClash::Port("the reset of `Sys`".to_string()))
    );
}

#[test]
fn an_own_reset_holds_its_register_at_once() {
    let source = "module Top(go: bool) -> (a: u<4>, b: u<4>) {
            #[reset(go)]
            reg x: u<4> = 3;
            x.next = x +% 1;
            reg y: u<4> = 3;
            y.next = y +% 1;
            a = x;
            b = y;
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let peek = |simulator: &mut Simulator, port| simulator.peek(port).unwrap().bits.to_u32();
    simulator.set("go", Bits::from_bool(false)).unwrap();
    simulator.set("rst", Bits::from_bool(false)).unwrap();
    simulator.step(SYS).unwrap();
    simulator.step(SYS).unwrap();
    assert_eq!(peek(&mut simulator, "a"), Some(5));

    // It loads its reset value without waiting for an edge.
    simulator.set("go", Bits::from_bool(true)).unwrap();
    assert_eq!(peek(&mut simulator, "a"), Some(3));
    simulator.step(SYS).unwrap();
    assert_eq!(peek(&mut simulator, "a"), Some(3));
    simulator.set("go", Bits::from_bool(false)).unwrap();
    simulator.step(SYS).unwrap();
    assert_eq!(peek(&mut simulator, "a"), Some(4));

    // It ignores its domain's reset.
    simulator.set("rst", Bits::from_bool(true)).unwrap();
    simulator.step(SYS).unwrap();
    assert_eq!(peek(&mut simulator, "a"), Some(5));
    assert_eq!(peek(&mut simulator, "b"), Some(3));
}

#[test]
fn constant_own_resets() {
    let source = "module Top() -> (a: u<4>, b: u<4>) {
            #[reset(false)]
            reg x: u<4> = 3;
            x.next = x +% 1;
            #[reset(true)]
            reg y: u<4> = 3;
            y.next = y +% 1;
            a = x;
            b = y;
        }";
    let design = lower_source(source).unwrap();
    // Neither register needs the domain's reset.
    assert_eq!(design.top().reset_domains(), []);
    let mut simulator = Simulator::new(&design);
    for _ in 0..2 {
        simulator.step(SYS).unwrap();
    }
    assert_eq!(simulator.peek("a").unwrap().bits.to_u32(), Some(5));
    assert_eq!(simulator.peek("b").unwrap().bits.to_u32(), Some(3));
}

#[test]
fn an_own_reset_is_a_bool_of_the_registers_domain() {
    let register = |attribute: &str, ports: &str| {
        format!(
            "domain Fast {{ clock: fclk, reset: frst sync high }}
            module Top({ports}) -> (y: bool) {{
                {attribute}
                reg r: bool = false;
                r.next = !r;
                y = r;
            }}"
        )
    };
    let source = register("#[reset(go)]", "go: u<2>");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::TypeMismatch {
            expected: Ty::Bool,
            actual: Ty::U(2),
        }
    );
    assert_eq!(error_text(&source), "go");

    for attribute in ["#[reset]", "#[reset(go, go)]"] {
        let source = register(attribute, "go: bool");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::InvalidAttributeArguments {
                name: Symbol::from("reset"),
                expected: "one `bool`, the register's own reset",
            }
        );
    }

    let source = register("#[reset(go)]", "go: bool @Fast");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(_)
    ));
    // In a crossing module it may be from another domain.
    let crossing = source.replace("module Top", "#[crossing]\nmodule Top");
    assert!(lower_source(&crossing).is_ok());
}

#[test]
fn own_resets_are_only_for_registers_with_a_reset_value() {
    let sources = [
        "module Top(go: bool, d: bool) -> (y: bool) {
            #[reset(go)]
            reg r: bool;
            r.next = d;
            y = r;
        }",
        "module Top(go: bool, d: bool) -> (y: bool) { #[reset(go)] let k = d; y = k; }",
    ];
    for source in sources {
        assert_eq!(lower_error(source), misplaced("reset"));
        assert_eq!(error_text(source), "reset");
    }

    // In generate branches and loops too.
    let source = "module Top(go: bool) -> (y: [bool; 2]) {
            for i in 0..2 {
                if i == 1 {
                    #[reset(go)]
                    reg r: bool = true;
                    r.next = false;
                    y[i] = r;
                } else {
                    y[i] = go;
                }
            }
        }";
    assert!(lower_source(source).is_ok());
}

#[test]
fn an_async_reset_is_an_or_of_terms() {
    let own = |reset: &str| {
        format!(
            "extern module Pin() -> (p: bool);
            #[top]
            module Top(a: bool, b: u<2>) -> (y: bool) {{
                reg q: bool = false;
                q.next = !q;
                let pin = Pin();
                {reset}
                reg r: bool = false;
                r.next = !r;
                y = r;
            }}"
        )
    };
    for reset in [
        "#[reset(a)]",
        "#[reset(!a)]",
        "#[reset(a || !b[1] | q)]",
        "#[reset(!!a)]",
        "#[reset(pin)]",
        "#[reset(b[0] || pin || false)]",
    ] {
        assert!(lower_source(&own(reset)).is_ok(), "{reset}");
    }

    for (reset, bad) in [
        ("#[reset(a && q)]", "a && q"),
        ("#[reset(b == 3)]", "b == 3"),
        ("#[reset(a || (q && a))]", "q && a"),
        ("#[reset(!(a || q))]", "a || q"),
        ("#[reset(if a { q } else { a })]", "if a { q } else { a }"),
    ] {
        let source = own(reset);
        assert_eq!(lower_error(&source), ElabErrorKind::ResetGlitch, "{reset}");
        assert_eq!(error_text(&source), bad, "{reset}");
        assert_eq!(
            labels(&source),
            [(
                "reg r: bool = false;",
                "the own reset of this register".to_string()
            )]
        );
    }
}

#[test]
fn an_async_reset_is_traced_through_lets_ports_and_instances() {
    // Through a `let` to the value that breaks the rule.
    let source = "module Top(a: bool, b: bool) -> (y: bool) {
            let k = a & b;
            #[reset(k)]
            reg r: bool = false;
            r.next = !r;
            y = r;
        }";
    assert_eq!(error_text(source), "a & b");

    // Into the instance whose output drives it.
    let source = "module And(a: bool, b: bool) -> (y: bool) { y = a && b; }
        module Pass(a: bool) -> (y: bool) { y = a; }
        #[top]
        module Top(a: bool, b: bool) -> (y: bool, z: bool) {
            #[reset(Pass(a))]
            reg fine: bool = false;
            fine.next = !fine;
            #[reset(And(a, b))]
            reg r: bool = false;
            r.next = !r;
            y = r;
            z = fine;
        }";
    assert_eq!(error_text(source), "a && b");

    // Out to the argument of the port that drives it.
    let source = "module Held(go: [bool; 2]) -> (y: bool) {
            #[reset(go[1])]
            reg r: bool = false;
            r.next = !r;
            y = r;
        }
        #[top]
        module Top(a: bool, b: bool) -> (y: bool, z: bool) {
            y = Held([a && b, a]);
            z = Held([a, a && b]);
        }";
    assert_eq!(lower_error(source), ElabErrorKind::ResetGlitch);
    // Only the second bit asserts the reset, so only the second instance fails.
    let span = lower_source(source).unwrap_err().span;
    assert_eq!(&source[span.start as usize..span.end as usize], "a && b");
    assert!(span.start as usize > source.find("z = Held").unwrap());
    assert_eq!(
        labels(source),
        [(
            "reg r: bool = false;",
            "the own reset of this register".to_string()
        )]
    );
}

#[test]
fn a_reset_output_of_an_async_domain_is_an_or_of_terms() {
    let source = "domain A { clock: aclk, reset: arst async high }
        module Gen(go: bool @A, stop: bool @A) -> (r: reset @A) { r = go && !stop; }";
    assert_eq!(lower_error(source), ElabErrorKind::ResetGlitch);
    assert_eq!(error_text(source), "go && !stop");
    assert_eq!(
        labels(source),
        [(
            "r: reset @A",
            "the async reset this output drives".to_string()
        )]
    );

    // A sync reset may be any value.
    let sync = source.replace("async", "sync");
    assert!(lower_source(&sync).is_ok());
}

#[test]
fn a_path_from_a_register_to_its_own_async_reset_is_a_loop() {
    let source = "module Top(d: bool) -> (y: bool) {
            #[reset(r)]
            reg r: bool = false;
            r.next = d;
            y = r;
        }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::CombinationalLoop { .. }
    ));

    // Through a reset output that drives the register's async domain reset.
    let source = "domain A { clock: aclk, reset: arst async high }
        module Gen(go: bool @A) -> (r: reset @A) {
            reg fire: bool @A = false;
            fire.next = go;
            r = fire;
        }
        #[top]
        module Top(go: bool @A) -> () { let g = Gen(go); }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::CombinationalLoop { .. }
    ));
    assert_eq!(error_text(source), "Gen(go)");
    assert_eq!(
        lower_source(source).unwrap_err().message,
        "combinational loop through 1 node"
    );
    assert_eq!(
        labels(source),
        [
            (
                "reg fire: bool @A = false;",
                "`arst` resets this register asynchronously".to_string()
            ),
            ("r: reset @A", "this output drives `arst`".to_string()),
        ]
    );

    // A register outside the instance is a step of the loop.
    let outside = "domain A { clock: aclk, reset: arst async high }
        module Gen(go: bool @A) -> (r: reset @A) { r = go; }
        #[top]
        module Top() -> () {
            reg fire: bool @A = false;
            reg more: bool @A = false;
            fire.next = more;
            more.next = fire;
            Gen(fire);
        }";
    assert_eq!(
        lower_source(outside).unwrap_err().message,
        "combinational loop through 3 nodes"
    );
    assert_eq!(
        labels(outside),
        [
            (
                "reg fire: bool @A = false;",
                "step 2 of the loop".to_string()
            ),
            ("fire", "step 3 of the loop".to_string()),
            ("r: reset @A", "this output drives `arst`".to_string()),
        ]
    );

    // The same with a sync reset is a register's reset value at the next edge.
    let sync = source.replace("async", "sync");
    assert!(lower_source(&sync).is_ok());
}

#[test]
fn a_domains_async_reset_is_a_comptime_bool() {
    let source = "domain A { clock: aclk, reset: arst async high }
        domain N { clock: nclk }
        module Kind<domain D>() -> (y: bool) { y = D.async_reset; }
        module Choose<domain D>(a: bool @D) -> (y: bool @D) {
            if D.async_reset { y = a; } else { y = !a; }
        }
        #[top]
        module Top(a: bool @A, b: bool) -> (y: [bool; 3], z: bool @A, w: bool) {
            y = [Kind::<A>(), Kind::<Sys>(), Kind::<N>()];
            z = Choose(a);
            w = Choose(b);
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("a", Bits::from_bool(true)).unwrap();
    simulator.set("b", Bits::from_bool(true)).unwrap();
    assert_eq!(simulator.peek("y").unwrap().bits.to_u32(), Some(0b001));
    assert_eq!(simulator.peek("z").unwrap().bits.to_u32(), Some(1));
    assert_eq!(simulator.peek("w").unwrap().bits.to_u32(), Some(0));

    let field = "domain A { clock: aclk, reset: arst async high }
        module Top() -> (y: bool) { y = A.clock; }";
    assert_eq!(
        lower_error(field),
        ElabErrorKind::UnknownName("clock".into())
    );
    assert_eq!(error_text(field), "clock");

    let inferred = "module M<domain D>(a: bool @D) -> (y: bool @D) {
            const C: bool = D.async_reset;
            y = a;
        }
        #[top]
        module Top(a: bool) -> (y: bool) { y = M(a); }";
    assert_eq!(
        lower_error(inferred),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::InferredDomain("D".into()))
    );
    assert_eq!(error_text(inferred), "D");
}

#[test]
fn a_domain_named_by_its_path_has_async_reset() {
    let source = "domain A { clock: aclk, reset: arst async high }
        module Top() -> (y: [bool; 2]) {
            const S: bool = std::Sys.async_reset;
            y = [S, root::A.async_reset];
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    assert_eq!(simulator.peek("y").unwrap().bits.to_u32(), Some(0b10));

    let field = "module Top() -> (y: bool) { y = std::Sys.clock; }";
    assert_eq!(
        lower_error(field),
        ElabErrorKind::UnknownName("clock".into())
    );
    assert_eq!(error_text(field), "clock");
}

#[test]
fn a_domains_has_reset_is_a_comptime_bool() {
    let source = "domain A { clock: aclk, reset: arst async high }
        domain N { clock: nclk }
        module Kind<domain D>() -> (y: bool) { y = D.has_reset; }
        module Choose<domain D>(a: bool @D) -> (y: bool @D) {
            if D.has_reset { y = a; } else { y = !a; }
        }
        #[top]
        module Top(a: bool @A, b: bool @N) -> (y: [bool; 4], z: bool @A, w: bool @N) {
            y = [Kind::<A>(), Kind::<Sys>(), Kind::<N>(), root::N.has_reset];
            z = Choose(a);
            w = Choose(b);
        }";
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("a", Bits::from_bool(true)).unwrap();
    simulator.set("b", Bits::from_bool(true)).unwrap();
    assert_eq!(simulator.peek("y").unwrap().bits.to_u32(), Some(0b0011));
    assert_eq!(simulator.peek("z").unwrap().bits.to_u32(), Some(1));
    assert_eq!(simulator.peek("w").unwrap().bits.to_u32(), Some(0));

    let inferred = "module M<domain D>(a: bool @D) -> (y: bool @D) {
            const C: bool = D.has_reset;
            y = a;
        }
        #[top]
        module Top(a: bool) -> (y: bool) { y = M(a); }";
    assert_eq!(
        lower_error(inferred),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::InferredDomain("D".into()))
    );
    assert_eq!(error_text(inferred), "D");
}

/// A memory word that counts the edges where `we` is true and `D` is not
/// in reset.
const GATED: &str = "module Gated<domain D>(we: bool @D) -> (y: u<8> @D) {
        #[read(async)]
        mem m: [u<8>; 1] @D = [0];
        comb {
            if we && !D.in_reset {
                m.write(0, m.read(0) +% 1);
            }
        }
        y = m.read(0);
    }";

#[test]
fn in_reset_is_whether_the_reset_is_asserted() {
    let source = "domain A { clock: aclk, reset: arst_n async low }
        domain N { clock: nclk }
        #[top]
        module Top() -> (y: bool, z: bool @A, w: bool @N) {
            y = Sys.in_reset;
            z = root::A.in_reset;
            w = N.in_reset;
        }";
    let design = lower_source(source).unwrap();
    // Reading a reset needs it, and uses no clock.
    assert_eq!(design.top().reset_domains(), [SYS, DomainId(1)]);
    assert_eq!(design.top().clocked_domains(), []);

    let mut simulator = Simulator::new(&design);
    let peek = |simulator: &mut Simulator, port: &str| {
        let value = simulator.peek(port).unwrap();
        assert!(value.is_defined());
        value.bits.to_u32().unwrap()
    };
    assert_eq!(peek(&mut simulator, "y"), 0);
    assert_eq!(peek(&mut simulator, "z"), 0);
    assert_eq!(peek(&mut simulator, "w"), 0);

    // It follows a sync reset at once too, and reads true whatever the polarity.
    simulator.set("rst", Bits::from_bool(true)).unwrap();
    simulator.set("arst_n", Bits::from_bool(false)).unwrap();
    assert_eq!(peek(&mut simulator, "y"), 1);
    assert_eq!(peek(&mut simulator, "z"), 1);
    assert_eq!(peek(&mut simulator, "w"), 0);

    simulator.set("rst", Bits::from_bool(false)).unwrap();
    simulator.set("arst_n", Bits::from_bool(true)).unwrap();
    assert_eq!(peek(&mut simulator, "y"), 0);
    assert_eq!(peek(&mut simulator, "z"), 0);
}

#[test]
fn in_reset_is_in_its_domain() {
    let source = "domain A { clock: aclk, reset: arst async high }
        module Top() -> (y: bool @A) { y = Sys.in_reset; }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::DomainMismatch { .. }
    ));

    // Without a reset it is a constant, which has no domain.
    let constant = "domain N { clock: nclk }
        module Top() -> (y: bool) { y = N.in_reset; }";
    let design = lower_source(constant).unwrap();
    assert_eq!(design.top().reset_domains(), []);
}

#[test]
fn in_reset_is_not_a_compile_time_value() {
    let source = "module Top() -> (y: bool) { const C: bool = Sys.in_reset; y = C; }";
    assert!(matches!(lower_error(source), ElabErrorKind::NotComptime(_)));
    assert_eq!(error_text(source), "Sys.in_reset");

    let field = "module Top() -> (y: bool) { y = Sys.reset; }";
    assert_eq!(
        lower_error(field),
        ElabErrorKind::UnknownName("reset".into())
    );
}

#[test]
fn a_write_under_in_reset_waits_for_the_reset() {
    let source = format!(
        "{GATED}
        #[top]
        module Top(we: bool) -> (y: u<8>) {{ y = Gated(we); }}"
    );
    let design = lower_source(&source).unwrap();
    // The memory alone needs no reset. Reading the reset does.
    assert_eq!(design.top().reset_domains(), [SYS]);

    let mut simulator = Simulator::new(&design);
    simulator.set("we", Bits::from_bool(true)).unwrap();
    simulator.set("rst", Bits::from_bool(true)).unwrap();
    let mut values = Vec::new();
    for step in 0..6 {
        if step == 3 {
            simulator.set("rst", Bits::from_bool(false)).unwrap();
        }
        values.push(simulator.peek("y").unwrap().bits.to_u32().unwrap());
        simulator.step(SYS).unwrap();
    }
    assert_eq!(values, [0, 0, 0, 0, 1, 2]);

    // In a domain without a reset, the write is never held off.
    let free = format!(
        "{GATED}
        domain N {{ clock: nclk }}
        #[top]
        module Top(we: bool @N) -> (y: u<8> @N) {{ y = Gated(we); }}"
    );
    assert_eq!(lower_source(&free).unwrap().top().reset_domains(), []);
    assert_eq!(trace(&free, &[("we", 1)], DomainId(1), 3, "y"), [0, 1, 2]);
}

#[test]
fn in_reset_follows_a_reset_the_design_drives() {
    let source = format!(
        "{WATCHDOG}
        {GATED}
        #[top]
        module Top(kick: bool) -> (r: bool, y: u<8>) {{
            let w = Watchdog(kick);
            r = Sys.in_reset;
            y = Gated(true);
        }}"
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(design.top().reset_domains(), []);
    // The watchdog expires at edge 7 and resets itself at the next one.
    assert_eq!(
        trace(&source, &[("kick", 0)], SYS, 10, "r"),
        [0, 0, 0, 0, 0, 0, 0, 1, 0, 0]
    );
    assert_eq!(
        trace(&source, &[("kick", 0)], SYS, 10, "y"),
        [0, 1, 2, 3, 4, 5, 6, 7, 7, 8]
    );
}

#[test]
fn a_reset_that_reads_itself_is_a_loop() {
    let source = "module Hold() -> (r: reset @Sys) { r = Sys.in_reset; }
        #[top]
        module Top() -> (y: bool) {
            let h = Hold();
            reg q: bool = false;
            q.next = !q;
            y = q;
        }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::CombinationalLoop { .. }
    ));
    assert_eq!(error_text(source), "Hold()");
}

#[test]
fn only_an_async_reset_is_a_term_of_an_async_reset() {
    let source = "domain A { clock: aclk, reset: arst_n async low }
        module Top(d: bool @A) -> (y: bool @A) {
            #[reset(A.in_reset || d_seen)]
            reg r: bool @A = false;
            reg d_seen: bool @A;
            d_seen.next = d;
            r.next = true;
            y = r;
        }";
    assert!(lower_source(source).is_ok());

    // Any logic may drive a sync reset.
    let sync = "module Top() -> (y: bool) {
            #[reset(Sys.in_reset)]
            reg r: bool = false;
            r.next = true;
            y = r;
        }";
    assert_eq!(lower_error(sync), ElabErrorKind::ResetGlitch);
    assert_eq!(error_text(sync), "Sys.in_reset");
}

#[test]
fn an_async_reset_is_traced_through_an_array_repeat() {
    let module = |element: &str| {
        format!(
            "module Top(a: bool, b: bool) -> (y: bool) {{
                let copies = [{element}; 3];
                #[reset(copies[2])]
                reg r: bool = false;
                r.next = !r;
                y = r;
            }}"
        )
    };

    lower_source(&module("a")).unwrap();

    let glitching = module("a & b");
    assert_eq!(lower_error(&glitching), ElabErrorKind::ResetGlitch);
    assert_eq!(error_text(&glitching), "a & b");
}
