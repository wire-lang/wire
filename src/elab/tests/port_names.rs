use super::*;

const STREAM: &str = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }";

const AXIS: &str = r#"#[name(valid = "tvalid", ready = "tready", data = "tdata")]"#;

/// A file with `STREAM`, `items` and a top module `Top` with `ports` and `body`.
fn program(items: &str, ports: &str, body: &str) -> String {
    format!(
        "{STREAM}
        {items}
        #[top]
        module Top{ports} {{ {body} }}"
    )
}

/// The source text the error's span covers.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

fn names(ports: impl Iterator<Item = String>) -> Vec<String> {
    ports.collect()
}

fn inputs(design: &Design) -> Vec<String> {
    names(design.top().inputs.iter().map(|port| port.name.to_string()))
}

fn outputs(design: &Design) -> Vec<String> {
    names(
        design
            .top()
            .outputs
            .iter()
            .map(|port| port.name.to_string()),
    )
}

#[test]
fn field_names_replace_their_part_of_the_flattened_names() {
    let ports = format!("({AXIS} s_axis: in Stream<u<8>>) -> ({AXIS} m_axis: out Stream<u<8>>)");
    let source = program("", &ports, "m_axis <> s_axis;");
    let design = lower_source(&source).unwrap();
    assert_eq!(
        inputs(&design),
        ["s_axis_tvalid", "s_axis_tdata", "m_axis_tready"]
    );
    assert_eq!(
        outputs(&design),
        ["s_axis_tready", "m_axis_tvalid", "m_axis_tdata"]
    );
}

#[test]
fn a_name_replaces_the_port_name() {
    let source = program(
        "interface Bus { addr: out u<4>, rdata: in u<8> }",
        r#"(#[name("mem")] bus: out Bus, #[name("mem_x")] x: in u<8>) -> (#[name("out")] y: out u<8>)"#,
        "bus.addr = 1; y = bus.rdata +% x;",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(inputs(&design), ["mem_rdata", "mem_x"]);
    assert_eq!(outputs(&design), ["mem_addr", "out"]);
}

#[test]
fn a_name_and_field_names_combine() {
    let source = program(
        "",
        r#"(#[name("s_axis", data = "tdata")] s: in Stream<u<8>>) -> (y: out u<8>)"#,
        "s.ready = true; y = s.data;",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(inputs(&design), ["s_axis_valid", "s_axis_tdata"]);
    assert_eq!(outputs(&design), ["s_axis_ready", "y"]);
}

#[test]
fn a_renamed_field_of_interface_type_renames_a_prefix() {
    let source = program(
        "interface Bus { req: Stream<u<4>> }",
        r#"(#[name(req = "rq")] bus: in Bus) -> (y: out u<4>)"#,
        "bus.req.ready = true; y = bus.req.data;",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(inputs(&design), ["bus_rq_valid", "bus_rq_data"]);
    assert_eq!(outputs(&design), ["bus_rq_ready", "y"]);
}

#[test]
fn renamed_ports_of_an_instance_connect() {
    let source = program(
        &format!(
            "module Sink({AXIS} src: in Stream<u<8>>) -> (y: out u<8>) {{
                src.ready = true;
                y = if src.valid {{ src.data }} else {{ 0 }};
            }}"
        ),
        "(s: in Stream<u<8>>) -> (y: out u<8>)",
        "y = Sink(s);",
    );
    // Inputs: s.valid, s.data. Outputs: s.ready, y.
    assert_eq!(simulate(&source, &[1, 7]), [1, 7]);
    let design = lower_source(&source).unwrap();
    let sink = &design.modules[0];
    assert_eq!(sink.inputs[0].name.as_str(), "src_tvalid");
}

#[test]
fn messages_name_a_renamed_port_as_written() {
    let source = program("", &format!("({AXIS} s: in Stream<u<8>>) -> ()"), "");
    let error = lower_source(&source).unwrap_err();
    assert_eq!(error.kind, ElabErrorKind::UndrivenSignal("s.ready".into()));
}

#[test]
fn a_renamed_reset_output_and_inout_port() {
    let source = r#"use std::Sys;
        #[top]
        module Top(#[name("pad")] p: inout u<4>) -> (#[name("rst_out")] r: out reset @Sys) {
            r = false;
        }"#;
    let design = lower_source(source).unwrap();
    assert_eq!(outputs(&design), ["rst_out"]);
    assert_eq!(design.top().inouts[0].name.as_str(), "pad");
}

#[test]
fn port_names_are_identifiers_after_at_most_one_name() {
    let invalid = |attribute: &str| {
        let source = program(
            "",
            &format!("({attribute} s: in Stream<u<8>>) -> ()"),
            "s.ready = true;",
        );
        match lower_error(&source) {
            ElabErrorKind::InvalidAttributeArguments { name, .. } => name.as_str() == "name",
            _ => false,
        }
    };
    for attribute in [
        r#"#[name]"#,
        r#"#[name()]"#,
        r#"#[name("a b")]"#,
        r#"#[name(5)]"#,
        r#"#[name("a", "b")]"#,
        r#"#[name(valid = "v", "a")]"#,
        r#"#[name(valid = "1v")]"#,
    ] {
        assert!(invalid(attribute), "{attribute}");
    }

    let source = program("", r#"(#[name(v = "w")] x: in u<8>) -> ()"#, "");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::InvalidAttributeArguments { .. }
    ));
}

