use super::*;
use crate::elab::error::{DirectionProblem, GenericProblem};

const STREAM: &str = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }";

const SKID: &str = "module Skid<T>(src: Stream<T>) -> (dst: Stream<T>) {
    reg full: bool = false;
    reg held: T;
    src.ready = !full;
    dst.valid = full || src.valid;
    dst.data = if full { held } else { src.data };
    comb {
        if full {
            if dst.ready { full.next = false; }
        } else if src.valid && !dst.ready {
            full.next = true;
            held.next = src.data;
        }
    }
}";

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

fn port_names(design: &Design) -> (Vec<String>, Vec<String>) {
    let top = design.top();
    (
        top.inputs
            .iter()
            .map(|port| port.name.to_string())
            .collect(),
        top.outputs
            .iter()
            .map(|port| port.name.to_string())
            .collect(),
    )
}

const PASS: &str = "(src: Stream<u<8>>) -> (dst: Stream<u<8>>)";

#[test]
fn interface_ports_flatten_to_one_port_per_field() {
    let source = program("", PASS, "dst <> src;");
    let design = lower_source(&source).unwrap();
    assert_eq!(
        port_names(&design),
        (
            vec!["src_valid".into(), "src_data".into(), "dst_ready".into()],
            vec!["src_ready".into(), "dst_valid".into(), "dst_data".into()],
        )
    );
    assert_eq!(simulate(&source, &[1, 42, 0]), vec![0, 1, 42]);
    assert_eq!(simulate(&source, &[0, 7, 1]), vec![1, 0, 7]);
}

#[test]
fn fields_are_read_and_driven_one_by_one() {
    let source = program(
        "",
        "(src: Stream<u<8>>) -> (dst: Stream<u<8>>, seen: bool)",
        "dst.valid = src.valid;
        dst.data = src.data +% 1;
        src.ready = dst.ready;
        seen = dst.valid && dst.ready;",
    );
    assert_eq!(simulate(&source, &[1, 41, 1]), vec![1, 1, 42, 1]);
    assert_eq!(simulate(&source, &[1, 41, 0]), vec![0, 1, 42, 0]);
}

#[test]
fn comb_blocks_drive_fields() {
    let source = program(
        "",
        PASS,
        "comb {
            dst.valid = false;
            dst.data = 0;
            if src.valid { dst.valid = true; dst.data = src.data; }
            dst.data[0] = true;
            src.ready = dst.ready && dst.valid;
        }",
    );
    assert_eq!(simulate(&source, &[1, 4, 1]), vec![1, 1, 5]);
    assert_eq!(simulate(&source, &[0, 4, 1]), vec![0, 0, 1]);

    let source = program(
        "",
        PASS,
        "comb { src.ready = dst.valid; dst.valid = true; } dst.data = 0;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ReadBeforeAssignment("dst.valid".into())
    );
}

#[test]
fn instances_connect_interface_ports() {
    let source = program(
        SKID,
        "(src: Stream<u<8>>) -> (dst: Stream<u<8>>, taken: bool)",
        "let s = Skid(src: src);
        dst <> s.dst;
        taken = s.dst.valid && s.dst.ready;",
    );
    let design = lower_source(&source).unwrap();
    let mut simulator = crate::sim::Simulator::new(&design);
    // Outputs: src_ready, dst_valid, dst_data, taken.
    assert_eq!(step_u64(&mut simulator, &[1, 7, 0]), vec![1, 1, 7, 0]);
    assert_eq!(step_u64(&mut simulator, &[1, 8, 0]), vec![0, 1, 7, 0]);
    assert_eq!(step_u64(&mut simulator, &[1, 8, 1]), vec![0, 1, 7, 1]);
    assert_eq!(step_u64(&mut simulator, &[1, 9, 1]), vec![1, 1, 9, 1]);
}

#[test]
fn single_interface_outputs_chain() {
    let source = program(SKID, PASS, "dst <> Skid(Skid::<u<8>>(src));");
    let design = lower_source(&source).unwrap();
    assert_eq!(design.modules.len(), 2);
    assert_eq!(simulate(&source, &[1, 3, 1]), vec![1, 1, 3]);
}

