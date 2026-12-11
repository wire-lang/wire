use super::*;
use crate::elab::error::{ClockClash, DirectionProblem, GenericProblem, ModelProblem, Valueless};
use crate::ir::{Extern, Param};
use crate::sim::Simulator;

/// Two domains and a PLL that sources both clocks, one fed back.
const PLL: &str = r#"
    domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }
    domain Fb { clock: clk_fb, period_ps: 10_000 }

    #[name("PLLE2_BASE"), params(MULT = 10)]
    extern module Pll(
        #[name("CLKIN1")] clk_in: in clock @Sys,
        #[name("CLKFBIN")] fb_in: in clock @Fb,
    ) -> (
        #[name("CLKOUT0")] clk_out: out clock @Pix,
        #[name("CLKFBOUT")] fb_out: out clock @Fb,
        #[name("LOCKED")] locked: out bool,
    );"#;

/// `Pix`, and an oscillator that sources its clock and reset.
const OSC: &str = "
    domain Pix { clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }
    extern module Osc() -> (clk: out clock @Pix, rst: out reset @Pix);
    module Count() -> (count: out u<4> @Pix) {
        reg c: u<4> @Pix = 0;
        c.next = c +% 1;
        count = c;
    }";

const PIX: DomainId = DomainId(1);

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

/// The extern module of `design` that messages name `written`.
fn extern_module<'d>(design: &'d Design, written: &str) -> (&'d Module, &'d Extern) {
    design
        .modules
        .iter()
        .find_map(|module| {
            let definition = module.as_extern()?;
            (definition.written.as_str() == written).then_some((module, definition))
        })
        .expect("the extern module is elaborated")
}

/// `items` and an extern module `Ip` with `attributes` and `ports`, which
/// top module `Top` instantiates as `ip`.
fn instantiated(items: &str, attributes: &str, ports: &str) -> String {
    format!(
        "{items}
        {attributes}
        extern module Ip{ports};
        #[top]
        module Top(a: in u<8>, b: in u<8>) -> (y: out u<8>) {{ y = Ip(a, b); }}"
    )
}

/// The parameters of `Ip` in a file with `items`, given by `params`.
fn params(items: &str, params: &str) -> Vec<(Symbol, Param)> {
    let attribute = format!("#[params({params})]");
    let source = instantiated(
        items,
        &attribute,
        "(a: in u<8>, b: in u<8>) -> (y: out u<8>)",
    );
    let design = lower_source(&source).unwrap();
    extern_module(&design, "Ip").1.params.clone()
}

#[test]
fn an_extern_module_is_a_black_box_with_external_names() {
    let source = format!(
        "{PLL}
        #[top]
        module Top() -> (count: out u<4> @Pix, locked: out bool) {{
            let pll = Pll();
            locked = pll.locked;
            reg c: u<4> @Pix = 0;
            c.next = c +% 1;
            count = c;
        }}"
    );
    let design = lower_source(&source).unwrap();
    let (pll, definition) = extern_module(&design, "Pll");
    assert_eq!(definition.name.as_str(), "PLLE2_BASE");
    assert_eq!(
        definition.params,
        [(Symbol::from("MULT"), Param::Int(10.into()))]
    );
    let clocks: Vec<(&str, bool)> = definition
        .clocks
        .iter()
        .map(|clock| (clock.name.as_str(), clock.output))
        .collect();
    assert_eq!(
        clocks,
        [
            ("CLKIN1", false),
            ("CLKFBIN", false),
            ("CLKOUT0", true),
            ("CLKFBOUT", true)
        ]
    );
    assert_eq!(pll.outputs[0].name.as_str(), "LOCKED");
    assert_eq!(pll.outputs[0].driver, None);
    assert!(pll.nodes.is_empty() && pll.instances.is_empty());
    assert!(definition.model.is_none());

    // The PLL needs `Sys`'s clock and its own feedback clock. `Top` sources
    // `Pix`'s clock and `Fb`'s, so its ports are `Sys`'s clock and `Pix`'s reset.
    let top = design.top();
    assert_eq!(top.sources.len(), 2);
    assert_eq!(top.clocked_domains(), [SYS]);
    assert_eq!(top.reset_domains(), [PIX]);
}

