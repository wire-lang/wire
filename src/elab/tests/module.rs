use super::*;

#[test]
fn lowers_combinational_logic() {
    let design = lower_source(
        "module Mix(a: u<4>, b: u<4>) -> (y: u<4>, same: bool) {
            y = (a ^ b) +% 1;
            same = a == b;
        }",
    )
    .unwrap();
    let module = design.top();

    assert_eq!(module.outputs.len(), 2);
    assert_eq!(module.node(module.outputs[1].node()).width, 1);
}

#[test]
fn rejects_double_and_missing_drivers() {
    let twice = lower_error("module M(a: bool) -> (y: bool) { y = a; y = a; }");
    assert!(matches!(twice, ElabErrorKind::MultipleDrivers(_)));

    let missing = lower_error("module M(a: bool) -> (y: bool) {}");
    assert!(matches!(missing, ElabErrorKind::UndrivenSignal(_)));
}

#[test]
fn statement_order_does_not_matter() {
    let design = lower_source(
        "module M(a: bool) -> (y: bool, z: bool) {
            y = !z;
            z = a;
        }",
    )
    .unwrap();
    let module = design.top();

    let position = |id: NodeId| module.order.iter().position(|&other| other == id).unwrap();
    assert!(position(module.outputs[1].node()) < position(module.outputs[0].node()));
}

#[test]
fn rejects_combinational_loops() {
    let error = lower_error(
        "module Loop(a: bool) -> (x: bool, y: bool) {
            x = y ^ a;
            y = !x;
        }",
    );
    let ElabErrorKind::CombinationalLoop { path } = error else {
        panic!("expected a loop, got {error:?}")
    };
    assert_eq!(path.len(), 4);

    let error = lower_error("module M() -> (y: bool) { y = y; }");
    assert!(matches!(
        error,
        ElabErrorKind::CombinationalLoop { path } if path.len() == 1
    ));
}

#[test]
fn a_register_breaks_a_loop() {
    lower_source(
        "module M() -> (count: u<8>) {
            count = c;
            c.next = count +% 1;
            reg c: u<8> = 0;
        }",
    )
    .unwrap();
}

#[test]
fn only_outputs_can_be_assigned() {
    let error = lower_error("module M(a: bool) -> (y: bool) { a = true; y = a; }");
    assert_eq!(error, ElabErrorKind::NotAssignable(Symbol::from("a")));

    let error = lower_error("module M() -> (havled: bool) { halved = true; }");
    assert_eq!(error, ElabErrorKind::UnknownName(Symbol::from("halved")));
}

#[test]
fn clock_and_reset_ports_clash_with_data_ports() {
    let error = lower_error(
        "module M(clk: bool) -> (q: bool) { reg r: bool = false; r.next = clk; q = r; }",
    );
    assert_eq!(error, ElabErrorKind::DuplicateName(Symbol::from("clk")));

    let error = lower_error(
        "module M(a: bool) -> (rst: bool) { reg r: bool = false; r.next = a; rst = r; }",
    );
    assert_eq!(error, ElabErrorKind::DuplicateName(Symbol::from("rst")));

    // Without registers no domain is in use, so there are no clock ports.
    lower_source("module M(clk: bool) -> (rst: bool) { rst = clk; }").unwrap();
}

#[test]
fn rejects_duplicate_names() {
    let error = lower_error("module M(a: bool) -> (a: bool) { a = a; }");
    assert!(matches!(error, ElabErrorKind::DuplicateName(_)));

    let error = lower_error("module M(a: bool, a: bool) -> (y: bool) { y = a; }");
    assert!(matches!(error, ElabErrorKind::DuplicateName(_)));
}