#[test]
fn instance_output_fields_are_driven_by_the_parent() {
    let source = program(
        "module Source() -> (out: Stream<u<8>>) {
            out.valid = true;
            out.data = 5;
        }",
        "(go: bool) -> (y: u<8>, taken: bool)",
        "let p = Source();
        p.out.ready = go;
        y = p.out.data;
        taken = p.out.valid && p.out.ready;",
    );
    assert_eq!(simulate(&source, &[1]), vec![5, 1]);
    assert_eq!(simulate(&source, &[0]), vec![5, 0]);

    let source = program(
        "module Source() -> (out: Stream<u<8>>) {
            out.valid = true;
            out.data = 5;
        }",
        "() -> (y: u<8>)",
        "let p = Source(); y = p.out.data;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UndrivenSignal("p.out.ready".into())
    );
}

#[test]
fn a_single_interface_output_gives_the_instance_its_fields() {
    const SOURCE: &str = "module Source() -> (out: Stream<u<8>>) {
            out.valid = true;
            out.data = 5;
        }";
    let ports = "(go: bool) -> (y: u<8>, taken: bool, low: bool)";
    let reads = "y = p.data; taken = p.valid && p.ready; low = p.data[0];";

    let bodies = [
        format!("let p = Source(); p.ready = go; {reads}"),
        format!(
            "let p = Source(); comb {{ p.ready = false; if go {{ p.ready = true; }} }} {reads}"
        ),
        // The output's own name still works, next to the short form.
        format!("let p = Source(); p.out.ready = go; {reads}"),
        "let p = Source(); p.ready = go; y = p.out.data; taken = p.out.valid && p.ready; \
         low = p.data[0];"
            .to_string(),
    ];
    for body in &bodies {
        let source = program(SOURCE, ports, body);
        assert_eq!(simulate(&source, &[1]), vec![5, 1, 1], "{body}");
        assert_eq!(simulate(&source, &[0]), vec![5, 0, 1], "{body}");
    }

    // A call reads a field too.
    let call = program(
        "module Offer() -> (out: Stream<u<8>>) { out.valid = true; out.data = 5; }
        module Take(src: Stream<u<8>>) -> (seen: Stream<u<8>>) { seen <> src; }",
        "() -> (y: u<8>)",
        "let p = Take(Offer()); p.ready = true; y = Take(Offer()).data;",
    );
    assert_eq!(
        lower_error(&call),
        ElabErrorKind::UndrivenSignal("Take.seen.ready".into())
    );

    // A nested interface is reached the same way.
    let nested = program(
        "interface Bus { req: Stream<u<4>>, resp: in Stream<u<4>> }
        module Host() -> (bus: Bus) {
            bus.req.valid = true;
            bus.req.data = 9;
            bus.resp.ready = true;
        }",
        "(back: Stream<u<4>>) -> (y: u<4>)",
        "let h = Host(); h.req.ready = true; h.resp <> back; y = h.req.data;",
    );
    // The outputs are `back.ready`, which `Host` drives through `h.resp`, and `y`.
    assert_eq!(simulate(&nested, &[1, 3]), vec![1, 9]);

    let errors = [
        (
            "let p = Source(); p.ready = true; y = p.nope;",
            ElabErrorKind::UnknownOutput {
                module: "Source".into(),
                port: "nope".into(),
            },
            "nope",
        ),
        (
            "let p = Source(); p.ready = true; p.ready = false; y = p.data;",
            ElabErrorKind::MultipleDrivers("p.ready".into()),
            "p.ready",
        ),
        (
            "let p = Source(); p.ready = true; p.valid = false; y = p.data;",
            ElabErrorKind::NotAssignable("p.valid".into()),
            "p.valid",
        ),
        (
            "let p = Source(); p.ready = true; p.data[0] = false; y = p.data;",
            ElabErrorKind::NotAssignable("p.data".into()),
            "p.data[0]",
        ),
        (
            "let p = Source(); y = p.data;",
            ElabErrorKind::UndrivenSignal("p.out.ready".into()),
            "Source()",
        ),
    ];
    for (body, kind, text) in errors {
        let source = program(SOURCE, "() -> (y: u<8>)", body);
        assert_eq!(lower_error(&source), kind, "{body}");
        assert_eq!(error_text(&source), text, "{body}");
    }

    // A field with the output's own name names the output.
    let named = "interface Loop { out: out bool, more: out bool }
        module Source() -> (out: Loop) { out.out = true; out.more = false; }
        #[top]
        module Top() -> (y: bool, z: bool) {
            let p = Source();
            y = p.out.out;
            z = p.more;
        }";
    assert_eq!(simulate(named, &[]), vec![1, 0]);
    let whole = named.replace("y = p.out.out;", "y = p.out;");
    assert!(matches!(lower_error(&whole), ElabErrorKind::NotPackable(_)));

    // With a second output, the instance has only its outputs.
    let two = program(
        "module Two() -> (a: Stream<u<8>>, b: bool) { a.valid = true; a.data = 5; b = true; }",
        "() -> (y: u<8>)",
        "let t = Two(); t.a.ready = true; y = t.data;",
    );
    assert_eq!(
        lower_error(&two),
        ElabErrorKind::UnknownOutput {
            module: "Two".into(),
            port: "data".into(),
        }
    );
}