#[test]
fn external_names_default_to_the_item_and_its_ports() {
    let source = instantiated("", "", "(a: in u<8>, b: in u<8>) -> (y: out u<8>)");
    let design = lower_source(&source).unwrap();
    let (ip, definition) = extern_module(&design, "Ip");
    assert_eq!(definition.name.as_str(), "Ip");
    assert!(definition.params.is_empty());
    assert_eq!(ip.inputs[1].name.as_str(), "b");
    assert_eq!(ip.outputs[0].name.as_str(), "y");
    // Without a model, every output reads every input.
    assert_eq!(ip.summary, [vec![0, 1]]);

    let source = instantiated(
        "",
        r#"#[name("ip_core")]"#,
        "(a: in u<8>, b: in u<8>) -> (y: out u<8>)",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(extern_module(&design, "Ip").1.name.as_str(), "ip_core");
}

#[test]
fn parameters_are_compile_time_values() {
    let items = "const BIG: int = 1 << 40;
        const INIT: u<8> = 42;
        const OFF: s<4> = -3;";
    let found = params(
        items,
        r#"N = 7, BIG = BIG, NEG = -BIG, ON = true, MODE = "fast", INIT = INIT, OFF = OFF"#,
    );
    let int = |value: i64| Param::Int(value.into());
    let expected = [
        ("N", int(7)),
        ("BIG", int(1 << 40)),
        ("NEG", int(-(1 << 40))),
        ("ON", Param::Bool(true)),
        ("MODE", Param::Str("fast".into())),
        (
            "INIT",
            Param::Constant {
                bits: Bits::from_u64(42, 8),
                signed: false,
            },
        ),
        (
            "OFF",
            Param::Constant {
                bits: Bits::from_u64(0b1101, 4),
                signed: true,
            },
        ),
    ];
    let expected: Vec<(Symbol, Param)> = expected
        .into_iter()
        .map(|(name, value)| (Symbol::from(name), value))
        .collect();
    assert_eq!(found, expected);

    // Parameters see the extern module's generic parameters.
    let source = "#[params(WIDTH = W * 2)]
        extern module Ip<const W: uint>(a: in u<W>) -> (y: out u<W>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>) { y = Ip(a); }";
    let design = lower_source(source).unwrap();
    let (_, definition) = extern_module(&design, "Ip::<8>");
    assert_eq!(
        definition.params,
        [(Symbol::from("WIDTH"), Param::Int(16.into()))]
    );

    // A parameter value may be a compile-time call.
    let found = params(
        "fn double(const n: uint) -> uint { n * 2 }",
        "DEPTH = double(4)",
    );
    assert_eq!(found, [(Symbol::from("DEPTH"), Param::Int(8.into()))]);
}

#[test]
fn a_reserved_external_name_is_reserved() {
    let ports = "(a: in u<8>, b: in u<8>) -> (y: out u<8>)";
    for (attributes, name) in [
        (r#"#[name("randomize")]"#, "randomize"),
        (r#"#[name("std")]"#, "std"),
    ] {
        let source = instantiated("", attributes, ports);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::ReservedName(Symbol::from(name))
        );
        assert_eq!(error_text(&source), format!("\"{name}\""));
    }
    let source = instantiated(
        "",
        "",
        r#"(#[name("semaphore")] a: in u<8>, b: in u<8>) -> (y: out u<8>)"#,
    );
    assert_eq!(error_text(&source), "\"semaphore\"");
}

#[test]
fn invalid_name_and_params_attributes() {
    let ports = "(a: in u<8>, b: in u<8>) -> (y: out u<8>)";
    let invalid = |attributes: &str| {
        let source = instantiated("struct P { x: u<2> }", attributes, ports);
        lower_error(&source)
    };
    let expected = |kind: ElabErrorKind, name: &str| match kind {
        ElabErrorKind::InvalidAttributeArguments { name: found, .. } => found.as_str() == name,
        _ => false,
    };
    for (attributes, name) in [
        (r#"#[params(A = [1, 2])]"#, "params"),
        (r#"#[params(A = P { x: 1 })]"#, "params"),
        (r#"#[params(A)]"#, "params"),
        (r#"#[params]"#, "params"),
        (r#"#[params()]"#, "params"),
        (r#"#[name("1x")]"#, "name"),
        (r#"#[name("a b")]"#, "name"),
        (r#"#[name(5)]"#, "name"),
        (r#"#[name]"#, "name"),
        (r#"#[name("a", "b")]"#, "name"),
        (r#"#[name(n = "a")]"#, "name"),
    ] {
        assert!(expected(invalid(attributes), name), "{attributes}");
    }
    assert_eq!(
        invalid(r#"#[params(A = 1, A = 2)]"#),
        ElabErrorKind::DuplicateName("A".into())
    );
    assert_eq!(
        invalid(r#"#[name("a"), name("b")]"#),
        ElabErrorKind::DuplicateName("name".into())
    );

    let renamed = |port: &str| {
        let source = instantiated(
            "interface I { v: out bool }",
            "",
            &format!("({port}, b: in u<8>) -> (y: out u<8>)"),
        );
        lower_error(&source)
    };
    assert!(expected(renamed(r#"#[name("x y")] a: in u<8>"#), "name"));
    assert!(expected(renamed(r#"#[name] a: in u<8>"#), "name"));
    assert_eq!(
        renamed(r#"#[name("b")] a: in u<8>"#),
        ElabErrorKind::DuplicateName("b".into())
    );
    let source = "interface I { v: out bool }
        extern module Ip(#[name(\"x\")] s: in I) -> ();
        #[top]
        module Top(s: in I) -> () { Ip(s); }";
    let design = lower_source(source).unwrap();
    assert_eq!(design.modules[0].inputs[0].name.as_str(), "x_v");
}

#[test]
fn attributes_are_checked_where_they_are_written() {
    let source = "interface I { #[name(\"x\")] v: out bool }
        #[top]
        module Top(a: in bool) -> (y: out bool) { y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownName("name".into())
    );

    let source = "#[top, params(A = 1)]
        module Top(a: in bool) -> (y: out bool) { y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownName("params".into())
    );

    let source = "extern module Ip(#[params(A = 1)] a: in bool) -> ();
        #[top]
        module Top(a: in bool) -> () { Ip(a); }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownName("params".into())
    );

    let source = instantiated("", "#[top]", "(a: in u<8>, b: in u<8>) -> (y: out u<8>)");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnknownName("top".into())
    );

    let source = "extern module Ip(#[sim(M)] a: in bool) -> ();
        #[top]
        module Top(a: in bool) -> () { Ip(a); }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownName("sim".into())
    );
}

#[test]
fn an_external_name_may_not_be_an_emitted_modules() {
    let source = instantiated(
        "module Helper(a: in u<8>) -> (y: out u<8>) { y = a; }",
        r#"#[name("Top")]"#,
        "(a: in u<8>, b: in u<8>) -> (y: out u<8>)",
    );
    assert_eq!(error_text(&source), "\"Top\"");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("Top".into())
    );
    assert_eq!(
        labels(&source),
        [(
            "Top",
            "module `Top` is emitted under the same name".to_string()
        )]
    );

    // A generic module with two instances is named by its mangled name.
    let source = "
        module Delay<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }
        #[name(\"Delay__W_8\")]
        extern module Ip(a: in u<8>) -> (y: out u<8>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>, w: out u<4>) {
            y = Ip(a);
            z = Delay(a);
            w = Delay::<4>(a[3:0]);
        }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName("Delay__W_8".into())
    );
    assert_eq!(
        labels(source),
        [(
            "Delay",
            "module `Delay::<8>` is emitted under the same name".to_string()
        )]
    );

    // A model nothing else instantiates is not emitted.
    let source = instantiated(
        "module Model(a: in u<8>, b: in u<8>) -> (y: out u<8>) { y = a; }",
        r#"#[name("Model"), sim(Model)]"#,
        "(a: in u<8>, b: in u<8>) -> (y: out u<8>)",
    );
    lower_source(&source).unwrap();
}

#[test]
fn clock_inputs_take_no_argument() {
    let ports = "(clk: in clock, a: in u<8>, rst: in reset, b: in u<8>) -> (y: out u<8>)";
    let source = instantiated("", "", ports);
    let design = lower_source(&source).unwrap();
    let (ip, definition) = extern_module(&design, "Ip");
    assert_eq!(ip.inputs.len(), 2);
    assert_eq!(definition.clocks.len(), 2);
    // `Top` needs `Sys`'s clock and reset for the instance.
    assert_eq!(design.top().clocked_domains(), [SYS]);
    assert_eq!(design.top().reset_domains(), [SYS]);

    let source = "extern module Ip(clk: in clock, a: in u<8>) -> (y: out u<8>);
        #[top]
        module Top(a: in u<8>, c: in bool) -> (y: out u<8>) { y = Ip(clk: c, a: a); }";
    assert_eq!(error_text(source), "clk");
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownInput {
            module: "Ip".into(),
            port: "clk".into()
        }
    );
    assert_eq!(
        labels(source),
        [(
            "clk",
            "`clk` is connected to its domain's clock and takes no argument".to_string()
        )]
    );
    let label = lower_source(source).unwrap_err().labels[0].0;
    assert!((label.start as usize) < source.find("#[top]").unwrap());
}

#[test]
fn clock_and_reset_outputs_are_not_values() {
    let source = format!(
        "{PLL}
        #[top]
        module Top() -> (y: out bool) {{ let pll = Pll(); y = pll.clk_out; }}"
    );
    assert_eq!(error_text(&source), "pll.clk_out");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotAValue {
            name: "pll.clk_out".into(),
            what: Valueless::Clocking("clock")
        }
    );

    let source = "domain Pix { clock: clk_pix, period_ps: 40_000 }
        extern module Osc() -> (clk: out clock @Pix);
        #[top]
        module Top() -> (y: out bool) { y = Osc(); }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::NotAValue {
            what: Valueless::Clocking("clock"),
            ..
        }
    ));
}

#[test]
fn clock_and_reset_are_only_extern_port_types() {
    let source = "#[top]
        module Top(c: in clock) -> (y: out bool) { y = true; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::NotPackable("clock".into())
    );

    // A normal module's `clock` input still takes an argument, so `b` binds `W`.
    let source = "module Inner<const W: uint>(c: in clock, a: in u<W>) -> (y: out u<W>) { y = a; }
        #[top]
        module Top(a: in u<8>, b: in u<4>) -> (y: out bool) { let i = Inner(a, b); y = true; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::NotPackable("clock".into())
    );
    assert_eq!(
        labels(source),
        [("Inner", "in `Inner::<4>`, instantiated here".to_string())]
    );

    let source = "#[top]
        module Top(a: in bool) -> (y: out bool) { let r: reset = a; y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::NotPackable("reset".into())
    );

    let source = "struct S { c: clock }
        #[top]
        module Top(a: in S) -> (y: out bool) { y = true; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::NotPackable("clock".into())
    );

    let source = "struct clock { a: bool }
        #[top]
        module Top(a: in bool) -> (y: out bool) { y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName("clock".into())
    );
}

#[test]
fn a_reset_port_needs_a_domain_with_a_reset() {
    let source = format!(
        "{PLL}
        extern module Ip(r: in reset @Fb) -> ();
        #[top]
        module Top() -> () {{ Ip(); }}"
    );
    assert_eq!(error_text(&source), "reset @Fb");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::InvalidDomainSetting { setting, .. } if setting.as_str() == "reset"
    ));
}

#[test]
fn a_sourced_clock_feeds_the_module_and_its_instances() {
    // `Count` has ports for `Pix`'s clock and reset, which `Top` sources.
    let source = format!(
        "{OSC}
        #[top]
        module Top() -> (count: out u<4> @Pix) {{
            let osc = Osc();
            count = Count();
        }}"
    );
    let design = lower_source(&source).unwrap();
    let top = design.top();
    assert_eq!(top.needs.len(), 2);
    assert_eq!(top.sources.len(), 2);
    assert_eq!(top.clock_ports().count(), 0);

    // A PLL's feedback loops from one of its outputs to one of its inputs.
    let source = format!(
        "{PLL}
        #[top]
        module Top() -> (locked: out bool) {{ locked = Pll().locked; }}"
    );
    lower_source(&source).unwrap();
}

#[test]
fn each_clock_and_reset_has_one_source() {
    let source = format!(
        "{OSC}
        #[top]
        module Top() -> () {{ let a = Osc(); let b = Osc(); }}"
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleClockSources(ClockClash::Sources("the clock of `Pix`".into()))
    );

    // Two outputs of one extern module are two sources.
    let source = "domain Pix { clock: clk_pix, period_ps: 40_000 }
        extern module Osc() -> (a: out clock @Pix, b: out clock @Pix);
        #[top]
        module Top() -> () { let osc = Osc(); }";
    assert_eq!(error_text(source), "clock @Pix");
    assert_eq!(
        lower_error(source),
        ElabErrorKind::MultipleClockSources(ClockClash::Sources("the clock of `Pix`".into()))
    );

    // Two instances of a module that sources a clock are two sources.
    let source = format!(
        "{OSC}
        module Gen() -> () {{ let osc = Osc(); }}
        #[top]
        module Top() -> () {{ let a = Gen(); let b = Gen(); }}"
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::MultipleClockSources(ClockClash::Sources(_))
    ));

    // What an instance sources is available only inside it.
    let source = format!(
        "{OSC}
        module Gen() -> () {{ let osc = Osc(); }}
        #[top]
        module Top() -> (count: out u<4> @Pix) {{ let g = Gen(); count = Count(); }}"
    );
    assert_eq!(error_text(&source), "Count()");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleClockSources(ClockClash::Port("the clock of `Pix`".into()))
    );
}

#[test]
fn sourced_clock_names_clash_with_data_ports() {
    let source = format!(
        "{OSC}
        #[top]
        module Top(clk_pix: in bool) -> (count: out u<4> @Pix) {{
            let osc = Osc();
            count = Count();
        }}"
    );
    assert_eq!(error_text(&source), "clk_pix");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("clk_pix".into())
    );
}

/// The model `MODEL` for an extern module `Ip` with `ports`.
fn modelled(model: &str, ports: &str) -> String {
    instantiated(model, "#[sim(Model)]", ports)
}

const IP_PORTS: &str = "(a: in u<8>, b: in u<8>) -> (y: out u<8>)";

#[test]
fn a_model_stands_for_an_extern_module_in_simulation() {
    let source = modelled(
        "module Model(b: in u<8>, a: in u<8>) -> (y: out u<8>) { y = a -% b; }",
        IP_PORTS,
    );
    let design = lower_source(&source).unwrap();
    let (ip, definition) = extern_module(&design, "Ip");
    let model = definition.model.as_ref().unwrap();
    assert_eq!(model.inputs, [1, 0]);
    assert_eq!(model.outputs, [0]);
    assert_eq!(ip.summary, [vec![0, 1]]);

    let simulated = design.simulation().unwrap();
    assert_eq!(simulated.top().instances[0].module, model.module);
    let mut simulator = Simulator::new(&simulated);
    simulator.set("a", Bits::from_u64(9, 8)).unwrap();
    simulator.set("b", Bits::from_u64(2, 8)).unwrap();
    assert_eq!(simulator.peek("y").unwrap().bits.to_u32(), Some(7));
}

#[test]
fn a_models_generic_arguments_see_the_extern_modules_parameters() {
    let source = "module Model<const W: uint, const K: uint = 1>(a: in u<W>) -> (y: out u<W>) {
            y = a +% K;
        }
        #[sim(Model::<W>)]
        extern module Ip<const W: uint>(a: in u<W>) -> (y: out u<W>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>) { y = Ip(a); }";
    let design = lower_source(source).unwrap().simulation().unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("a", Bits::from_u64(4, 8)).unwrap();
    assert_eq!(simulator.peek("y").unwrap().bits.to_u32(), Some(5));

    let source = "module Model<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }
        #[sim(Model)]
        extern module Ip<const W: uint>(a: in u<W>) -> (y: out u<W>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>) { y = Ip(a); }";
    assert_eq!(error_text(source), "Model");
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing("W".into()))
    );

    let source = "module Model<domain D>(a: in u<8> @D) -> (y: out u<8> @D) { y = a; }
        #[sim(Model)]
        extern module Ip(a: in u<8>) -> (y: out u<8>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>) { y = Ip(a); }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing("D".into()))
    );
}

#[test]
fn a_model_must_match_its_extern_module() {
    let incompatible = |model: &str, ports: &str| match lower_error(&modelled(model, ports)) {
        ElabErrorKind::IncompatibleSimModel(problem) => *problem,
        other => panic!("expected IncompatibleSimModel, found {other:?}"),
    };

    assert_eq!(
        incompatible(
            "module Model(a: in u<8>) -> (y: out u<8>) { y = a; }",
            IP_PORTS
        ),
        ModelProblem::MissingPort {
            model: "Model".into(),
            port: "b".into(),
            input: true
        }
    );
    assert_eq!(
        incompatible(
            "module Model(a: in u<8>, b: in u<8>, c: in u<8>) -> (y: out u<8>) { y = a; }",
            IP_PORTS
        ),
        ModelProblem::ExtraPort {
            model: "Model".into(),
            port: "c".into()
        }
    );
    assert!(matches!(
        incompatible(
            "module Model(a: in u<8>, b: in u<7>) -> (y: out u<8>) { y = a; }",
            IP_PORTS
        ),
        ModelProblem::PortType { port, .. } if port.as_str() == "b"
    ));
    assert_eq!(
        incompatible(
            "domain Fast { clock: fclk }
            module Model(a: in u<8>, b: in u<8> @Fast) -> (y: out u<8>) { y = a; }",
            IP_PORTS
        ),
        ModelProblem::PortDomain {
            port: "b".into(),
            expected: "Sys".into(),
            found: "Fast".into()
        }
    );
    assert_eq!(
        incompatible(
            "module Model(a: in u<8>, b: in u<8>) -> (y: out u<8>) {
                reg r: u<8> = 0;
                r.next = a;
                y = r;
            }",
            "(clk: in clock, a: in u<8>, b: in u<8>) -> (y: out u<8>)"
        ),
        ModelProblem::Needs {
            model: "Model".into(),
            what: "the reset of `Sys`".into()
        }
    );

    // A register without a reset value needs only the clock.
    let source = modelled(
        "module Model(a: in u<8>, b: in u<8>) -> (y: out u<8>) {
            reg r: u<8>;
            r.next = a;
            y = r;
        }",
        "(clk: in clock, a: in u<8>, b: in u<8>) -> (y: out u<8>)",
    );
    assert!(lower_source(&source).is_ok());

    let source = instantiated("", "#[sim(Ip)]", IP_PORTS);
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::IncompatibleSimModel(Box::new(ModelProblem::Extern("Ip".into())))
    );
    let source = instantiated(
        "pipeline p(a: u<8>, b: u<8>) -> u<8> latency 0 { a }",
        "#[sim(p)]",
        IP_PORTS,
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::IncompatibleSimModel(Box::new(ModelProblem::Pipeline("p".into())))
    );
    let source = instantiated(
        "#[test(cycles = 1)] module T() -> () {}",
        "#[sim(T)]",
        IP_PORTS,
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::InvalidTest(_)
    ));
    let source = instantiated("", "#[sim(Nowhere)]", IP_PORTS);
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnknownName("Nowhere".into())
    );
}

