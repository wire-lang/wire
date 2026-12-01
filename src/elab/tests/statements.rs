use super::*;

fn module(body: &str) -> String {
    format!(
        "fn id(const n: uint) -> uint {{ n }}
        #[top]
        module M(a: in u<4>, c: in bool, v: in [u<4>; 2]) -> (y: out u<4>) {{ {body} }}"
    )
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The labels of `source`'s error.
fn labels(source: &str) -> Vec<String> {
    let error = lower_source(source).unwrap_err();
    error.labels.into_iter().map(|(_, label)| label).collect()
}

#[test]
fn only_calls_and_valueless_expressions_are_statements() {
    assert_eq!(simulate(&module("id(1); y = a;"), &[3]), [3]);
    assert_eq!(simulate(&module("{ id(1); } y = a;"), &[3]), [3]);

    for (body, text) in [
        ("a +% 1; y = a;", "a +% 1"),
        ("a; y = a;", "a"),
        ("comb { a; y = a; }", "a"),
        ("v[0]; y = a;", "v[0]"),
    ] {
        let source = module(body);
        assert_eq!(lower_error(&source), ElabErrorKind::UnusedValue, "{body}");
        assert_eq!(error_text(&source), text, "{body}");
    }

    let function = "fn f(x: u<4>) -> u<4> { x; x }
        #[top]
        module M(a: in u<4>) -> (y: out u<4>) { y = f(a); }";
    assert_eq!(lower_error(function), ElabErrorKind::UnusedValue);
    assert_eq!(error_text(function), "x");

    let constant = "fn f(const n: uint) -> uint { n + 1; n }
        #[top]
        module M() -> (y: out u<4>) { y = f(2); }";
    assert_eq!(lower_error(constant), ElabErrorKind::UnusedValue);
    assert_eq!(error_text(constant), "n + 1");
}

#[test]
fn only_functions_can_be_called() {
    let signal = module("y = a(1);");
    assert_eq!(
        lower_error(&signal),
        ElabErrorKind::NotCallable(Some(Symbol::from("a")))
    );
    assert_eq!(error_text(&signal), "a");
    assert_eq!(
        lower_source(&signal).unwrap_err().to_string(),
        "`a` cannot be called"
    );

    let element = module("y = v[0](1);");
    assert_eq!(lower_error(&element), ElabErrorKind::NotCallable(None));
    assert_eq!(error_text(&element), "v[0]");
    assert_eq!(
        lower_source(&element).unwrap_err().to_string(),
        "this value cannot be called"
    );

    assert_eq!(
        lower_error(&module("y = nothing(1);")),
        ElabErrorKind::UnknownName(Symbol::from("nothing"))
    );
}

#[test]
fn blocks_without_a_value_are_unit() {
    for (body, text, label) in [
        ("y = { };", "{ }", "a block without a tail has no value"),
        (
            "y = if c { 1 };",
            "if c { 1 }",
            "an `if` without `else` has no value",
        ),
        ("y = comb { };", "comb { }", "a `comb` block has no value"),
    ] {
        let source = module(body);
        assert!(
            matches!(lower_error(&source), ElabErrorKind::NotPackable(_)),
            "{body}"
        );
        assert_eq!(error_text(&source), text, "{body}");
        assert_eq!(labels(&source), [label], "{body}");
    }
}

#[test]
fn only_modules_and_comb_blocks_declare_valueless_lets() {
    let block = module("y = { let t: u<4>; t = a; t };");
    assert_eq!(
        lower_error(&block),
        ElabErrorKind::NotInValueBlock("declare a `let` without a value")
    );
    assert_eq!(error_text(&block), "let t: u<4>;");

    let function = "fn f(x: u<4>) -> u<4> { let t: u<4>; t = x; t }
        #[top]
        module M(a: in u<4>) -> (y: out u<4>) { y = f(a); }";
    assert_eq!(
        lower_error(function),
        ElabErrorKind::NotInFunction("declare a `let` without a value")
    );
}
