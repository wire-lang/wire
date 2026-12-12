use super::*;
use crate::elab::error::{LatencyProblem, Limit};
use crate::sim::{Simulator, Value as SimValue};

const MUL_ADD: &str = "pipeline mul_add(a: u<16>, b: u<16>, c: u<32>) -> u<33> latency 2 {
    let p = a * b;
  stage;
    let s = p + c;
  stage;
    s
}";

/// The value of `source`'s output `y` before each edge, with its inputs
/// set to each row of `cycles` in turn. Poison is `None`.
fn trace(source: &str, cycles: &[&[u64]]) -> Vec<Option<u64>> {
    trace_after(0, source, cycles)
}

/// `trace`, after `reset` edges of reset with the inputs of the first row.
fn trace_after(reset: u64, source: &str, cycles: &[&[u64]]) -> Vec<Option<u64>> {
    let design = lower_source(source).unwrap();
    let mut simulator = Simulator::new(&design);
    let top = design.top();
    let ports: Vec<(String, u32)> = top
        .inputs
        .iter()
        .map(|port| (port.name.to_string(), port.width))
        .collect();
    let domain = top.clocked_domains().first().copied();
    if reset > 0 {
        for ((name, width), &value) in ports.iter().zip(cycles[0]) {
            simulator.set(name, Bits::from_u64(value, *width)).unwrap();
        }
        simulator.reset(domain.unwrap(), reset).unwrap();
    }

    let mut values = Vec::new();
    for inputs in cycles {
        for ((name, width), &value) in ports.iter().zip(*inputs) {
            simulator.set(name, Bits::from_u64(value, *width)).unwrap();
        }
        let SimValue { bits, poison } = simulator.peek("y").unwrap();
        values.push(match poison.is_zero() {
            true => Some(u64::try_from(bits.to_biguint()).unwrap()),
            false => None,
        });
        if let Some(domain) = domain {
            simulator.step(domain).unwrap();
        }
    }
    values
}

/// `items` and a top module with inputs `a` and `b` whose body is `body`.
fn program(items: &str, body: &str) -> String {
    format!(
        "{items}
        #[top]
        module M(a: in u<8>, b: in u<8>) -> (y: out u<8>) {{ {body} }}"
    )
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The error `source` fails with, rendered.
fn message(source: &str) -> String {
    lower_source(source).unwrap_err().to_string()
}

/// The module of `source` named `name`.
fn module<'d>(design: &'d Design, name: &str) -> &'d Module {
    let module = design
        .modules
        .iter()
        .find(|module| module.name.as_str() == name);
    module.expect("the module exists")
}

/// The names of `module`'s stage registers, in node order.
fn registers(module: &Module) -> Vec<Option<String>> {
    module
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Reg { init: None, .. }))
        .map(|node| node.name.as_ref().map(|name| name.to_string()))
        .collect()
}

#[test]
fn stages_delay_the_result() {
    let source = format!(
        "{MUL_ADD}
        module M(a: in u<16>, b: in u<16>, c: in u<32>) -> (y: out u<33>) {{
            y = mul_add(a, b, c);
        }}"
    );
    let ys = trace(&source, &[&[3, 4, 5], &[6, 7, 8], &[0, 0, 0], &[0, 0, 0]]);
    assert_eq!(ys, [None, None, Some(17), Some(50)]);

    let design = lower_source(&source).unwrap();
    let pipeline = module(&design, "mul_add");
    assert_eq!(pipeline.outputs[0].name.as_str(), "out");
    // `c` gets one register before the addition, which `p` shares.
    assert_eq!(
        registers(pipeline),
        [
            Some("p_s1".into()),
            Some("c_s1".into()),
            Some("s_s2".into())
        ]
    );
}