#[test]
fn a_model_is_elaborated_with_its_extern_module() {
    let source = modelled(
        "module Model(a: in u<8>, b: in u<8>) -> (y: out u<8>) {}",
        IP_PORTS,
    );
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::UndrivenSignal("y".into()));
    let sites: Vec<&str> = error
        .labels
        .iter()
        .map(|(span, _)| &source[span.start as usize..span.end as usize])
        .collect();
    assert_eq!(sites, ["Model", "Ip"]);
}

#[test]
fn an_extern_modules_paths_are_its_models() {
    let looped = |model: &str| {
        let source = format!(
            "{model}
            extern module Ip(clk: in clock, rst: in reset, a: in u<8>) -> (y: out u<8>);
            #[top]
            module Top() -> (y: out u<8>) {{ let ip = Ip(a: ip.y); y = ip.y; }}"
        );
        lower_source(&source).err().map(|error| error.kind)
    };
    let looped_with = |model: &str| {
        looped(&format!(
            "{model}
            #[sim(Model)]"
        ))
    };
    assert!(matches!(
        looped(""),
        Some(ElabErrorKind::CombinationalLoop { .. })
    ));
    assert!(matches!(
        looped_with("module Model(a: in u<8>) -> (y: out u<8>) { y = a; }"),
        Some(ElabErrorKind::CombinationalLoop { .. })
    ));
    assert_eq!(
        looped_with(
            "module Model(a: in u<8>) -> (y: out u<8>) {
                reg r: u<8> = 0;
                r.next = a +% 1;
                y = r;
            }"
        ),
        None
    );
}

