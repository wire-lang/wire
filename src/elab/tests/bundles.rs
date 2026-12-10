use super::*;
use crate::elab::error::DirectionProblem;

const STREAM: &str = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }";

const SINK: &str = "module Sink(src: in Stream<u<8>>) -> (y: out u<8>) {
    src.ready = true;
    y = if src.valid { src.data } else { 0 };
}";

/// A file with `STREAM`, `SINK`, `items` and a top module `Top` with `ports` and `body`.
fn program(items: &str, ports: &str, body: &str) -> String {
    format!(
        "{STREAM}
        {SINK}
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

/// The names of the top module's signals, in node order.
fn signal_names(design: &Design) -> Vec<String> {
    design
        .top()
        .nodes
        .iter()
        .filter_map(|node| node.name.as_ref().map(|name| name.to_string()))
        .collect()
}

#[test]
fn a_bundle_is_the_argument_of_an_interface_input() {
    let source = program(
        "",
        "(a: in u<8>, en: in bool) -> (y: out u<8>, taken: out bool)",
        "let s: Stream<u<8>>;
        s.valid = en;
        s.data = a;
        y = Sink(s);
        taken = s.valid && s.ready;",
    );
    assert_eq!(simulate(&source, &[5, 1]), [5, 1]);
    assert_eq!(simulate(&source, &[5, 0]), [0, 0]);
    let design = lower_source(&source).unwrap();
    let names = signal_names(&design);
    for name in ["s_valid", "s_ready", "s_data"] {
        assert!(
            names.iter().any(|found| found == name),
            "{name} in {names:?}"
        );
    }
}

#[test]
fn a_bundle_connects_to_ports_on_either_side() {
    // An input port drives the bundle, the bundle drives an output port.
    let source = program(
        "",
        "(src: in Stream<u<8>>) -> (dst: out Stream<u<8>>)",
        "let mid: Stream<u<8>>; mid <> src; dst <> mid;",
    );
    // Inputs: src.valid, src.data, dst.ready. Outputs: src.ready, dst.valid, dst.data.
    assert_eq!(simulate(&source, &[1, 9, 1]), [1, 1, 9]);

    let source = program(
        "",
        "(src: in Stream<u<8>>) -> (dst: out Stream<u<8>>)",
        "let mid: flip Stream<u<8>>; src <> mid; mid <> dst;",
    );
    assert_eq!(simulate(&source, &[0, 3, 1]), [1, 0, 3]);
}

#[test]
fn a_bundle_connects_to_an_instance_output() {
    let source = program(
        "module Gen(x: in u<8>) -> (dst: out Stream<u<8>>) { dst.valid = true; dst.data = x; }",
        "(a: in u<8>) -> (y: out u<8>)",
        "let s: Stream<u<8>>; s <> Gen(a); y = Sink(s);",
    );
    assert_eq!(simulate(&source, &[4]), [4]);
}

#[test]
fn bundle_fields_are_driven_in_comb_blocks() {
    let source = program(
        "",
        "(a: in u<8>) -> (y: out u<8>)",
        "let s: Stream<u<8>>;
        comb { s.valid = a != 0; s.data = a; }
        y = Sink(s);",
    );
    assert_eq!(simulate(&source, &[6]), [6]);
}

#[test]
fn nested_bundles_and_domain_arguments() {
    let source = program(
        "domain Fast { clock: fclk }
        interface Bus<domain D> { req: Stream<u<4>> @D, ack: in bool }",
        "(a: in u<4> @Fast) -> (y: out u<4> @Fast, ack: out bool)",
        "let b: Bus<Fast>;
        b.req.valid = true;
        b.req.data = a;
        b.req.ready = true;
        b.ack = true;
        y = b.req.data;
        ack = b.ack;",
    );
    let design = lower_source(&source).unwrap();
    let names = signal_names(&design);
    for name in ["b_req_valid", "b_req_data", "b_ack"] {
        assert!(
            names.iter().any(|found| found == name),
            "{name} in {names:?}"
        );
    }
}

#[test]
fn a_bundle_annotated_with_a_domain_puts_its_fields_there() {
    let source = program(
        "domain Fast { clock: fclk }",
        "(a: in u<8>) -> (y: out bool @Fast)",
        "let s: Stream<u<8>> @Fast; s.valid = true; s.data = a; s.ready = true; y = s.valid;",
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch { .. }
    ));
    assert_eq!(error_text(&source), "s.data");
}

#[test]
fn a_pinned_bundle_names_its_fields_from_the_pin() {
    let source = program(
        "",
        "(a: in u<8>) -> (y: out u<8>)",
        r#"#[name("rx")] let s: Stream<u<8>>; s.valid = true; s.data = a; y = Sink(s);"#,
    );
    let design = lower_source(&source).unwrap();
    let names = signal_names(&design);
    for name in ["rx_valid", "rx_ready", "rx_data"] {
        assert!(
            names.iter().any(|found| found == name),
            "{name} in {names:?}"
        );
    }
    let pinned = design.top().nodes.iter().filter(|node| node.pinned).count();
    assert_eq!(pinned, 3);

    let source = program(
        "",
        "(a: in u<8>, rx_data: in bool) -> (y: out u<8>)",
        r#"#[name("rx")] let s: Stream<u<8>>; s.valid = rx_data; s.data = a; y = Sink(s);"#,
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("rx_data".into())
    );
}

#[test]
fn an_undriven_field_is_undriven() {
    let source = program(
        "",
        "(a: in u<8>) -> (y: out u<8>)",
        "let s: Stream<u<8>>; s.data = a; y = Sink(s);",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UndrivenSignal("s.valid".into())
    );
}

#[test]
fn a_field_driven_twice_has_multiple_drivers() {
    let source = program(
        "",
        "(a: in u<8>) -> (y: out u<8>)",
        "let s: Stream<u<8>>; s.valid = true; s.data = a; s.ready = true; y = Sink(s);",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleDrivers("s.ready".into())
    );
}

#[test]
fn a_field_is_driven_whole() {
    let source = program(
        "",
        "(a: in u<8>) -> (y: out u<8>)",
        "let s: Stream<u<8>>; s.valid = true; s.data[0] = true; y = Sink(s);",
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::NotAssignable(_)
    ));
}

#[test]
fn two_bundles_do_not_connect() {
    let source = program(
        "",
        "() -> ()",
        "let a: Stream<u<8>>; let b: Stream<u<8>>; a <> b;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::InvalidDirection(DirectionProblem::Bundles {
            left: "a".into(),
            right: "b".into(),
        })
    );
    assert_eq!(error_text(&source), "a <> b;");
}

#[test]
fn a_bundle_of_another_type_is_a_mismatch() {
    let source = program(
        "",
        "(a: in u<4>) -> (y: out u<8>)",
        "let s: Stream<u<4>>; s.valid = true; s.data = a; y = Sink(s);",
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::TypeMismatch { .. }
    ));
    assert_eq!(error_text(&source), "s");
}

#[test]
fn a_bundle_is_not_a_value() {
    let not_packable = |body: &str| {
        let source = program("", "(a: in u<8>) -> ()", body);
        lower_error(&source)
    };
    let stream = || ElabErrorKind::NotPackable("Stream<u<8>>".into());
    assert_eq!(
        not_packable("let s: Stream<u<8>>; s.valid = true; s.data = a; s.ready = true; let x = s;"),
        stream()
    );
    let source = program(
        "",
        "(src: in Stream<u<8>>) -> ()",
        "src.ready = true; let s: flip Stream<u<8>> = src;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotPackable("flip Stream<u<8>>".into())
    );
}