#[test]
fn a_reserved_port_name_is_reserved() {
    for (attribute, name) in [
        (r#"#[name("super")] x: in u<8>"#, "super"),
        (r#"#[name("process")] s: in Stream<u<8>>"#, "process"),
        (
            r#"#[name(valid = "mailbox")] s: in Stream<u<8>>"#,
            "mailbox",
        ),
    ] {
        let source = program("", &format!("({attribute}) -> ()"), "");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::ReservedName(Symbol::from(name)),
            "{attribute}"
        );
        assert_eq!(error_text(&source), format!("\"{name}\""));
    }
}

#[test]
fn a_field_the_interface_lacks_is_unknown() {
    let source = program(
        "",
        r#"(#[name(tvalid = "v")] s: in Stream<u<8>>) -> ()"#,
        "s.ready = true;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnknownName("tvalid".into())
    );
    assert_eq!(error_text(&source), "tvalid");
}

#[test]
fn a_field_named_twice_is_a_duplicate() {
    let source = program(
        "",
        r#"(#[name(valid = "a", valid = "b")] s: in Stream<u<8>>) -> ()"#,
        "s.ready = true;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("valid".into())
    );
    assert_eq!(error_text(&source), "valid");
}

#[test]
fn flattened_names_stay_unique() {
    let source = program(
        "",
        r#"(#[name(valid = "data")] s: in Stream<u<8>>) -> ()"#,
        "s.ready = true;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("s_data".into())
    );

    let source = program(
        "",
        r#"(#[name("x_valid")] a: in bool, x: in Stream<u<8>>) -> ()"#,
        "x.ready = a;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("x_valid".into())
    );
    assert_eq!(error_text(&source), "x");
}

#[test]
fn a_pinned_name_may_not_take_a_renamed_port() {
    let source = program(
        "",
        r#"(#[name("p")] a: in u<8>) -> (y: out u<8>)"#,
        r#"#[name("p")] let w = a; y = w;"#,
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("p".into())
    );
}

#[test]
fn a_domain_error_names_a_renamed_output_as_written() {
    let source = r#"domain Fast { clock: fclk }
        #[top]
        module Top(a: in u<8> @Fast) -> (#[name("arr")] y: out [u<8>; 2]) {
            y[0] = a;
            y[1] = 0;
        }"#;
    let error = lower_source(source).unwrap_err();
    assert!(matches!(error.kind, ElabErrorKind::DomainMismatch { .. }));
    let labels: Vec<&str> = error
        .labels
        .iter()
        .map(|(_, message)| message.as_str())
        .collect();
    assert_eq!(labels, ["`y` is in domain `Sys`"]);
}

#[test]
fn a_renamed_port_may_not_take_a_clock_name() {
    let source = r#"domain D { clock: c2 }
        #[top]
        module Top(#[name("c2")] x: in bool) -> (y: out bool @D) {
            reg r: bool @D = false;
            r.next = !r;
            y = r;
        }"#;
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName("c2".into())
    );
    assert_eq!(error_text(source), r#""c2""#);
}

#[test]
fn a_pinned_name_may_not_take_a_renamed_inout_port() {
    let source = r#"#[top]
        module Top(#[name("pad")] p: inout u<4>) -> (y: out bool) {
            #[name("pad")] let w = true;
            y = w;
        }"#;
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName("pad".into())
    );
}