#[test]
fn simulating_an_extern_module_needs_a_model() {
    let source = instantiated("", "", IP_PORTS);
    let design = lower_source(&source).unwrap();
    let missing = design.simulation().unwrap_err();
    assert_eq!(missing.module.as_str(), "Ip");
    assert_eq!(
        &source[missing.span.start as usize..missing.span.end as usize],
        "Ip(a, b)"
    );
}

#[test]
fn a_sourced_clock_ticks_at_its_period_in_simulation() {
    // `Osc` has no data outputs, so it needs no model.
    let source = format!(
        "{OSC}
        #[top]
        module Top() -> (count: out u<4> @Pix) {{ let osc = Osc(); count = Count(); }}"
    );
    let design = lower_source(&source).unwrap().simulation().unwrap();
    assert!(
        design
            .top()
            .instances
            .iter()
            .all(|instance| { design.module(instance.module).as_extern().is_none() })
    );
    let mut simulator = Simulator::new(&design);
    assert_eq!(simulator.next_edge(), Some((0, vec![PIX])));
    simulator.step(PIX).unwrap();
    assert_eq!(simulator.next_edge(), Some((40_000, vec![PIX])));
    simulator.step(PIX).unwrap();
    assert_eq!(simulator.peek("count").unwrap().bits.to_u32(), Some(2));

    // Its reset is set by name, like a top-level one.
    simulator.set("rst_pix", Bits::from_bool(true)).unwrap();
    simulator.step(PIX).unwrap();
    assert_eq!(simulator.peek("count").unwrap().bits.to_u32(), Some(0));
}

