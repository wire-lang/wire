use super::*;

#[test]
fn lowers_combinational_logic() {
    let design = lower_source(
        "module Mix(a: in u<4>, b: in u<4>) -> (y: out u<4>, same: out bool) {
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
    let twice = lower_error("module M(a: in bool) -> (y: out bool) { y = a; y = a; }");
    assert!(matches!(twice, ElabErrorKind::MultipleDrivers(_)));

    let missing = lower_error("module M(a: in bool) -> (y: out bool) {}");
    assert!(matches!(missing, ElabErrorKind::UndrivenSignal(_)));
}

#[test]
fn statement_order_does_not_matter() {
    let design = lower_source(
        "module M(a: in bool) -> (y: out bool, z: out bool) {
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
        "module Loop(a: in bool) -> (x: out bool, y: out bool) {
            x = y ^ a;
            y = !x;
        }",
    );
    let ElabErrorKind::CombinationalLoop { path } = error else {
        panic!("expected a loop, got {error:?}")
    };
    assert_eq!(path.len(), 4);

    let error = lower_error("module M() -> (y: out bool) { y = y; }");
    assert!(matches!(
        error,
        ElabErrorKind::CombinationalLoop { path } if path.len() == 1
    ));
}

#[test]
fn a_register_breaks_a_loop() {
    lower_source(
        "module M() -> (count: out u<8>) {
            count = c;
            c.next = count +% 1;
            reg c: u<8> = 0;
        }",
    )
    .unwrap();
}

#[test]
fn only_outputs_can_be_assigned() {
    let error = lower_error("module M(a: in bool) -> (y: out bool) { a = true; y = a; }");
    assert_eq!(error, ElabErrorKind::NotAssignable(Symbol::from("a")));

    let error = lower_error("module M() -> (havled: out bool) { halved = true; }");
    assert_eq!(error, ElabErrorKind::UnknownName(Symbol::from("halved")));
}

#[test]
fn clock_and_reset_ports_clash_with_data_ports() {
    let error = lower_error(
        "module M(clk: in bool) -> (q: out bool) { reg r: bool = false; r.next = clk; q = r; }",
    );
    assert_eq!(error, ElabErrorKind::DuplicateName(Symbol::from("clk")));

    let error = lower_error(
        "module M(a: in bool) -> (rst: out bool) { reg r: bool = false; r.next = a; rst = r; }",
    );
    assert_eq!(error, ElabErrorKind::DuplicateName(Symbol::from("rst")));

    // Without registers no domain is in use, so there are no clock ports.
    lower_source("module M(clk: in bool) -> (rst: out bool) { rst = clk; }").unwrap();
}

#[test]
fn rejects_duplicate_names() {
    let error = lower_error("module M(a: in bool) -> (a: out bool) { a = a; }");
    assert!(matches!(error, ElabErrorKind::DuplicateName(_)));

    let error = lower_error("module M(a: in bool, a: in bool) -> (y: out bool) { y = a; }");
    assert!(matches!(error, ElabErrorKind::DuplicateName(_)));
}

#[test]
fn rejects_unknown_attributes() {
    let module = "module M() -> (y: out bool) { y = true; }";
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
            "#[test(cycles = 3)] module t(a: in bool) {{}} {module}"
        )),
        ElabErrorKind::InvalidTest(_)
    ));
    assert_eq!(
        lower_error(&format!("#[top] #[top] {module}")),
        ElabErrorKind::DuplicateName(Symbol::from("top"))
    );
    assert_eq!(
        lower_error("module M() -> (y: out bool) { #[keep] #[keep] y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("keep"))
    );
    assert_eq!(
        lower_error(&format!("#[top] domain D {{ clock: c }} {module}")),
        ElabErrorKind::UnknownName(Symbol::from("top"))
    );
    assert_eq!(
        lower_error("module M() -> (y: out bool) { #[keep] y = true; }"),
        ElabErrorKind::UnknownName(Symbol::from("keep"))
    );
    assert_eq!(
        lower_error("module M() -> (y: out bool) { comb { #[keep] y = true; } }"),
        ElabErrorKind::UnknownName(Symbol::from("keep"))
    );
}

#[test]
fn built_in_type_names_are_names_of_every_file() {
    let structure = "struct uint { v: bool }
    module M() -> (y: out u<8>) { y = 0; }";
    let failure = lower_source(structure).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::DuplicateName(Symbol::from("uint"))
    );
    assert_eq!(failure.labels[0].1, "`uint` is a built-in type");

    let generic = "module M<const u: uint>() -> (y: out bool) { y = true; }";
    assert_eq!(
        lower_error(generic),
        ElabErrorKind::DuplicateName(Symbol::from("u"))
    );

    for item in [
        "type int = s<8>;",
        "fn Index() -> uint { 1 }",
        "const str: uint = 1;",
        "domain bool { clock: c, reset: none }",
        "module s() -> (y: out bool) { y = true; }",
    ] {
        let source = format!("{item}\n#[top] module M() -> (y: out bool) {{ y = true; }}");
        assert!(
            matches!(lower_error(&source), ElabErrorKind::DuplicateName(_)),
            "{item}"
        );
    }
}

