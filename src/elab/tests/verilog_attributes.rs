use super::*;
use crate::elab::error::{Unemitted, VerilogAttributeProblem};
use crate::ir::{Attribute, Param};

const STREAM: &str = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }";

/// `items` and a top module `Top` with inputs `a` and `b`, output `y`,
/// and `body`.
fn program(items: &str, body: &str) -> String {
    format!(
        "{items}
        #[top]
        module Top(a: u<8>, b: u<8>) -> (y: u<8>) {{ {body} }}"
    )
}

/// The source text the error's span covers.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The error `source` fails with, rendered.
fn message(source: &str) -> String {
    lower_source(source).unwrap_err().to_string()
}

/// `attributes` as Verilog prints them, without values' types.
fn printed(attributes: &[Attribute]) -> Vec<String> {
    attributes
        .iter()
        .map(|attribute| match &attribute.value {
            None => attribute.name.to_string(),
            Some(Param::Str(text)) => format!("{} = {text:?}", attribute.name),
            Some(Param::Int(value)) => format!("{} = {value}", attribute.name),
            Some(Param::Bool(value)) => format!("{} = {value}", attribute.name),
            Some(Param::Constant { bits, .. }) => {
                format!("{} = {}", attribute.name, bits.to_biguint())
            }
        })
        .collect()
}

/// The attributes of the node of `module` named `name`.
fn node_attributes(module: &Module, name: &str) -> Vec<String> {
    let node = module
        .nodes
        .iter()
        .find(|node| {
            node.name
                .as_ref()
                .is_some_and(|named| named.as_str() == name)
        })
        .expect("a node of that name");
    printed(&node.attributes)
}

fn rejected(name: &str) -> ElabErrorKind {
    ElabErrorKind::RejectedVerilogAttribute(VerilogAttributeProblem::Rejected(Symbol::from(name)))
}

#[test]
fn a_register_takes_its_attributes_in_order() {
    let source = program(
        "const DEPTH: uint = 3; const FIVE: u<4> = 5;",
        r#"#[verilog(ASYNC_REG = "TRUE", keep, max_fanout = 16, on = true, w = FIVE, d = DEPTH)]
        reg r: u<8> = 0;
        r.next = a;
        y = r;"#,
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        node_attributes(design.top(), "r"),
        [
            "ASYNC_REG = \"TRUE\"",
            "keep",
            "max_fanout = 16",
            "on = true",
            "w = 5",
            "d = 3"
        ]
    );
}

#[test]
fn a_let_gives_its_attributes_to_each_signal_it_declares() {
    let source = program(
        STREAM,
        r#"#[verilog(keep)]
        let s = a +% b;
        #[verilog(mark_debug = "true")]
        let (p, q) = (a, b);
        #[verilog(keep)]
        let v: u<8>;
        v = q;
        #[verilog(dont_touch = "true")]
        let bus: Stream<u<8>>;
        bus.valid = true;
        bus.ready = true;
        bus.data = a;
        y = s ^ p ^ v ^ bus.data;"#,
    );
    let design = lower_source(&source).unwrap();
    let top = design.top();
    assert_eq!(node_attributes(top, "s"), ["keep"]);
    assert_eq!(node_attributes(top, "p"), ["mark_debug = \"true\""]);
    assert_eq!(node_attributes(top, "q"), ["mark_debug = \"true\""]);
    assert_eq!(node_attributes(top, "v"), ["keep"]);
    for field in ["bus_valid", "bus_ready", "bus_data"] {
        assert_eq!(node_attributes(top, field), ["dont_touch = \"true\""]);
    }
}

#[test]
fn a_let_that_instantiates_gives_its_attributes_to_the_instance() {
    let source = program(
        "module Inc(x: u<8>) -> (y: u<8>) { y = x +% 1; }",
        r#"#[verilog(keep_hierarchy = "yes")]
        let i = Inc(a);
        y = i;"#,
    );
    let design = lower_source(&source).unwrap();
    let top = design.top();
    assert_eq!(
        printed(&top.instances[0].attributes),
        ["keep_hierarchy = \"yes\""]
    );
    assert!(top.nodes.iter().all(|node| node.attributes.is_empty()));
}