/// `Pix`, a power-on reset generator `Por` for it with `model`, and a top
/// module that counts in `Pix`.
fn por(model: &str, ports: &str) -> String {
    format!(
        "domain Pix {{ clock: clk_pix, reset: rst_pix sync high, period_ps: 40_000 }}
        {model}
        #[sim(Model)]
        extern module Por{ports};
        #[top]
        module Top() -> (count: out u<4> @Pix) {{
            let por = Por();
            reg c: u<4> @Pix = 0;
            c.next = c +% 1;
            count = c;
        }}"
    )
}

const POR_PORTS: &str = "(clk: in clock @Pix) -> (rst: out reset @Pix)";

/// A model of `Por` that holds `Pix` in reset for three edges.
const POR_MODEL: &str = "module Model() -> (rst: out reset @Pix) {
        #[reset(false)]
        reg n: u<2> @Pix = 0;
        n.next = if n == 3 { 3 } else { n +% 1 };
        rst = n != 3;
    }";

#[test]
fn a_models_reset_output_drives_the_extern_modules_reset() {
    let source = por(POR_MODEL, POR_PORTS);
    let design = lower_source(&source).unwrap().simulation().unwrap();
    let mut simulator = Simulator::new(&design);
    let mut counts = Vec::new();
    for _ in 0..6 {
        counts.push(simulator.peek("count").unwrap().bits.to_u32().unwrap());
        simulator.step(PIX).unwrap();
    }
    assert_eq!(counts, [0, 0, 0, 0, 1, 2]);
    // The model drives it, so the simulator has no input for it.
    assert!(simulator.set("rst_pix", Bits::from_bool(true)).is_err());
}