#[test]
fn a_parameter_named_out_moves_the_output() {
    let source = program(
        "pipeline p(out: u<8>, out_1: u<8>) -> u<8> latency 0 { out +% out_1 }",
        "y = p(a, b);",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(module(&design, "p").outputs[0].name.as_str(), "out_2");
    assert_eq!(trace(&source, &[&[3, 4]]), [Some(7)]);
}

#[test]
fn values_align_to_the_latest_operand() {
    // `b` is read in stage 0 but added to a stage-1 result, so it is delayed once.
    let items = "pipeline inc(x: u<8>) -> u<8> latency 1 { stage; x +% 1 }
        pipeline p(a: u<8>, b: u<8>) -> u<8> latency 1 {
            let m = inc(a) +% b;
          stage;
            m
        }";
    let source = program(items, "y = p(a, b);");
    let ys = trace(&source, &[&[1, 10], &[2, 20], &[3, 30]]);
    assert_eq!(ys, [None, Some(12), Some(23)]);

    let design = lower_source(&source).unwrap();
    assert_eq!(registers(module(&design, "p")), [Some("b_s1".into())]);
}

#[test]
fn calls_in_pipelines_follow_their_arguments() {
    // `inc(m)` is called in stage 2 with a stage-2 argument and ends in stage 3.
    let items = "pipeline inc(x: u<8>) -> u<8> latency 1 { stage; x +% 1 }
        pipeline p(a: u<8>) -> u<8> latency 3 {
            let m = a +% 1;
          stage;
          stage;
            let r = inc(m);
          stage;
            r
        }";
    let source = program(items, "y = p(a);");
    let ys = trace(&source, &[&[1, 0], &[2, 0], &[3, 0], &[4, 0], &[5, 0]]);
    assert_eq!(ys, [None, None, None, Some(3), Some(4)]);

    // Arguments of different stages meet at the latest of them.
    let items = "pipeline inc(x: u<8>) -> u<8> latency 1 { stage; x +% 1 }
        pipeline add(x: u<8>, y: u<8>) -> u<8> latency 0 { x +% y }
        pipeline p(a: u<8>, b: u<8>) -> u<8> latency 1 {
            let s = add(inc(a), b);
          stage;
            s
        }";
    let source = program(items, "y = p(a, b);");
    assert_eq!(trace(&source, &[&[1, 10], &[2, 20]]), [None, Some(12)]);
}

#[test]
fn constants_have_no_stage() {
    let items = "const K: u<8> = 5;
        pipeline p(a: u<8>) -> u<8> latency 2 { stage; stage; K }";
    let source = program(items, "y = p(a);");
    assert_eq!(trace(&source, &[&[1, 0]]), [Some(5)]);
    let design = lower_source(&source).unwrap();
    assert!(registers(module(&design, "p")).is_empty());
}

#[test]
fn generic_pipelines() {
    let items = "pipeline delay<const N: uint, T>(x: T) -> T latency N {
            for i in 0..N {
                let v = x;
              stage;
            }
            x
        }";
    let source = program(items, "y = delay::<2>(a);");
    let ys = trace(&source, &[&[7, 0], &[8, 0], &[9, 0]]);
    assert_eq!(ys, [None, None, Some(7)]);

    let design = lower_source(&source).unwrap();
    let delay = module(&design, "delay");
    assert_eq!(registers(delay), [Some("x_s1".into()), Some("x_s2".into())]);
    // Each iteration's `let` is a signal of its own.
    let names: Vec<(String, Vec<BigInt>)> = delay
        .nodes
        .iter()
        .filter_map(|node| Some((node.name.as_ref()?.to_string(), node.iteration.clone())))
        .filter(|(name, _)| name == "v")
        .collect();
    assert_eq!(
        names,
        [
            ("v".into(), vec![BigInt::from(0)]),
            ("v".into(), vec![BigInt::from(1)])
        ]
    );

    // The result type infers `T` from the expected type.
    let items = "pipeline zero<T>() -> T latency 0 { 0 }";
    assert_eq!(trace(&program(items, "y = zero();"), &[&[0, 0]]), [Some(0)]);

    // Recursion terminates through generate constructs. The stages cover the call's latency.
    let items = "pipeline chain<const N: uint>(x: u<8>) -> u<8> latency N {
            if N == 0 {
                x
            } else {
                let r = chain::<{N - 1}>(x +% 1);
                for i in 0..N { stage; }
                r
            }
        }";
    let ys = trace(
        &program(items, "y = chain::<3>(a);"),
        &[&[1, 0], &[0, 0], &[0, 0], &[0, 0]],
    );
    assert_eq!(ys, [None, None, None, Some(4)]);
}