#[test]
fn a_memory_takes_its_attributes() {
    let source = program(
        "",
        r#"#[verilog(ram_style = "block")]
        mem m: [u<8>; 4];
        m.write(a.trunc::<2>(), b);
        y = m.read(b.trunc::<2>());"#,
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        printed(&design.top().memories[0].attributes),
        ["ram_style = \"block\""]
    );
}

#[test]
fn a_port_gives_its_attributes_to_each_flattened_port() {
    let source = format!(
        r#"{STREAM}
        #[top]
        module Top(#[verilog(mark_debug = "true")] a: u<8>, s: Stream<u<8>>) -> (
            #[verilog(keep)] y: u<8>,
            #[verilog(keep = 1)] m: Stream<u<8>>,
        ) {{
            y = a;
            m <> s;
        }}"#
    );
    let design = lower_source(&source).unwrap();
    let top = design.top();
    let inputs: Vec<(String, Vec<String>)> = top
        .inputs
        .iter()
        .map(|port| (port.name.to_string(), printed(&port.attributes)))
        .collect();
    assert_eq!(
        inputs,
        [
            ("a".to_string(), vec!["mark_debug = \"true\"".to_string()]),
            ("s_valid".to_string(), vec![]),
            ("s_data".to_string(), vec![]),
            ("m_ready".to_string(), vec!["keep = 1".to_string()]),
        ]
    );
    let outputs: Vec<(String, Vec<String>)> = top
        .outputs
        .iter()
        .map(|port| (port.name.to_string(), printed(&port.attributes)))
        .collect();
    assert_eq!(
        outputs,
        [
            ("s_ready".to_string(), vec![]),
            ("y".to_string(), vec!["keep".to_string()]),
            ("m_valid".to_string(), vec!["keep = 1".to_string()]),
            ("m_data".to_string(), vec!["keep = 1".to_string()]),
        ]
    );
}

#[test]
fn an_inout_port_takes_its_attributes() {
    let source = r#"extern module Io(a: bool, io: inout u<2>) -> (y: bool);
        #[top]
        module Top(a: bool, #[verilog(keep)] pad: inout u<2>) -> (y: bool) { y = Io(a, pad); }"#;
    let design = lower_source(source).unwrap();
    assert_eq!(printed(&design.top().inouts[0].attributes), ["keep"]);
}

#[test]
fn a_module_and_a_pipeline_take_their_attributes() {
    let source = r#"
        #[verilog(keep_hierarchy = "yes", width = W)]
        module Delay<const W: uint>(x: u<W>) -> (y: u<W>) {
            reg r: u<W> = 0;
            r.next = x;
            y = r;
        }
        #[verilog(keep_hierarchy = "no")]
        pipeline inc(x: u<8>) -> u<8> latency 1 { stage; x +% 1 }
        #[top]
        #[verilog(top_level = "yes")]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            y = Delay::<8>(a);
            z = inc(a);
        }"#;
    let design = lower_source(source).unwrap();
    let attributes = |written: &str| {
        let module = design
            .modules
            .iter()
            .find(|module| module.written.as_str() == written)
            .expect("the module exists");
        printed(&module.attributes)
    };
    assert_eq!(
        attributes("Delay::<8>"),
        ["keep_hierarchy = \"yes\"", "width = 8"]
    );
    assert_eq!(attributes("inc"), ["keep_hierarchy = \"no\""]);
    assert_eq!(attributes("Top"), ["top_level = \"yes\""]);
}

#[test]
fn each_iteration_of_a_loop_takes_the_attributes() {
    let source = program(
        "",
        r#"for i in 0..2 {
            #[verilog(ASYNC_REG = "TRUE")]
            reg r: u<8> = 0;
            r.next = a;
        }
        y = b;"#,
    );
    let design = lower_source(&source).unwrap();
    let registers: Vec<Vec<String>> = design
        .top()
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Reg { .. }))
        .map(|node| printed(&node.attributes))
        .collect();
    assert_eq!(registers.len(), 2);
    assert!(
        registers
            .iter()
            .all(|attributes| attributes == &["ASYNC_REG = \"TRUE\""])
    );
}