#[test]
fn a_models_reset_outputs_match_the_extern_modules() {
    let incompatible = |model: &str, ports: &str| match lower_error(&por(model, ports)) {
        ElabErrorKind::IncompatibleSimModel(problem) => *problem,
        other => panic!("expected IncompatibleSimModel, found {other:?}"),
    };

    // A reset output the extern module doesn't have.
    let source = por(POR_MODEL, "(clk: in clock @Pix) -> ()");
    assert_eq!(
        incompatible(POR_MODEL, "(clk: in clock @Pix) -> ()"),
        ModelProblem::ExtraPort {
            model: "Model".into(),
            port: "rst".into()
        }
    );
    assert_eq!(labels(&source)[0].0, "rst");

    // In another domain.
    assert_eq!(
        incompatible(
            "module Model() -> (rst: out reset @Sys) { rst = false; }",
            POR_PORTS
        ),
        ModelProblem::PortDomain {
            port: "rst".into(),
            expected: "Pix".into(),
            found: "Sys".into()
        }
    );

    // A reset output for a data output, and a data output for a reset one.
    let problem = incompatible(POR_MODEL, "(clk: in clock @Pix) -> (rst: out bool @Pix)");
    assert_eq!(
        problem,
        ModelProblem::ResetPort {
            port: "rst".into(),
            model: true
        }
    );
    assert_eq!(
        problem.to_string(),
        "`rst` of the model is a `reset` output, but the extern module's is not"
    );
    let problem = incompatible(
        "module Model() -> (rst: out bool @Pix) { rst = false; }",
        POR_PORTS,
    );
    assert_eq!(
        problem,
        ModelProblem::ResetPort {
            port: "rst".into(),
            model: false
        }
    );
    assert_eq!(
        problem.to_string(),
        "`rst` of the extern module is a `reset` output, but the model's is not"
    );

    // A model may leave a reset output out: the simulator drives it.
    let source = por("module Model() -> () {}", POR_PORTS);
    let design = lower_source(&source).unwrap().simulation().unwrap();
    let mut simulator = Simulator::new(&design);
    simulator.set("rst_pix", Bits::from_bool(false)).unwrap();
    simulator.step(PIX).unwrap();
    assert_eq!(simulator.peek("count").unwrap().bits.to_u32(), Some(1));
}