#[test]
fn std_and_this_are_reserved() {
    for (source, name) in [
        ("module this() -> (y: out bool) { y = true; }", "this"),
        (
            "domain std { clock: clk, reset: rst sync high } module M() -> (y: out bool) { y = true; }",
            "std",
        ),
        (
            "domain D { clock: this, reset: rst sync high } module M() -> (y: out bool) { y = true; }",
            "this",
        ),
        (
            "domain D { clock: clk, reset: std sync high } module M() -> (y: out bool) { y = true; }",
            "std",
        ),
        (
            "const this: uint = 1; module M() -> (y: out bool) { y = true; }",
            "this",
        ),
        (
            "struct std { a: bool } module M() -> (y: out bool) { y = true; }",
            "std",
        ),
        (
            "struct S { this: bool } module M(p: in S) -> (y: out bool) { y = true; }",
            "this",
        ),
        (
            "enum E { std, B } module M(e: in E) -> (y: out bool) { y = true; }",
            "std",
        ),
        (
            "enum E { A { this: bool } } module M(e: in E) -> (y: out bool) { y = true; }",
            "this",
        ),
        (
            "fn std() -> bool { true } module M() -> (y: out bool) { y = true; }",
            "std",
        ),
        (
            "fn f(this: bool) -> bool { this } module M() -> (y: out bool) { y = f(true); }",
            "this",
        ),
        (
            "fn f() -> bool { let std = true; std } module M() -> (y: out bool) { y = f(); }",
            "std",
        ),
        (
            "module M<const this: uint>() -> (y: out bool) { y = true; }",
            "this",
        ),
        (
            "module M(std: in bool) -> (y: out bool) { y = std; }",
            "std",
        ),
        ("module M() -> (this: out bool) { this = true; }", "this"),
        (
            "module M() -> (y: out bool) { reg this: bool = false; this.next = this; y = this; }",
            "this",
        ),
        (
            "module M() -> (y: out bool) { mem std: [bool; 2]; y = std.read(0); }",
            "std",
        ),
        (
            "module M() -> (y: out bool) { let this = true; y = this; }",
            "this",
        ),
        (
            "module M() -> (y: out bool) { comb { let std = true; y = std; } }",
            "std",
        ),
        (
            "module M() -> (y: out bool) { y = { let this = true; this }; }",
            "this",
        ),
        (
            "module M(a: in u<2>) -> (y: out bool) { y = match a { std => std == 0 }; }",
            "std",
        ),
        (
            "module M() -> (y: out [bool; 2]) { for this in 0..2 { y[this] = true; } }",
            "this",
        ),
        (
            "module M() -> (y: out bool) { comb { for std in 0..1 { y = true; } } }",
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
            format!("module {name}() -> (y: out bool) {{ y = true; }}"),
            format!("module M({name}: in bool) -> (y: out bool) {{ y = {name}; }}"),
            format!("module M() -> ({name}: out bool) {{ {name} = true; }}"),
            format!("module M() -> (y: out bool) {{ let {name} = true; y = {name}; }}"),
            format!(
                "module M() -> (y: out bool) {{ reg {name}: bool = false; {name}.next = !{name}; y = {name}; }}"
            ),
            format!("module M() -> (y: out bool) {{ mem {name}: [bool; 2]; y = {name}.read(0); }}"),
            format!(
                "module I() -> (y: out bool) {{ y = true; }} #[top] module M() -> (y: out bool) {{ let {name} = I(); y = {name}.y; }}"
            ),
            format!(
                "domain D {{ clock: {name} }} module M() -> (y: out bool @D) {{ reg r: bool @D = false; r.next = !r; y = r; }}"
            ),
            format!(
                "domain D {{ clock: clk, reset: {name} sync high }} module M() -> (y: out bool @D) {{ reg r: bool @D = false; r.next = !r; y = r; }}"
            ),
            format!(
                "struct S {{ {name}: bool }} module M(p: in S) -> (y: out bool) {{ y = true; }}"
            ),
            format!("module M() -> (y: out bool) {{ y = {{ let {name} = true; {name} }}; }}"),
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
    let top = "#[top] module Top(a: in bool) -> (y: out bool) { y = a; }";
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
        (
            "extern module X(process: in bool) -> (y: out bool);",
            "process",
        ),
        (
            "module M<T>(a: in T) -> (y: out T) { reg super: T = a; super.next = a; y = super; }",
            "super",
        ),
        (
            "module M<T>(a: in T) -> (y: out T) { comb { for semaphore in 0..1 { y = a; } } }",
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
        #[top] module Top(a: in bool) -> (y: out bool) { y = b; }";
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