#[test]
fn verilog_without_arguments_or_with_another_form_is_invalid() {
    for attribute in [
        "#[verilog]",
        "#[verilog()]",
        "#[verilog(1)]",
        "#[verilog(\"keep\")]",
        "#[verilog(a::b)]",
        "#[verilog(keep = [1, 2])]",
    ] {
        let source = program(
            "",
            &format!("{attribute} reg r: u<8> = 0; r.next = a; y = r;"),
        );
        let kind = lower_error(&source);
        assert!(
            matches!(kind, ElabErrorKind::InvalidAttributeArguments { .. }),
            "{attribute}: {kind:?}"
        );
        let written = &attribute[2..attribute.len() - 1];
        assert_eq!(error_text(&source), written, "{attribute}");
    }
}

#[test]
fn a_keyword_is_no_attribute_name() {
    let source = program(
        "",
        "#[verilog(wire = 1)] reg r: u<8> = 0; r.next = a; y = r;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::RejectedVerilogAttribute(VerilogAttributeProblem::Keyword(Symbol::from(
            "wire"
        )))
    );
    assert_eq!(error_text(&source), "wire");
    let kind: &str = (&lower_error(&source)).into();
    assert_eq!(kind, "InvalidAttributeArguments");
}

#[test]
fn names_that_change_the_hardware_are_rejected_in_any_case() {
    for name in [
        "blackbox",
        "whitebox",
        "lib_whitebox",
        "black_box",
        "abc9_box",
        "abc9_flop",
        "abc9_lut",
        "top",
        "init",
        "nosync",
        "anyconst",
        "anyseq",
        "allconst",
        "allseq",
        "no_rw_check",
        "onehot",
    ] {
        let on_register = program(
            "",
            &format!("#[verilog({name})] reg r: u<8> = 0; r.next = a; y = r;"),
        );
        assert_eq!(lower_error(&on_register), rejected(name), "{name}");
        assert_eq!(error_text(&on_register), name);

        let upper = name.to_ascii_uppercase();
        let on_module =
            format!("#[verilog({upper} = 1)] module Top(a: u<8>) -> (y: u<8>) {{ y = a; }}");
        assert_eq!(lower_error(&on_module), rejected(&upper), "{upper}");
    }
    let source = program(
        "",
        "#[verilog(init = 0)] reg r: u<8> = 0; r.next = a; y = r;",
    );
    assert_eq!(
        message(&source),
        "`#[verilog]` does not take `init`, which makes a synthesis tool build other hardware \
         than the design describes"
    );
}

#[test]
fn a_value_that_promises_no_read_during_write_is_rejected() {
    for value in [r#""no_rw_check""#, r#""block, NO_RW_CHECK""#] {
        for name in ["ram_style", "syn_ramstyle", "ramstyle", "note"] {
            let source = program(
                "",
                &format!(
                    "#[verilog({name} = {value})] mem m: [u<8>; 4]; m.write(a.trunc::<2>(), b); y = m.read(b.trunc::<2>());"
                ),
            );
            assert_eq!(
                lower_error(&source),
                ElabErrorKind::RejectedVerilogAttribute(VerilogAttributeProblem::RejectedValue),
                "{name} = {value}"
            );
            assert_eq!(error_text(&source), value);
        }
    }
    let through_constant = program(
        r#"const STYLE: str = "no_rw_check";"#,
        "#[verilog(ram_style = STYLE)] mem m: [u<8>; 4]; m.write(a.trunc::<2>(), b); y = m.read(b.trunc::<2>());",
    );
    assert_eq!(error_text(&through_constant), "STYLE");
    assert_eq!(
        message(&through_constant),
        "`#[verilog]` takes no value that contains `no_rw_check`, which makes a synthesis tool \
         build other hardware than the design describes"
    );
    let kind: &str = (&lower_error(&through_constant)).into();
    assert_eq!(kind, "InvalidAttributeArguments");
}

#[test]
fn a_let_that_binds_no_name_is_unemitted() {
    for pattern in ["_", "(_, _)"] {
        let source = program(
            "",
            &format!("#[verilog(keep)] let {pattern} = (a, b); y = a;"),
        );
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::UnemittedAttribute(Unemitted::Let),
            "{pattern}"
        );
        assert_eq!(error_text(&source), "verilog(keep)");
        let failure = lower_source(&source).unwrap_err();
        let (at, label) = &failure.labels[0];
        assert_eq!(&source[at.start as usize..at.end as usize], pattern);
        assert_eq!(label, "this pattern binds no name");
    }
    let source = program("", "#[verilog(keep)] let _ = a; y = a;");
    assert_eq!(
        message(&source),
        "this `let` declares no signal, so nothing carries its attributes"
    );
    // A wildcard beside a name leaves the name to carry them.
    let partial = program("", "#[verilog(keep)] let (p, _) = (a, b); y = p;");
    assert!(lower_source(&partial).is_ok());
}