#[test]
fn bodies_run_in_order() {
    // A `let` may shadow an earlier one and a parameter.
    let items = "pipeline p(a: u<8>) -> u<8> latency 1 {
            let a = a +% 1;
            let a = a +% 1;
          stage;
            let a = a +% 1;
            a
        }";
    assert_eq!(
        trace(&program(items, "y = p(a);"), &[&[1, 0], &[0, 0]]),
        [None, Some(4)]
    );

    // A name is visible only from its `let` on.
    let items = "pipeline p(a: u<8>) -> u<8> latency 0 { let x = later; let later = a; x }";
    assert_eq!(
        lower_error(&program(items, "y = p(a);")),
        ElabErrorKind::UnknownName(Symbol::from("later"))
    );

    // Generic parameters can't be shadowed.
    let items = "pipeline p<const N: uint>(a: u<8>) -> u<8> latency 0 { let N = a; N }";
    let source = program(items, "y = p::<1>(a);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::DuplicateName(Symbol::from("N"))
    );
}

#[test]
fn pipelines_contain_generate_constructs_assertions_and_constants() {
    let items = "pipeline p<const UP: bool>(a: u<8>, b: u<8>) -> u<8> latency 1 {
            const STEP: u<8> = 2;
            assert a != 255, \"no overflow\";
            let x = if UP { a +% STEP } else { a -% STEP };
            let r = match b { 0 => x, _ => b };
          stage;
            r
        }";
    let source = program(items, "y = p::<true>(a, b);");
    assert_eq!(trace(&source, &[&[1, 0], &[5, 0]]), [None, Some(3)]);
    assert_eq!(trace(&source, &[&[1, 9], &[5, 0]]), [None, Some(9)]);

    let design = lower_source(&source).unwrap();
    assert_eq!(module(&design, "p").assertions.len(), 1);

    // A generate `if` at the end of the body runs the branch it takes.
    let items = "pipeline p<const N: uint>(a: u<8>) -> u<8> latency N {
            if N == 0 { a } else { stage; a +% 1 }
        }";
    let ys = trace(&program(items, "y = p::<1>(a);"), &[&[1, 0], &[0, 0]]);
    assert_eq!(ys, [None, Some(2)]);
}

#[test]
fn calls_are_values() {
    // `r.lo` reads a field of the result, not an output of an instance.
    let items = "struct Pair { lo: u<8>, hi: u<8> }
        pipeline split(x: u<8>) -> Pair latency 0 { Pair { lo: x, hi: 0 } }";
    let source = program(items, "let r = split(a); y = r.lo;");
    assert_eq!(trace(&source, &[&[5, 0]]), [Some(5)]);
    let source = program(items, "y = split(a).lo;");
    assert_eq!(trace(&source, &[&[6, 0]]), [Some(6)]);

    // A call as a statement drops its value.
    let items = "pipeline p(x: u<8>) -> u<8> latency 0 { x }";
    let source = program(items, "p(a); y = a;");
    assert_eq!(lower_source(&source).unwrap().top().instances.len(), 1);
}

#[test]
fn domains() {
    let items = "domain Fast { clock: fclk }
        pipeline p<domain D>(x: u<8> @D) -> u<8> @D latency 1 @D { stage; x }";
    let source = format!(
        "{items}
        module M(a: in u<8> @Fast) -> (y: out u<8> @Fast) {{ y = p(a); }}"
    );
    let design = lower_source(&source).unwrap();
    let pipeline = module(&design, "p");
    let NodeKind::Reg { domain, .. } = pipeline.nodes[pipeline.nodes.len() - 1].kind else {
        panic!("the last node is the stage register");
    };
    assert_eq!(design.domain(domain).name.as_str(), "Fast");

    // A parameter of another domain can't be delayed into the pipeline's.
    let items = "domain Fast { clock: fclk }
        pipeline p(x: u<8> @Fast) -> u<8> latency 1 { stage; x }";
    let source = format!(
        "{items}
        module M(a: in u<8> @Fast) -> (y: out u<8>) {{ y = p(a); }}"
    );
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::DomainMismatch { .. }
    ));
    assert_eq!(error_text(&source), "x: u<8> @Fast");
}