#[test]
fn rejects_unknown_attributes() {
    let module = "module M() -> (y: bool) { y = true; }";
    assert_eq!(
        lower_error(&format!("#[crosing] {module}")),
        ElabErrorKind::UnknownName(Symbol::from("crosing"))
    );
    assert_eq!(
        lower_error(&format!("#[top(yes)] {module}")),
        ElabErrorKind::UnexpectedArguments(Symbol::from("top"))
    );
    assert!(matches!(
        lower_error(&format!(
            "#[test(cycles = 3)] module t(a: bool) {{}} {module}"
        )),
        ElabErrorKind::InvalidTest(_)
    ));
    assert_eq!(
        lower_error(&format!("#[top] #[top] {module}")),
        ElabErrorKind::DuplicateName(Symbol::from("top"))
    );
    assert_eq!(
        lower_error("module M() -> (y: bool) { #[keep] #[keep] y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("keep"))
    );
    assert_eq!(
        lower_error(&format!("#[top] domain D {{ clock: c }} {module}")),
        misplaced("top")
    );
    let misplaced_encoding = "#[encoding(one_hot)] enum E: u<4> { A, B }
        module M() -> (y: E) { y = E::A; }";
    let error = lower_source(misplaced_encoding).unwrap_err();
    assert_eq!(
        error.message,
        "`#[encoding]` is defined only on an enum with no tag type, no discriminants and no payloads"
    );
    let kind: &'static str = (&error.kind).into();
    assert_eq!(kind, "UnknownName");
    assert_eq!(
        lower_error("module M() -> (y: bool) { #[keep] y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("keep"))
    );
    assert_eq!(
        lower_error("module M() -> (y: bool) { comb { #[keep] y = true; } }"),
        ElabErrorKind::UnknownName(Symbol::from("keep"))
    );
}

#[test]
fn built_in_type_names_are_names_of_every_file() {
    let structure = "struct uint { v: bool }
    module M() -> (y: u<8>) { y = 0; }";
    let failure = lower_source(structure).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::DuplicateName(Symbol::from("uint"))
    );
    assert_eq!(failure.labels[0].1, "`uint` is a built-in type");

    let generic = "module M<const u: uint>() -> (y: bool) { y = true; }";
    assert_eq!(
        lower_error(generic),
        ElabErrorKind::DuplicateName(Symbol::from("u"))
    );

    for item in [
        "type int = s<8>;",
        "fn Index() -> uint { 1 }",
        "const str: uint = 1;",
        "domain bool { clock: c, reset: none }",
        "module s() -> (y: bool) { y = true; }",
    ] {
        let source = format!("{item}\n#[top] module M() -> (y: bool) {{ y = true; }}");
        assert!(
            matches!(lower_error(&source), ElabErrorKind::DuplicateName(_)),
            "{item}"
        );
    }
}

#[test]
fn std_and_this_are_reserved() {
    for (source, name) in [
        ("module this() -> (y: bool) { y = true; }", "this"),
        (
            "domain std { clock: clk, reset: rst sync high } module M() -> (y: bool) { y = true; }",
            "std",
        ),
        (
            "domain D { clock: this, reset: rst sync high } module M() -> (y: bool) { y = true; }",
            "this",
        ),
        (
            "domain D { clock: clk, reset: std sync high } module M() -> (y: bool) { y = true; }",
            "std",
        ),
        (
            "const this: uint = 1; module M() -> (y: bool) { y = true; }",
            "this",
        ),
        (
            "struct std { a: bool } module M() -> (y: bool) { y = true; }",
            "std",
        ),
        (
            "struct S { this: bool } module M(p: S) -> (y: bool) { y = true; }",
            "this",
        ),
        (
            "enum E { std, B } module M(e: E) -> (y: bool) { y = true; }",
            "std",
        ),
        (
            "enum E { A { this: bool } } module M(e: E) -> (y: bool) { y = true; }",
            "this",
        ),
        (
            "fn std() -> bool { true } module M() -> (y: bool) { y = true; }",
            "std",
        ),
        (
            "fn f(this: bool) -> bool { this } module M() -> (y: bool) { y = f(true); }",
            "this",
        ),
        (
            "fn f() -> bool { let std = true; std } module M() -> (y: bool) { y = f(); }",
            "std",
        ),
        (
            "module M<const this: uint>() -> (y: bool) { y = true; }",
            "this",
        ),
        ("module M(std: bool) -> (y: bool) { y = std; }", "std"),
        ("module M() -> (this: bool) { this = true; }", "this"),
        (
            "module M() -> (y: bool) { reg this: bool = false; this.next = this; y = this; }",
            "this",
        ),
        (
            "module M() -> (y: bool) { mem std: [bool; 2]; y = std.read(0); }",
            "std",
        ),
        (
            "module M() -> (y: bool) { let this = true; y = this; }",
            "this",
        ),
        (
            "module M() -> (y: bool) { comb { let std = true; y = std; } }",
            "std",
        ),
        (
            "module M() -> (y: bool) { y = { let this = true; this }; }",
            "this",
        ),
        (
            "module M(a: u<2>) -> (y: bool) { y = match a { std => std == 0 }; }",
            "std",
        ),
        (
            "module M() -> (y: [bool; 2]) { for this in 0..2 { y[this] = true; } }",
            "this",
        ),
        (
            "module M() -> (y: bool) { comb { for std in 0..1 { y = true; } } }",
            "std",
        ),
    ] {
        let result = lower_source(source).map(|_| ()).map_err(|error| error.kind);
        assert_eq!(
            result,
            Err(ElabErrorKind::ReservedName(Symbol::from(name))),
            "{source}"
        );
    }
    assert_eq!(
        ElabErrorKind::ReservedName(Symbol::from("this")).to_string(),
        "`this` is reserved: Verilator rejects it as a name"
    );
}

#[test]
fn names_verilator_rejects_are_reserved() {
    for name in ["super", "mailbox", "process", "randomize", "semaphore"] {
        for source in [
            format!("module {name}() -> (y: bool) {{ y = true; }}"),
            format!("module M({name}: bool) -> (y: bool) {{ y = {name}; }}"),
            format!("module M() -> ({name}: bool) {{ {name} = true; }}"),
            format!("module M() -> (y: bool) {{ let {name} = true; y = {name}; }}"),
            format!(
                "module M() -> (y: bool) {{ reg {name}: bool = false; {name}.next = !{name}; y = {name}; }}"
            ),
            format!("module M() -> (y: bool) {{ mem {name}: [bool; 2]; y = {name}.read(0); }}"),
            format!(
                "module I() -> (y: bool) {{ y = true; }} #[top] module M() -> (y: bool) {{ let {name} = I(); y = {name}.y; }}"
            ),
            format!(
                "domain D {{ clock: {name} }} module M() -> (y: bool @D) {{ reg r: bool @D = false; r.next = !r; y = r; }}"
            ),
            format!(
                "domain D {{ clock: clk, reset: {name} sync high }} module M() -> (y: bool @D) {{ reg r: bool @D = false; r.next = !r; y = r; }}"
            ),
            format!("struct S {{ {name}: bool }} module M(p: S) -> (y: bool) {{ y = true; }}"),
            format!("module M() -> (y: bool) {{ y = {{ let {name} = true; {name} }}; }}"),
        ] {
            let error = lower_source(&source).unwrap_err();
            assert_eq!(
                error.kind,
                ElabErrorKind::ReservedName(Symbol::from(name)),
                "{source}"
            );
            let span = &source[error.span.start as usize..error.span.end as usize];
            assert_eq!(span, name, "{source}");
        }
    }
    assert_eq!(
        ElabErrorKind::ReservedName(Symbol::from("super")).to_string(),
        "`super` is reserved: Verilator rejects it as a name"
    );
    assert_eq!(
        ElabErrorKind::ReservedName(Symbol::from("process")).to_string(),
        "`process` is reserved: it brings in Verilator's built-in package `std`"
    );
}

#[test]
fn declarations_nothing_elaborates_are_checked_for_reserved_names() {
    let top = "#[top] module Top(a: bool) -> (y: bool) { y = a; }";
    for (item, name) in [
        ("struct S { this: bool }", "this"),
        ("enum E { process, B }", "process"),
        ("enum E { A { super: bool } }", "super"),
        (
            "enum E { A(bool) } struct S { a: [bool; { let mailbox = 2; mailbox }] }",
            "mailbox",
        ),
        ("interface I { semaphore: out bool }", "semaphore"),
        ("fn f() -> bool { let process = true; process }", "process"),
        (
            "fn f(a: (bool, bool)) -> bool { let (randomize, _) = a; randomize }",
            "randomize",
        ),
        (
            "fn f(a: u<2>) -> bool { match a { mailbox => true } }",
            "mailbox",
        ),
        ("extern module X(process: bool) -> (y: bool);", "process"),
        (
            "module M<T>(a: T) -> (y: T) { reg super: T = a; super.next = a; y = super; }",
            "super",
        ),
        (
            "module M<T>(a: T) -> (y: T) { comb { for semaphore in 0..1 { y = a; } } }",
            "semaphore",
        ),
    ] {
        let source = format!("{item}\n{top}");
        let error = lower_source(&source).unwrap_err();
        assert_eq!(
            error.kind,
            ElabErrorKind::ReservedName(Symbol::from(name)),
            "{item}"
        );
        assert_eq!(
            &source[error.span.start as usize..error.span.end as usize],
            name,
            "{item}"
        );
        assert_eq!(
            error.message,
            ElabErrorKind::ReservedName(Symbol::from(name)).to_string()
        );
    }
}

#[test]
fn a_reserved_name_nothing_elaborates_is_reported_with_other_errors() {
    let source = "struct S { process: bool }
        #[top] module Top(a: bool) -> (y: bool) { y = b; }";
    let errors = compile(SourceId::new(0), source).unwrap_err();
    let kinds: Vec<String> = errors
        .iter()
        .map(|error| match error {
            CompileError::Elab(error) => format!("{:?}", error.kind),
            other => other.to_string(),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "UnknownName(Symbol(\"b\"))",
            "ReservedName(Symbol(\"process\"))"
        ]
    );
}

/// The source text the error's primary span covers.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

#[test]
fn a_port_takes_its_direction_from_its_list() {
    let written = |source: &str| match lower_error(source) {
        ElabErrorKind::InvalidDirection(DirectionProblem::Written(word)) => word,
        other => panic!("expected InvalidDirection, found {other:?}"),
    };
    for (source, word) in [
        ("module M(a: in bool) -> (y: bool) { y = a; }", "in"),
        ("module M(a: bool) -> (y: out bool) { y = a; }", "out"),
        ("module M(a: bool, y: out bool) { y = a; }", "out"),
        (
            "module M(a: bool) -> (b: in bool, y: bool) { y = a; }",
            "in",
        ),
        (
            "extern module E(a: in bool) -> (y: bool);\n#[top] module M() {}",
            "in",
        ),
    ] {
        assert_eq!(written(source), word, "{source}");
        assert_eq!(error_text(source), word, "{source}");
    }

    // A module nothing instantiates is checked too.
    let unreached = "module Unused<const N: uint>(a: u<N>) -> (y: out u<N>) { y = a; }
        #[top] module M(a: bool) -> (y: bool) { y = a; }";
    assert_eq!(written(unreached), "out");

    let source = "module M(a: in bool) -> (y: bool) { y = a; }";
    assert_eq!(
        lower_source(source).unwrap_err().message,
        "a module's port takes no `in`: the ports before `->` are inputs, and those after it are outputs"
    );

    // An interface's fields keep their directions.
    let source = "interface I { v: out bool, r: in bool }
        module M(a: bool) -> (i: I) { i.v = a && i.r; }";
    assert!(lower_source(source).is_ok());
}

#[test]
fn an_inout_port_after_the_arrow_is_rejected() {
    let source = "#[top] module M(a: bool) -> (pad: inout bool, y: bool) { y = a; }";
    assert_eq!(
        lower_error(source),
        ElabErrorKind::InvalidDirection(DirectionProblem::Output("pad".into()))
    );
    assert_eq!(error_text(source), "inout");
    assert_eq!(
        lower_source(source).unwrap_err().message,
        "`inout` port `pad` must be in the first list, before `->`"
    );
}