#[test]
fn nested_interfaces_and_flip() {
    let source = program(
        "interface Bus { req: Stream<u<4>>, resp: in Stream<u<4>> }
        module Echo(bus: flip Bus) -> () {
            bus.resp <> bus.req;
        }",
        "(bus: Bus) -> (back: Bus)",
        "back <> bus;",
    );
    let design = lower_source(&source).unwrap();
    let (inputs, outputs) = port_names(&design);
    assert_eq!(
        inputs,
        [
            "bus_req_valid",
            "bus_req_data",
            "bus_resp_ready",
            "back_req_ready",
            "back_resp_valid",
            "back_resp_data"
        ]
    );
    assert_eq!(
        outputs,
        [
            "bus_req_ready",
            "bus_resp_valid",
            "bus_resp_data",
            "back_req_valid",
            "back_req_data",
            "back_resp_ready"
        ]
    );

    let source = program(
        "interface Bus { req: Stream<u<4>>, resp: in Stream<u<4>> }
        module Echo(bus: Bus) -> () {
            bus.resp <> bus.req;
        }",
        "() -> (bus: Bus)",
        "Echo(bus);",
    );
    // `bus` is an input of `Echo` and an output of `Top`, so they don't connect.
    assert!(
        matches!(lower_error(&source), ElabErrorKind::TypeMismatch { .. }),
        "{source}"
    );

    let source = program(
        "interface Bus { req: Stream<u<4>>, resp: in Stream<u<4>> }
        module Echo(bus: Bus) -> () {
            bus.resp <> bus.req;
        }",
        "(bus: Bus) -> ()",
        "Echo(bus);",
    );
    let design = lower_source(&source).unwrap();
    let echo = &design.modules[0];
    let names: Vec<&str> = echo.outputs.iter().map(|port| port.name.as_str()).collect();
    assert_eq!(names, ["bus_req_ready", "bus_resp_valid", "bus_resp_data"]);
}

#[test]
fn an_inout_port_is_written_in_the_first_list() {
    let source = "#[top]
        module Top(a: inout u<4>) -> () {}";
    let design = lower_source(source).unwrap();
    let inouts = &design.top().inouts;
    assert_eq!(inouts.len(), 1);
    assert_eq!((inouts[0].name.as_str(), inouts[0].width), ("a", 4));
}