#[test]
fn latency_mismatch() {
    let items = "pipeline p(a: u<8>) -> u<8> latency 2 { stage; a }";
    let source = program(items, "y = p(a);");
    let failure = lower_source(&source).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::LatencyMismatch(Box::new(LatencyProblem::Stages {
            pipeline: Symbol::from("p"),
            latency: BigInt::from(2),
            stages: 1,
        }))
    );
    assert_eq!(error_text(&source), "2");
    assert_eq!(
        failure.to_string(),
        "`p` has latency 2, but 1 `stage;` runs"
    );

    // Stages are counted as they run.
    let items = "pipeline p<const N: uint>(a: u<8>) -> u<8> latency 3 {
            for i in 0..N { stage; }
            a
        }";
    assert_eq!(
        message(&program(items, "y = p::<2>(a);")),
        "`p::<2>` has latency 3, but 2 `stage;` statements run"
    );

    // A call in the last stage ends after the latency.
    let items = "pipeline inc(x: u<8>) -> u<8> latency 1 { stage; x +% 1 }
        pipeline p(a: u<8>) -> u<8> latency 1 { stage; inc(a) }";
    let source = program(items, "y = p(a);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::LatencyMismatch(Box::new(LatencyProblem::Late {
            pipeline: Symbol::from("p"),
            latency: 1,
            stage: 2,
        }))
    );
    assert_eq!(error_text(&source), "inc(a)");
    assert_eq!(
        message(&source),
        "the result of `p` is in stage 2, after its latency 1"
    );

    // The latency is a `uint`.
    let items = "pipeline p(a: u<8>) -> u<8> latency true { a }";
    let source = program(items, "y = p(a);");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::ComptimeTypeMismatch(_)
    ));
    assert_eq!(error_text(&source), "true");
    let items = "pipeline p(a: u<8>) -> u<8> latency 0 - 1 { a }";
    assert_eq!(error_text(&program(items, "y = p(a);")), "0 - 1");
}

#[test]
fn not_in_pipeline() {
    let cases = [
        (
            "reg r: u<8>;",
            "reg r: u<8>;",
            "a pipeline cannot declare a register",
        ),
        (
            "mem m: [u<8>; 4];",
            "mem m: [u<8>; 4];",
            "a pipeline cannot declare a memory",
        ),
        (
            "comb { }",
            "comb { }",
            "a pipeline cannot contain a `comb` block",
        ),
        (
            "let x = Inc(a);",
            "Inc(a)",
            "a pipeline cannot instantiate a module",
        ),
        ("a = a;", "a = a;", "a pipeline cannot assign a signal"),
        (
            "let x: u<8>;",
            "let x: u<8>;",
            "a pipeline cannot declare a `let` without a value",
        ),
        (
            "let z = { let x: u<8>; a };",
            "let x: u<8>;",
            "a pipeline cannot declare a `let` without a value",
        ),
    ];
    for (statement, text, expected) in cases {
        let items = format!(
            "module Inc(x: in u<8>) -> (y: out u<8>) {{ y = x; }}
            pipeline p(a: u<8>) -> u<8> latency 0 {{ {statement} a }}"
        );
        let source = program(&items, "y = p(a);");
        assert!(
            matches!(lower_error(&source), ElabErrorKind::NotInPipeline(_)),
            "{statement}"
        );
        assert_eq!(error_text(&source), text);
        assert_eq!(message(&source), expected);
    }

    let items = "interface Bus { v: out bool }
        pipeline p(a: Bus) -> u<8> latency 0 { 0 }";
    assert_eq!(
        lower_error(&program(items, "y = p(a);")),
        ElabErrorKind::NotPackable(Symbol::from("Bus"))
    );
}

