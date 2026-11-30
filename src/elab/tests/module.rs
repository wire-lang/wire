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
    assert_eq!(module.node(module.outputs[1].driver).width, 1);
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
    assert!(position(module.outputs[1].driver) < position(module.outputs[0].driver));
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
        lower_error(&format!("#[test(cycles = 3)] {module}")),
        ElabErrorKind::Unsupported(_)
    ));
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