#[test]
fn interface_domains() {
    let source = "domain Fast { clock: fclk }
        interface Cross<domain A, domain B> { req: out bool @A, ack: in bool @B }
        module Relay<domain D>(x: Cross<D, Fast>) -> (y: Cross<D, Fast>) { y <> x; }
        #[top]
        module Top(x: Cross<Sys, Fast>) -> (y: Cross<Sys, Fast>) {
            y <> Relay(x);
        }";
    let design = lower_source(source).unwrap();
    let top = design.top();
    let domain = |name: &str| {
        design
            .domains
            .iter()
            .position(|domain| domain.name.as_str() == name)
    };
    let fast = DomainId(domain("Fast").unwrap() as u32);
    assert_eq!(top.inputs[0].name.as_str(), "x_req");
    assert_eq!(top.inputs[0].domain, SYS);
    assert_eq!(top.inputs[1].name.as_str(), "y_ack");
    assert_eq!(top.inputs[1].domain, fast);

    let source = "domain Fast { clock: fclk }
        interface Cross<domain A, domain B> { req: out bool @A, ack: in bool @B }
        #[top]
        module Top(x: Cross<Sys, Fast>) -> (y: Cross<Fast, Sys>) { y <> x; }";
    assert!(
        matches!(lower_error(source), ElabErrorKind::DomainMismatch(_)),
        "{source}"
    );

    let source = format!(
        "domain Fast {{ clock: fclk }}
        {STREAM}
        #[top]
        module Top(src: Stream<u<8>> @Fast) -> (dst: Stream<u<8>>) {{ dst <> src; }}"
    );
    let failure = lower_source(&source).unwrap_err();
    assert!(matches!(failure.kind, ElabErrorKind::DomainMismatch(_)));
    let (span, label) = &failure.labels[0];
    assert_eq!(label, "`src.ready` is in domain `Fast`");
    assert_eq!(
        &source[span.start as usize..span.end as usize],
        "src: Stream<u<8>> @Fast"
    );

    let source = format!(
        "domain Fast {{ clock: fclk }}
        {STREAM}
        module Sink(s: Stream<u<8>>) -> (y: bool) {{ s.ready = true; y = s.valid; }}
        #[top]
        module Top(src: Stream<u<8>> @Fast) -> (y: bool) {{ y = Sink(s: src); }}"
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(&source), "s: src");

    let source = "interface Cross<domain A, domain B> { req: out bool @A, ack: in bool @B }
        #[top]
        module Top(x: Cross<Sys>) -> () {}";
    assert!(
        matches!(
            lower_error(source),
            ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(_))
        ),
        "{source}"
    );

    let source = "interface Cross<domain A> { req: out bool @A }
        interface Wrap<T> { inner: out T }
        #[top]
        module Top(x: Wrap<Cross<Sys>>) -> () {}";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidGenericArgument(GenericProblem::WrongKind {
            parameter: Symbol::from("T"),
            expected: "an interface without domain parameters",
        })
    );
}

#[test]
fn interface_type_arguments() {
    let source = program(
        "interface Wrap<T> { inner: out T, flag: in bool }",
        "(w: Wrap<Stream<u<2>>>) -> (y: u<2>)",
        "y = w.inner.data; w.flag = w.inner.valid; w.inner.ready = true;",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        port_names(&design),
        (
            vec!["w_inner_valid".into(), "w_inner_data".into()],
            vec!["w_inner_ready".into(), "w_flag".into(), "y".into()],
        )
    );

    let source = program(
        "interface Wrap<T = Stream<u<2>>> { inner: out T }",
        "() -> (w: Wrap)",
        "w.inner.valid = true; w.inner.data = 1;",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        port_names(&design),
        (
            vec!["w_inner_ready".into()],
            vec!["w_inner_valid".into(), "w_inner_data".into()],
        )
    );
}

#[test]
fn generic_instances_take_interface_arguments() {
    let items = "module Gen() -> (dst: Stream<u<8>>) { dst.valid = true; dst.data = 3; }
        module Sink<T>(s: Stream<T>) -> (y: bool) { s.ready = true; y = s.valid; }";
    let source = program(items, "() -> (y: bool)", "y = Sink(Gen().dst);");
    assert_eq!(simulate(&source, &[]), vec![1]);

    let source = program(items, "(x: u<8>) -> (y: bool)", "y = Sink(x);");
    assert_eq!(lower_error(&source), ElabErrorKind::NotAnInterface);
    assert_eq!(error_text(&source), "x");
}