#[test]
fn stage_outside_pipeline() {
    let pipeline = "pipeline p(a: u<8>) -> u<8> latency 0 { a }";
    let cases = [
        // A module body, a `comb` block, a value block and a function.
        (pipeline.to_owned(), "stage; y = a;"),
        (pipeline.to_owned(), "comb { stage; y = a; }"),
        (pipeline.to_owned(), "y = { stage; a };"),
        (
            format!("{pipeline} fn f(x: u<8>) -> u<8> {{ stage; x }}"),
            "y = f(a);",
        ),
        // A nested block or a value block in a pipeline.
        (
            "pipeline p(a: u<8>) -> u<8> latency 1 { { stage; } a }".to_owned(),
            "y = p(a);",
        ),
        (
            "pipeline p(a: u<8>) -> u<8> latency 1 { let x = { stage; a }; x }".to_owned(),
            "y = p(a);",
        ),
    ];
    for (items, body) in cases {
        let source = program(&items, body);
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::StageOutsidePipeline,
            "{body}"
        );
        assert_eq!(error_text(&source), "stage;");
    }

    // Nor in a compile-time function.
    let source = "fn f(const n: uint) -> uint { stage; n }
        module M() -> (y: out u<8>) { y = f(1); }";
    assert_eq!(lower_error(source), ElabErrorKind::StageOutsidePipeline);
}

#[test]
fn bodies_end_in_a_value() {
    let items = "pipeline p(a: u<8>) -> u<8> latency 0 { let x = a; }";
    let source = program(items, "y = p(a);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ReturnMismatch {
            function: Symbol::from("p"),
            returns: true,
        }
    );
    assert_eq!(error_text(&source), "}");

    let items = "pipeline p(a: u<8>) -> u<8> latency 0 { return a; }";
    let source = program(items, "y = p(a);");
    assert_eq!(lower_error(&source), ElabErrorKind::ReturnOutsideFunction);
    assert_eq!(error_text(&source), "return a;");

    let items = "pipeline p(a: u<8>) -> u<8> latency 0 { a == 0 }";
    let source = program(items, "y = p(a);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(8),
            actual: Ty::Bool,
        }
    );
    assert_eq!(error_text(&source), "a == 0");
}

#[test]
fn call_arguments() {
    let items = "pipeline p(x: u<8>, z: u<8>) -> u<8> latency 0 { x -% z }";
    assert_eq!(
        trace(&program(items, "y = p(z: b, x: a);"), &[&[9, 2]]),
        [Some(7)]
    );

    let count = ElabErrorKind::ArgumentCount {
        callee: Symbol::from("p"),
        expected: 2,
        found: 1,
    };
    let cases = [
        ("y = p(a);", count, "p(a)"),
        (
            "y = p(x: a, w: b);",
            ElabErrorKind::UnknownName(Symbol::from("w")),
            "w",
        ),
        (
            "y = p(x: a, x: b);",
            ElabErrorKind::DuplicateName(Symbol::from("x")),
            "x",
        ),
        ("y = p(x: a, b);", ElabErrorKind::MixedArguments, "b"),
    ];
    for (body, kind, text) in cases {
        let source = program(items, body);
        assert_eq!(lower_error(&source), kind, "{body}");
        assert_eq!(error_text(&source), text, "{body}");
    }

    // Functions don't call pipelines.
    let items = "pipeline p(x: u<8>) -> u<8> latency 0 { x }
        fn f(x: u<8>) -> u<8> { p(x) }";
    let source = program(items, "y = f(a);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::NotInFunction("call a pipeline")
    );
    assert_eq!(error_text(&source), "p(x)");
}

