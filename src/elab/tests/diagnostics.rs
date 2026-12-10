use super::*;

/// The source text the error's primary span covers.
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

const SINK: &str = "interface Stream<T> { valid: out bool, ready: in bool, data: out T }
    module Sink<const W: uint>(src: in Stream<u<W>>) -> (seen: out bool) {
        src.ready = true;
        seen = src.valid;
    }
    module Inv(x: in bool) -> (y: out bool) { y = !x; }";

const ASSIGNED: &str = "an instance's inputs are connected in its call, not assigned";

#[test]
fn an_interface_input_without_an_argument_points_at_its_assignment() {
    let source = format!(
        "{SINK}
        #[top]
        module Top(v: in bool, d: in u<8>) -> (seen: out bool) {{
            let k = Sink::<8>();
            k.src.valid = v;
            k.src.data = d;
            seen = k.seen;
        }}"
    );
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::MissingArgument {
            instance: Symbol::from("k"),
            port: Symbol::from("src"),
            inout: false,
        }
    );
    assert_eq!(
        lower_error(&source).to_string(),
        "input `src` of `k` has no argument"
    );
    assert_eq!(<&str>::from(lower_error(&source)), "UndrivenSignal");
    assert_eq!(error_text(&source), "Sink::<8>()");
    assert_eq!(labels(&source), [("k.src.valid", ASSIGNED.to_string())]);
}

#[test]
fn a_plain_input_without_an_argument_points_at_its_assignment() {
    let assigned = format!(
        "{SINK}
        #[top]
        module Top(v: in bool) -> (y: out bool) {{
            let k = Inv();
            if true {{ k.x = v; }}
            y = k.y;
        }}"
    );
    assert_eq!(
        lower_error(&assigned).to_string(),
        "input `x` of `k` has no argument"
    );
    assert_eq!(error_text(&assigned), "Inv()");
    assert_eq!(labels(&assigned), [("k.x", ASSIGNED.to_string())]);

    // Without an assignment, and for an unnamed instance, there is no label.
    let unnamed = format!("{SINK} #[top] module Top() -> (y: out bool) {{ y = Inv(); }}");
    assert_eq!(
        lower_error(&unnamed).to_string(),
        "input `x` of `Inv` has no argument"
    );
    assert_eq!(labels(&unnamed), []);
}

#[test]
fn the_assignment_label_looks_in_the_instance_s_own_scope() {
    // The `k` of the first loop is another instance, so its assignment is not labelled.
    let sibling = format!(
        "{SINK}
        #[top]
        module Top(v: in bool) -> (y: out [bool; 2], z: out [bool; 2]) {{
            for i in 0..2 {{
                let k = Inv(v);
                k.x = v;
                y[i] = k.y;
            }}
            for j in 0..2 {{
                let k = Inv();
                z[j] = k.y;
            }}
        }}"
    );
    assert_eq!(error_text(&sibling), "Inv()");
    assert_eq!(labels(&sibling), []);

    // An `if` that ends a `comb` block is the block's tail.
    let tail = format!(
        "{SINK}
        #[top]
        module Top(v: in bool) -> (y: out bool) {{
            let k = Inv();
            comb {{
                if v {{ k.x = true; }} else {{ k.x = false; }}
            }}
            y = k.y;
        }}"
    );
    let assignment = tail.find("k.x = true").unwrap();
    let error = lower_source(&tail).unwrap_err();
    assert_eq!(error.labels.len(), 1);
    assert_eq!(error.labels[0].0.start as usize, assignment);
    assert_eq!(error.labels[0].1, ASSIGNED);
}

#[test]
fn an_inout_port_without_an_argument_is_named_as_one() {
    let source = "extern module Pad(p: inout bool, a: in bool) -> (y: out bool);
        #[top]
        module Top(p: inout bool, a: in bool) -> (y: out bool) {
            y = Pad(a: a);
        }";
    assert_eq!(
        lower_error(source).to_string(),
        "`inout` port `p` of `Pad` has no argument"
    );
    assert_eq!(<&str>::from(lower_error(source)), "UndrivenSignal");
    assert_eq!(error_text(source), "Pad(a: a)");
}

const DOMAINS: &str = "module M<domain D>(x: in bool @D) -> (y: out bool @D) { y = x; }
    module N<domain D, const W: uint>(x: in u<W> @D) -> (y: out u<W> @D) { y = x; }";

#[test]
fn instances_before_inference_are_named_as_calls() {
    let top = |body: &str| {
        format!("{DOMAINS} #[top] module Top(x: in bool, w: in u<4>) -> (y: out bool) {{ {body} }}")
    };
    let cases = [
        ("let m = M(x); y = m.a;", "`M` has no output `a`", "a"),
        ("y = M(z: x);", "`M` has no input `z`", "z"),
        ("y = M(x, x);", "`M` takes 1 argument, found 2", "x"),
        ("y = M();", "input `x` of `M` has no argument", "M()"),
        (
            "let n = N::<_, 4>(w); y = n.a;",
            "`N::<_, 4>` has no output `a`",
            "a",
        ),
    ];
    for (body, message, text) in cases {
        let source = top(body);
        assert_eq!(lower_error(&source).to_string(), message, "{body}");
        assert_eq!(error_text(&source), text, "{body}");
    }
}

#[test]
fn declaration_labels_leave_out_attributes() {
    let domains = "domain Wr { clock: wclk, reset: wrst sync high }
        domain Rd { clock: rclk, reset: rrst sync high }";
    let memory = format!(
        "{domains}
        #[top]
        module Top(a: in u<2> @Rd, d: in u<8> @Wr) -> (q: out u<8> @Wr) {{
            #[read(async)]
            mem ram: [u<8>; 4] @Wr;
            ram.write(a, d);
            q = ram.read(0);
        }}"
    );
    assert!(matches!(
        lower_error(&memory),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(&memory), "ram.write(a, d)");
    assert_eq!(
        labels(&memory),
        [(
            "mem ram: [u<8>; 4] @Wr;",
            "`ram` is in domain `Wr`".to_string()
        )]
    );

    let register = format!(
        "{domains}
        #[top]
        module Top(a: in u<8> @Wr, z: in bool @Rd) -> (q: out u<8> @Wr) {{
            #[reset(z)]
            reg r: u<8> @Wr = 0;
            r.next = a;
            q = r;
        }}"
    );
    assert!(matches!(
        lower_error(&register),
        ElabErrorKind::DomainMismatch(_)
    ));
    assert_eq!(error_text(&register), "z");
    assert_eq!(
        labels(&register),
        [("reg r: u<8> @Wr = 0;", "`r` is in domain `Wr`".to_string())]
    );
}