#[test]
fn connections_need_opposite_interfaces() {
    let source = program("", "() -> (a: Stream<u<8>>, b: Stream<u<8>>)", "a <> b;");
    let failure = lower_source(&source).unwrap_err();
    assert!(matches!(failure.kind, ElabErrorKind::TypeMismatch { .. }));
    assert_eq!(
        failure.message,
        "expected flip Stream<u<8>>, found Stream<u<8>>"
    );
    assert_eq!(error_text(&source), "b");

    let source = program(
        "",
        "(src: Stream<u<4>>) -> (dst: Stream<u<8>>)",
        "dst <> src;",
    );
    let failure = lower_source(&source).unwrap_err();
    assert_eq!(
        failure.message,
        "expected flip Stream<u<8>>, found flip Stream<u<4>>"
    );

    let source = program("", "(a: u<8>) -> (dst: Stream<u<8>>)", "dst <> a;");
    assert_eq!(lower_error(&source), ElabErrorKind::NotAnInterface);
    assert_eq!(error_text(&source), "a");

    let source = program("", PASS, "dst <> nothing;");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnknownName("nothing".into())
    );

    let source = program(SKID, PASS, "dst <> Skid::<u<8>>(src: 3);");
    assert_eq!(lower_error(&source), ElabErrorKind::NotAnInterface);
    assert_eq!(error_text(&source), "3");

    let source = program(SKID, PASS, "dst <> Skid::<u<4>>(src);");
    let failure = lower_source(&source).unwrap_err();
    assert_eq!(
        failure.message,
        "expected flip Stream<u<4>>, found flip Stream<u<8>>"
    );
}

#[test]
fn each_driven_field_has_one_driver() {
    let source = program("", PASS, "dst <> src; dst.valid = true;");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleDrivers("dst.valid".into())
    );
    assert_eq!(error_text(&source), "dst.valid");

    let source = program("", PASS, "dst <> src; comb { src.ready = true; }");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MultipleDrivers("src.ready".into())
    );

    let source = program("", PASS, "dst.valid = true; dst.data = 0;");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UndrivenSignal("src.ready".into())
    );
    assert_eq!(error_text(&source), "src: Stream<u<8>>");
}

#[test]
fn fields_the_module_reads_cannot_be_assigned() {
    let source = program("", PASS, "dst <> src; src.valid = true;");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotAssignable("src.valid".into())
    );

    let source = program("", PASS, "dst <> src; comb { src.data = 1; }");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotAssignable("src.data".into())
    );

    let source = program(
        "",
        PASS,
        "src.ready = true; dst.valid = true; dst.data[0] = true;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotAssignable("dst.data".into())
    );
    assert_eq!(error_text(&source), "dst.data[0]");

    let source = program("", PASS, "dst = src;");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotAssignable("dst".into())
    );
}

#[test]
fn unknown_fields() {
    let source = program("", PASS, "dst <> src; let x = src.last;");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnknownName("last".into())
    );
    assert_eq!(error_text(&source), "last");
}

#[test]
fn interfaces_are_not_values() {
    let not_packable = |body: &str| {
        let source = program("", PASS, &format!("dst <> src; {body}"));
        lower_error(&source)
    };
    let stream = || ElabErrorKind::NotPackable("flip Stream<u<8>>".into());
    assert_eq!(not_packable("let x = src;"), stream());
    assert_eq!(not_packable("let x = src == src;"), stream());
    assert_eq!(
        not_packable("reg r: Stream<u<8>>;"),
        ElabErrorKind::NotPackable("Stream<u<8>>".into())
    );
    assert_eq!(
        not_packable("let r: flip Stream<u<8>> = src;"),
        ElabErrorKind::NotPackable("flip Stream<u<8>>".into())
    );

    let source = program(
        "interface Bus { req: Stream<u<4>> }",
        "(bus: Bus) -> ()",
        "let x = bus.req;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotPackable("flip Stream<u<4>>".into())
    );

    let source = program("struct S { s: Stream<u<8>> }", "(a: S) -> ()", "");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotPackable("Stream<u<8>>".into())
    );

    let source = program(
        "module Source() -> (out: Stream<u<8>>) { out.valid = true; out.data = 5; }",
        "() -> (y: bool)",
        "let p = Source(); y = p.out;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotPackable("flip Stream<u<8>>".into())
    );

    let source = program("interface Empty {}", "(e: Empty) -> ()", "");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotPackable("Empty".into())
    );

    let source = program("", "(x: flip u<8>) -> ()", "");
    assert_eq!(lower_error(&source), ElabErrorKind::NotAnInterface);

    for value in ["I::from_bits(1)", "I { a: true }"] {
        let source = program(
            "interface I { a: out bool }",
            "() -> (y: bool)",
            &format!("let z = {value}; y = true;"),
        );
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::NotPackable("I".into()),
            "{value}"
        );
        assert_eq!(error_text(&source), "I", "{value}");
    }
}