/// A top module with `inout` port `pad` and `body`, and an extern module
/// `Io` with an `inout` port `io`.
fn inout_program(pad: &str, body: &str) -> String {
    format!(
        "extern module Io(a: in bool, io: inout u<2>) -> (y: out bool);
        #[top]
        module Top(a: in bool, pad: {pad}) -> (y: out bool) {{ {body} }}"
    )
}

#[test]
fn inout_ports_connect_the_top_module_to_extern_modules() {
    let source = inout_program("inout u<2>", "y = Io(a, pad);");
    let design = lower_source(&source).unwrap();
    let top = design.top();
    assert_eq!(top.inouts.len(), 1);
    assert_eq!(top.instances[0].inouts, [0]);
    assert_eq!(extern_module(&design, "Io").0.inouts[0].width, 2);
    // The simulator doesn't see it.
    assert!(lower_source(&inout_program("inout u<2>", "y = a;")).is_ok());
}

#[test]
fn invalid_inout_ports() {
    let direction = |pad: &str, body: &str| match lower_error(&inout_program(pad, body)) {
        ElabErrorKind::InvalidDirection(problem) => problem,
        other => panic!("expected InvalidDirection, found {other:?}"),
    };
    assert_eq!(
        direction("inout u<2> @Sys", "y = a;"),
        DirectionProblem::Domain("pad".into())
    );
    assert_eq!(
        direction("inout s<2>", "y = a;"),
        DirectionProblem::Type {
            port: "pad".into(),
            found: "s<2>".into()
        }
    );
    assert_eq!(
        direction("in u<2>", "y = Io(a, pad);"),
        DirectionProblem::Argument("Io.io".into())
    );

    let source = "extern module Io(c: inout clock) -> ();
        #[top]
        module Top() -> () {}";
    let found = lower_source(source);
    assert!(
        found.is_ok(),
        "an extern module that is never instantiated isn't checked"
    );
    let source = "extern module Io(c: inout clock) -> ();
        #[top]
        module Top(pad: inout bool) -> () { Io(pad); }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidDirection(DirectionProblem::Type {
            port: "c".into(),
            found: "clock".into()
        })
    );

    let source = "module Pads(pad: inout bool) -> () {}
        #[top]
        module Top() -> () { Pads(); }";
    assert_eq!(error_text(source), "inout");
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidDirection(DirectionProblem::Instantiated {
            module: "Pads".into(),
            port: "pad".into()
        })
    );
}

