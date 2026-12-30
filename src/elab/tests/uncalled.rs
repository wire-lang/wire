use super::*;
use crate::compile::{Checked, Source, check_sources};
use crate::diagnostics::Diagnostic;

const TOP: &str = "#[top] module Top(a: u<4>) -> (y: u<4>) @Sys { y = a; }";

/// What `wire check` finds in the program of the one file `source`.
fn check(source: &str) -> Checked {
    let sources = [Source {
        package: Vec::new(),
        id: SourceId::new(0),
        text: source,
        directory: std::path::PathBuf::new(),
        file: Symbol::from(""),
    }];
    check_sources(&sources, None, None)
}

/// Each error `wire check` finds in `items` and `TOP`: its kind, the text
/// its span covers, and its labels.
fn labelled(items: &str) -> Vec<(&'static str, String, Vec<String>)> {
    let source = format!("{TOP}\n{items}");
    let errors = check(&source).errors.into_iter().map(Diagnostic::from);
    errors
        .map(|found| {
            let span = found.span;
            let text = source[span.start as usize..span.end as usize].to_owned();
            let labels = found.labels.into_iter().map(|(_, label)| label.to_string());
            (found.code, text, labels.collect())
        })
        .collect()
}

/// `labelled` without the labels.
fn errors(items: &str) -> Vec<(&'static str, String)> {
    let errors = labelled(items).into_iter();
    errors.map(|(kind, text, _)| (kind, text)).collect()
}

fn one(kind: &'static str, text: &str) -> Vec<(&'static str, String)> {
    vec![(kind, text.to_owned())]
}

#[test]
fn a_function_nothing_calls_is_checked() {
    assert_eq!(
        labelled("fn f(a: u<4>) -> u<8> { a }"),
        [("TypeMismatch", "a".to_owned(), vec![])]
    );
    assert_eq!(errors("fn f(a: u<4>) -> u<4> { a +% 1 }"), []);
    assert_eq!(
        errors("fn f(a: u<4>) -> u<4> { b }"),
        one("UnknownName", "b")
    );
    assert_eq!(
        errors("fn f(a: Nope) -> u<4> { 0 }"),
        one("UnknownName", "Nope")
    );
    assert_eq!(
        errors("fn f(n: uint) -> u<4> { 0 }"),
        one("NotPackable", "uint")
    );
    assert_eq!(
        errors("fn f(a: u<4>) -> u<4> { let b = a; }"),
        one("ReturnMismatch", "}")
    );
    assert_eq!(
        errors(
            "enum E { P, Q(u<4>) }
            fn f(e: E) -> u<4> { match e { E::Q(v) => v } }"
        ),
        one("NonExhaustiveMatch", "match e { E::Q(v) => v }")
    );
    assert_eq!(
        errors("fn f(a: u<4>) { assert a != 3; assert 1 == 2; }"),
        one("StaticAssertFailed", "1 == 2")
    );
}

#[test]
fn a_parameter_has_no_domain() {
    let domains = "domain A { clock: aclk, reset: none } domain B { clock: bclk, reset: none }";
    assert_eq!(
        errors(&format!(
            "{domains} fn f(a: u<4>, b: u<4>) -> u<4> {{ let c: u<4> @A = a; b & c }}"
        )),
        []
    );
    assert_eq!(
        errors(&format!(
            "{domains}
            fn f(a: u<4>, b: u<4>) -> u<4> {{
                let c: u<4> @A = a;
                let d: u<4> @B = b;
                c & d
            }}"
        )),
        one("DomainMismatch", "c & d")
    );
}

#[test]
fn a_choice_may_be_between_domains() {
    let domains = "domain A { clock: aclk, reset: none } domain B { clock: bclk, reset: none }";
    let pinned = "let p: u<4> @A = x; let q: u<4> @B = y;";
    let pick = format!(
        "{domains} fn f(x: u<4>, y: u<4>, c: bool) -> u<4> {{ {pinned} if c {{ p }} else {{ q }} }}"
    );
    assert_eq!(errors(&pick), []);
    let crossing = "#[crossing] module X(x: u<4> @A, y: u<4> @B, c: bool) -> (z: u<4>) @A {
        reg r: u<4>;
        r.next = f(x, y, c);
        z = r;
    }";
    assert_eq!(errors(&format!("{pick} {crossing}")), []);

    let body = |body: &str| {
        errors(&format!(
            "{domains} fn f(x: u<4>, y: u<4>) -> bool {{ {pinned} {body} }}"
        ))
    };
    assert_eq!(body("match p { 0 => q[0], _ => p[0] }"), []);
    assert_eq!(body("p[q[1:0]]"), []);
    assert_eq!(
        body("if x == 0 { p == q } else { true }"),
        one("DomainMismatch", "p == q")
    );
}