#[test]
fn pipeline_names() {
    let source = "module p() -> (y: out u<8>) { y = 0; }
        pipeline p(a: u<8>) -> u<8> latency 0 { a }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName(Symbol::from("p"))
    );
    assert_eq!(error_text(source), "p");
    let start = lower_source(source).unwrap_err().span.start as usize;
    assert_eq!(
        start,
        source.find("pipeline p").unwrap() + "pipeline ".len()
    );

    let source = "pipeline p<a>(a: u<8>) -> u<8> latency 0 { a }
        module M() -> (y: out u<8>) { y = 0; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName(Symbol::from("a"))
    );
    assert_eq!(error_text(source), "a");
    assert_eq!(lower_source(source).unwrap_err().span.start, 14);

    let source = "pipeline p(a: u<8>, a: u<8>) -> u<8> latency 0 { a }
        module M() -> (y: out u<8>) { y = p(0, 0); }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::DuplicateName(Symbol::from("a"))
    );
    assert_eq!(error_text(source), "a");
    assert_eq!(lower_source(source).unwrap_err().span.start, 20);

    // No attribute is defined on a pipeline: it is never the top module.
    let source = "#[top] pipeline p(a: u<8>) -> u<8> latency 0 { a }
        module M() -> (y: out u<8>) { y = 0; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::UnknownName(Symbol::from("top"))
    );
    assert_eq!(error_text(source), "top");
}

#[test]
fn stage_registers_are_shared() {
    // `a` is delayed into stage 1, then from there into stage 3, along one
    // chain of registers.
    let items = "pipeline inc2(x: u<8>) -> u<8> latency 2 { stage; stage; x +% 1 }
        pipeline p(a: u<8>, b: u<8>) -> u<8> latency 3 {
          stage;
            let c = a +% inc2(b);
          stage;
          stage;
            c +% a
        }";
    let source = program(items, "y = p(a, b);");
    let design = lower_source(&source).unwrap();
    let names = ["a_s1", "b_s1", "a_s2", "a_s3"].map(|name| Some(name.to_owned()));
    assert_eq!(registers(module(&design, "p")), names);
    let ys = trace(&source, &[&[1, 2], &[0, 0], &[0, 0], &[0, 0]]);
    assert_eq!(ys, [None, None, None, Some(5)]);
}

#[test]
fn conditions_are_delayed_to_what_they_guard() {
    // The assertion runs in stage 1, so the condition `a == 0` it runs
    // under is delayed into stage 1.
    let items = "pipeline inc(x: u<8>) -> u<8> latency 1 { stage; x +% 1 }
        pipeline p(a: u<8>, b: u<8>) -> u<8> latency 1 {
            let r: u<8> = if a == 0 {
                assert inc(b) != 9;
                if inc(b) == 0 { 1 } else { 2 }
            } else {
                3
            };
          stage;
            r
        }";
    let source = program(items, "y = p(a, b);");
    let design = lower_source(&source).unwrap();
    let pipeline = module(&design, "p");
    let is_register = |node: NodeId| matches!(pipeline.node(node).kind, NodeKind::Reg { .. });

    let assertion = &pipeline.assertions[0];
    assert!(
        assertion
            .path
            .iter()
            .all(|&(condition, _)| is_register(condition))
    );
    assert_eq!(assertion.path.len(), 1);

    // The stage's registers are poison until an edge loads them, and the
    // assertion reads them, so the run starts with an edge of reset.
    let ys = trace_after(1, &source, &[&[0, 255], &[0, 1], &[1, 1]]);
    assert_eq!(ys, [Some(1), Some(1), Some(2)]);
}

#[test]
fn latencies_are_bounded() {
    // No body runs this many `stage;` statements. `d` is lowered after `p`,
    // once its domain is inferred, so the call is checked first.
    let items = "pipeline d<const N: uint, domain D>(x: u<8> @D) -> u<8> @D latency N @D { x }
        pipeline p(a: u<8>) -> u<8> latency 0 { let z = d::<100000000>(a); a }";
    let source = program(items, "y = p(a);");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ElaborationLimit(Limit::Steps(Symbol::from("d::<100000000>")))
    );
    assert_eq!(error_text(&source), "d::<100000000>(a)");
}