#[test]
fn an_attribute_given_twice_is_a_duplicate() {
    let source = program(
        "",
        "#[verilog(keep, KEEP = 1)] reg r: u<8> = 0; r.next = a; y = r;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName(Symbol::from("KEEP"))
    );
    assert_eq!(error_text(&source), "KEEP");

    let twice = program(
        "",
        "#[verilog(keep)] #[verilog(dont_touch)] reg r: u<8> = 0; r.next = a; y = r;",
    );
    assert_eq!(
        lower_error(&twice),
        ElabErrorKind::DuplicateName(Symbol::from("verilog"))
    );
    let memory = program(
        "",
        "#[verilog(keep)] #[verilog(dont_touch)] mem m: [u<8>; 2] = [1, 2]; y = m.read(a.trunc::<1>());",
    );
    assert_eq!(
        lower_error(&memory),
        ElabErrorKind::DuplicateName(Symbol::from("verilog"))
    );
}

#[test]
fn verilog_is_defined_only_on_modules_ports_and_module_statements() {
    let cases = [
        "extern module E(x: u<8>) -> (y: u<8>); #[verilog(keep)] extern module F(x: u<8>) -> (y: u<8>);",
        "extern module E(#[verilog(keep)] x: u<8>) -> (y: u<8>);",
        "#[verilog(keep)] struct S { a: bool }",
        "interface I { #[verilog(keep)] a: out bool }",
        "#[verilog(keep)] fn f(x: u<8>) -> u<8> { x }",
        "#[verilog(keep)] const C: uint = 1;",
    ];
    for items in cases {
        let source = program(items, "y = a;");
        let kind = lower_source(&source)
            .map(|_| ())
            .map_err(|failure| failure.kind);
        assert_eq!(kind, Err(misplaced("verilog")), "{items}");
    }
    // A struct's fields are checked where it is used.
    let on_field = program(
        "struct S { #[verilog(keep)] a: bool }",
        "let s = S { a: true }; y = if s.a { a } else { b };",
    );
    assert_eq!(lower_error(&on_field), misplaced("verilog"));
    let in_pipeline = program(
        "pipeline p(x: u<8>) -> u<8> latency 0 { #[verilog(keep)] let z = x; z }",
        "y = p(a);",
    );
    assert_eq!(lower_error(&in_pipeline), misplaced("verilog"));
    // A function's body is checked where it is called.
    let in_function = program(
        "fn f(x: u<8>) -> u<8> { #[verilog(keep)] let z = x; z }",
        "y = f(a);",
    );
    assert_eq!(lower_error(&in_function), misplaced("verilog"));
    let in_comb = program("", "comb { #[verilog(keep)] let z = a; y = z; }");
    assert_eq!(lower_error(&in_comb), misplaced("verilog"));
    let on_const = program("", "#[verilog(keep)] const C: u<8> = 1; y = a +% C;");
    assert_eq!(lower_error(&on_const), misplaced("verilog"));
}

#[test]
fn a_memory_with_attributes_and_nothing_in_it_is_unemitted() {
    let source = program(
        "",
        r#"#[verilog(ram_style = "block")]
        mem m: [u<8>; 4];
        y = m.read(a.trunc::<2>());"#,
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnemittedAttribute(Unemitted::Memory(Symbol::from("m")))
    );
    assert_eq!(error_text(&source), r#"verilog(ram_style = "block")"#);
    let failure = lower_source(&source).unwrap_err();
    let (at, label) = &failure.labels[0];
    assert_eq!(&source[at.start as usize..at.end as usize], "m");
    assert_eq!(label, "this memory is never written");
    assert_eq!(
        message(&source),
        "memory `m` has no write port and no contents, so the Verilog output does not declare \
         it and nothing carries its attributes"
    );

    // Contents alone are enough.
    let filled = program(
        "",
        r#"#[verilog(rom_style = "block")]
        mem m: [u<8>; 2] = [1, 2];
        y = m.read(a.trunc::<1>());"#,
    );
    assert!(lower_source(&filled).is_ok());
}
