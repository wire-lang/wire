use super::*;

/// A module with inputs `c: bool`, `s: u<2>` and `x: u<8>`, output `y: u<8>`, and `body`.
fn program(items: &str, body: &str) -> String {
    format!(
        "{items}
        module Top(c: in bool, s: in u<2>, x: in u<8>) -> (y: out u<8>) {{ {body} }}"
    )
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// `y` for each `(c, s, x)` of `inputs`.
fn outputs(source: &str, inputs: &[[u64; 3]]) -> Vec<u64> {
    inputs
        .iter()
        .map(|inputs| simulate(source, inputs)[0])
        .collect()
}

#[test]
fn an_if_branch_takes_the_type_of_either_other() {
    for body in [
        "let v = if c { 0 } else { x }; y = v;",
        "let v = if c { x } else { 0 }; y = v;",
    ] {
        let source = program("", body);
        let expected = match body.contains("{ 0 } else") {
            true => vec![0, 7],
            false => vec![7, 0],
        };
        assert_eq!(
            outputs(&source, &[[1, 0, 7], [0, 0, 7]]),
            expected,
            "{body}"
        );
    }

    // A hex literal, `dontcare`, a nested `if` and a computed constant have no type of their own.
    let source = program(
        "const K: uint = 2;",
        "let a = if c { 0x1 } else { x };
        let b = if c { if s[0] { 3 } else { K + 2 } } else { x };
        let d = if c { dontcare } else { x };
        let e = if c { let k = 2; k + 1 } else { x };
        y = a ^ b ^ d ^ e;",
    );
    assert_eq!(outputs(&source, &[[0, 0, 7]]), vec![0]);
    let design = lower_source(&source).unwrap();
    assert_eq!(design.top().outputs[0].width, 8);
}

#[test]
fn a_match_arm_takes_the_type_of_a_later_one() {
    let source = program(
        "",
        "let v = match s { 0 => 9, n if n[0] => if n[1] { 4 } else { 6 }, _ => x };
        y = v;",
    );
    assert_eq!(
        outputs(&source, &[[0, 0, 7], [0, 1, 7], [0, 2, 7], [0, 3, 7]]),
        vec![9, 6, 7, 4]
    );

    // A generate `match` whose guard reads hardware.
    let chain = program(
        "const K: uint = 0;",
        "let v = match K { 0 if c => 3, _ => x }; y = v;",
    );
    assert_eq!(outputs(&chain, &[[1, 0, 7], [0, 0, 7]]), vec![3, 7]);

    // An arm's value may be its own compile-time binding.
    let binding = program(
        "const K: uint = 3;",
        "let v = match K { n if c => n, _ => x }; y = v;",
    );
    assert_eq!(outputs(&binding, &[[1, 0, 7], [0, 0, 7]]), vec![3, 7]);

    // Arms after one that takes every value never run, even when typed later.
    let unreached = program("", "let v = match s { _ => 0, 1 => x }; y = v;");
    assert_eq!(outputs(&unreached, &[[0, 1, 7]]), vec![0]);
}

#[test]
fn a_function_branch_takes_the_type_of_the_other() {
    let source = program(
        "fn pick(c: bool, x: u<8>) -> u<8> { let v = if c { 3 } else { x }; v }",
        "y = pick(c, x);",
    );
    assert_eq!(outputs(&source, &[[1, 0, 7], [0, 0, 7]]), vec![3, 7]);
}

#[test]
fn branches_without_a_type_of_their_own() {
    let neither = program("", "let v = if c { 1 } else { 2 }; y = v;");
    assert_eq!(lower_error(&neither), ElabErrorKind::UnsizedValue);
    assert_eq!(error_text(&neither), "1");

    let arms = program("", "let v = match s { 0 => 1, _ => 2 }; y = v;");
    assert_eq!(lower_error(&arms), ElabErrorKind::UnsizedValue);
    assert_eq!(error_text(&arms), "1");

    // The branch that takes the other's type must fit it.
    let wide = program("", "let v = if c { 300 } else { x }; y = v;");
    assert!(matches!(
        lower_error(&wide),
        ElabErrorKind::ValueOutOfRange { .. }
    ));
    assert_eq!(error_text(&wide), "300");
}