#[test]
fn an_inout_argument_has_the_ports_type_and_binds_nothing() {
    let source = inout_program("inout bool", "y = Io(a, pad);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(2),
            actual: Ty::Bool
        }
    );
    assert_eq!(error_text(&source), "pad");

    let generic = |io: &str| {
        format!(
            "extern module Io<const W: uint>(io: inout u<W>) -> ();
            #[top]
            module Top(pad: inout u<2>) -> () {{ {io}(pad); }}"
        )
    };
    assert!(lower_source(&generic("Io::<2>")).is_ok());
    assert_eq!(
        lower_error(&generic("Io")),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Uninferred("W".into()))
    );
}

#[test]
fn an_inout_port_is_connected_once_and_is_not_a_value() {
    let source = inout_program("inout u<2>", "y = Io(a, pad) && Io(a, pad);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleDrivers("pad".into())
    );

    let not_a_value = |body: &str| {
        let source = inout_program("inout u<2>", body);
        (lower_error(&source), error_text(&source).to_owned())
    };
    let expected = ElabErrorKind::NotAValue {
        name: "pad".into(),
        what: Valueless::Inout,
    };
    assert_eq!(not_a_value("y = pad[0];"), (expected.clone(), "pad".into()));
    assert_eq!(not_a_value("pad = 0; y = a;"), (expected, "pad".into()));
    assert!(matches!(
        not_a_value("let io = Io(a, pad); y = io.io[0];").0,
        ElabErrorKind::NotAValue {
            what: Valueless::Inout,
            ..
        }
    ));
}

#[test]
fn interface_ports_of_extern_modules_flatten() {
    let source = "interface Stream { valid: out bool, data: out u<4> }
        module Model(s: in Stream) -> (y: out u<4>) { y = if s.valid { s.data } else { 0 }; }
        #[sim(Model)]
        extern module Ip(s: in Stream) -> (y: out u<4>);
        #[top]
        module Top(s: in Stream) -> (y: out u<4>) { y = Ip(s); }";
    let design = lower_source(source).unwrap();
    let (ip, definition) = extern_module(&design, "Ip");
    let names: Vec<&str> = ip.inputs.iter().map(|port| port.name.as_str()).collect();
    assert_eq!(names, ["s_valid", "s_data"]);
    assert_eq!(definition.model.as_ref().unwrap().inputs, [0, 1]);

    let mut simulator = Simulator::new(&design.simulation().unwrap());
    simulator.set("s_valid", Bits::from_bool(true)).unwrap();
    simulator.set("s_data", Bits::from_u64(9, 4)).unwrap();
    assert_eq!(simulator.peek("y").unwrap().bits.to_u32(), Some(9));
}

#[test]
fn an_extern_modules_clock_domain_is_inferred_from_its_data() {
    let source = "domain Fast { clock: fclk, reset: frst sync high, period_ps: 5_000 }
        extern module Flop<domain D>(clk: in clock @D, d: in bool @D) -> (q: out bool @D);
        #[top]
        module Top(a: in bool @Fast) -> (y: out bool @Fast) { y = Flop(a); }";
    let design = lower_source(source).unwrap();
    let (_, definition) = extern_module(&design, "Flop::<Fast>");
    assert_eq!(definition.clocks[0].clocking.domain, DomainId(1));
    assert_eq!(design.top().clocked_domains(), [DomainId(1)]);
    assert!(design.top().reset_domains().is_empty());
}