#[test]
fn interfaces_do_not_bind_type_parameters() {
    let cases = [
        (
            "module Pass<T>(src: T) -> (y: bool) { y = true; }",
            "(src: Stream<u<8>>) -> (y: bool)",
            "y = Pass(src); src.ready = true;",
            "flip Stream<u<8>>",
            "src",
        ),
        (
            "interface Wrap<T> { inner: T }
            module Pass<T>(w: Wrap<T>) -> (y: bool) { y = true; w.inner.ready = true; }",
            "(w: Wrap<Stream<u<8>>>) -> (y: bool)",
            "y = Pass(w);",
            "Stream<u<8>>",
            "w",
        ),
        (
            "struct Box<T> { v: T }",
            "(src: Stream<u<8>>) -> (y: bool)",
            "let b = Box { v: src }; y = true; src.ready = true;",
            "flip Stream<u<8>>",
            "src",
        ),
        (
            "fn f<T>(x: T) -> bool { true }",
            "(src: Stream<u<8>>) -> (y: bool)",
            "y = f(src); src.ready = true;",
            "flip Stream<u<8>>",
            "src",
        ),
    ];
    for (items, ports, body, ty, text) in cases {
        let source = program(items, ports, body);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::NotPackable(ty.into()),
            "{items}"
        );
        assert_eq!(error_text(&source), text, "{items}");
    }
}

#[test]
fn interface_items_are_checked() {
    let source = program("interface Bad { a: inout bool }", "(b: Bad) -> ()", "");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::InvalidDirection(DirectionProblem::Field("a".into()))
    );
    assert_eq!(error_text(&source), "inout");

    let source = program(
        "interface Bad { a: bool, a: in bool }",
        "(b: Bad) -> ()",
        "",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("a".into())
    );

    let source = program("interface Bad { a: Bad }", "(b: Bad) -> ()", "");
    assert!(
        matches!(lower_error(&source), ElabErrorKind::ElaborationLimit(_)),
        "{source}"
    );

    let source = program("#[top] interface Bad { a: bool }", "(b: Bad) -> ()", "");
    assert_eq!(lower_error(&source), misplaced("top"));

    let source = program("interface Bad { a: uint }", "(b: Bad) -> ()", "");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotPackable("uint".into())
    );
}

#[test]
fn flattened_names_are_unique() {
    let source = program(
        "",
        "(s: Stream<bool>, s_valid: bool) -> ()",
        "s.ready = s_valid;",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("s_valid".into())
    );
    assert_eq!(error_text(&source), "s_valid");

    let source = program(
        "",
        "(clk: Stream<bool>) -> (y: bool)",
        "reg r: bool = false; clk.ready = r; y = r;",
    );
    let source = source
        .replace("(clk:", "(s:")
        .replace("clk.ready", "s.ready");
    assert!(lower_source(&source).is_ok());

    let source = program(
        "interface Clocked { clk: out bool }",
        "(c: Clocked, c_clk: bool) -> ()",
        "",
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName("c_clk".into())
    );
}

#[test]
fn connections_outside_module_bodies() {
    let source = program("", PASS, "comb { dst <> src; }");
    assert!(matches!(lower_error(&source), ElabErrorKind::NotInComb(_)));

    let source = program("fn f() { a <> b; }", PASS, "dst <> src; f();");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::NotInFunction(_)
    ));
}