#[test]
fn a_compile_time_function_without_parameters_is_run() {
    assert_eq!(errors("fn f() -> uint { 3 }"), []);
    assert_eq!(
        labelled("fn f() -> uint { 1 / 0 }"),
        [("DivisionByZero", "0".to_owned(), vec![])]
    );
}

#[test]
fn a_function_with_a_const_parameter_has_its_signature_checked() {
    assert_eq!(errors("fn f(const n: uint) -> uint { nope }"), []);
    assert_eq!(errors("fn f(const n: uint, a: u<4>) -> u<4> { nope }"), []);
    assert_eq!(
        errors("fn f(const n: uint) -> Nope { 0 }"),
        one("UnknownName", "Nope")
    );
    assert_eq!(
        errors("fn f(const n: Nope) -> uint { 0 }"),
        one("UnknownName", "Nope")
    );
    assert_eq!(
        errors("fn f(const n: uint, a: Nope) -> u<4> { 0 }"),
        one("UnknownName", "Nope")
    );
}

#[test]
fn generic_parameters_take_their_defaults() {
    let narrow = "fn f<const N: uint = 4>(a: u<N>) -> u<8> { a }";
    assert_eq!(errors(narrow), one("TypeMismatch", "a"));
    assert_eq!(errors("fn f<const N: uint>(a: u<N>) -> u<8> { a }"), []);
    assert_eq!(errors("fn f<T, const N: uint = 4>(a: T) -> u<N> { a }"), []);

    // A test, or a constant, that calls it with other arguments checks those.
    let test = "#[test(cycles = 1)] module t() { let a: u<8> = 3; assert f(a) == 3; }";
    assert_eq!(errors(&format!("{narrow} {test}")), []);
    let constant = "fn f<const N: uint = 4>() -> uint { assert N == 8; N } const K = f::<8>();";
    assert_eq!(errors(constant), []);
}

#[test]
fn what_is_checked_does_not_depend_on_the_order_of_declarations() {
    let narrow = "fn f<const N: uint = 4>(a: u<N>) -> u<8> { a }";
    let caller = "fn g(a: u<8>) -> u<8> { f(a) }";
    let module = "module M(a: u<8>) -> (y: u<8>) @Sys { y = f(a); }";
    let expected = one("TypeMismatch", "a");
    assert_eq!(errors(&format!("{narrow} {caller}")), expected);
    assert_eq!(errors(&format!("{caller} {narrow}")), expected);
    assert_eq!(errors(&format!("{narrow} {module}")), expected);
    assert_eq!(errors(&format!("{module} {narrow}")), expected);
}

#[test]
fn a_called_function_is_reported_once_with_its_call() {
    let found = labelled(
        "fn f(a: u<4>) -> u<8> { a }
        module M(a: u<4>) -> (y: u<8>) @Sys { y = f(a); }",
    );
    let label = "in `f`, called here".to_owned();
    assert_eq!(found, [("TypeMismatch", "a".to_owned(), vec![label])]);

    // `f` is not called when its argument has an error.
    let found = errors(
        "fn f(a: u<4>) -> u<8> { a }
        module M(a: u<4>) -> (y: u<8>) @Sys { y = f(nope); }",
    );
    let expected = [one("UnknownName", "nope"), one("TypeMismatch", "a")];
    assert_eq!(found, expected.concat());
}

#[test]
fn each_check_has_its_own_budget() {
    let slow = |name: &str| format!("fn {name}() -> uint {{ for i in 0..6_000_000 {{}} 3 }}");
    assert_eq!(errors(&format!("{} {}", slow("f"), slow("g"))), []);

    let source = format!("{TOP} fn f() -> uint {{ for i in 0..20_000_000 {{}} 3 }}");
    let messages: Vec<String> = check(&source)
        .errors
        .iter()
        .map(|failure| failure.to_string())
        .collect();
    assert_eq!(messages, ["elaborating `f` takes more than 10000000 steps"]);
}

#[test]
fn the_check_counts_as_a_call_for_unreachable_arms() {
    let warnings = |body: &str| -> Vec<&'static str> {
        let source = format!("{TOP} fn f(a: u<2>) -> u<2> {{ {body} }}");
        let warnings = check(&source).warnings.into_iter();
        warnings.map(|warning| warning.kind.into()).collect()
    };
    assert_eq!(warnings("match a { _ => 1, 2 => 3 }"), ["UnreachableArm"]);
    assert_eq!(warnings("match a { 2 => 3, _ => 1 }"), [""; 0]);
    // An arm in a check with an error counts as reachable.
    assert_eq!(
        warnings("let b = match a { _ => a, 2 => a }; b + nope"),
        [""; 0]
    );
}

#[test]
fn other_commands_do_not_check_it() {
    let source = format!("{TOP} fn f(a: u<4>) -> u<8> {{ a }}");
    assert!(lower_source(&source).is_ok());
}
