use super::*;

const CLOG2: &str = "fn clog2(const n: uint) -> uint {
    if n <= 1 { return 0; }
    1 + clog2((n + 1) / 2)
}";

const FUNCTIONS: &str = "fn max(a: u<8>, b: u<8>) -> u<8> { if a > b { a } else { b } }

fn popcount(x: u<8>, const lo: uint, const n: uint) -> u<4> {
    if n == 1 { return x[lo] as u<4>; }
    let half = n / 2;
    popcount(x, lo, half) +% popcount(x, lo + half, n - half)
}

fn scale(x: u<8>, const shift: uint) -> u<8> { x >> shift }

module Inc(x: in u<8>) -> (y: out u<8>) { y = x +% 1; }";

/// `items`, `FUNCTIONS` and a top module with inputs `a` and `b` whose body is `body`.
fn program(items: &str, body: &str) -> String {
    format!(
        "{items}
        {FUNCTIONS}
        #[top]
        module M(a: in u<8>, b: in u<8>) -> (y: out u<8>) {{ {body} }}"
    )
}

/// The value of `expr` in a file with `items`, as a `u<16>`.
fn value(items: &str, expr: &str) -> u64 {
    let source = format!("{items}\nmodule M() -> (y: out u<16>) {{ y = {expr}; }}");
    simulate(&source, &[])[0]
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

#[test]
fn compile_time_calls() {
    for (n, expected) in [(1, 0), (2, 1), (3, 2), (4, 2), (5, 3), (1000, 10)] {
        assert_eq!(value(CLOG2, &format!("clog2({n})")), expected, "clog2({n})");
    }

    let constant = format!("{CLOG2}\nconst D: uint = clog2(1000);");
    assert_eq!(value(&constant, "D"), 10);

    let width = format!("{CLOG2}\nmodule M(a: in u<4>) -> (y: out u<clog2(12)>) {{ y = a; }}");
    assert_eq!(lower_source(&width).unwrap().top().outputs[0].width, 4);

    let fact = "fn fact(const n: uint) -> uint { if n == 0 { 1 } else { n * fact(n - 1) } }";
    assert_eq!(value(fact, "fact(5)"), 120);

    let bad = "fn bad(const n: uint) -> uint { if n > 0 { return 1; } }";
    assert_eq!(value(bad, "bad(2)"), 1);
    let source = format!("{bad}\nmodule M() -> (y: out u<16>) {{ y = bad(0); }}");
    let failure = lower_source(&source).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::ReturnMismatch {
            function: Symbol::from("bad"),
            returns: true
        }
    );
    assert_eq!(failure.message, "`bad` must return a value here");
    // The path through the body ends at its closing brace.
    assert_eq!(failure.span.start as usize, bad.len() - 1);

    let negative = format!("{CLOG2}\nmodule M() -> (y: out u<16>) {{ y = clog2(-1); }}");
    assert_eq!(
        lower_error(&negative),
        ElabErrorKind::ComptimeTypeMismatch {
            name: Symbol::from("n"),
            expected: "a `uint`"
        }
    );
}

#[test]
fn hardware_calls() {
    let max = program("", "y = max(a, b);");
    for (a, b) in [(3, 9), (200, 7), (5, 5)] {
        assert_eq!(simulate(&max, &[a, b]), [a.max(b)], "max({a}, {b})");
    }

    let ones = program("", "y = popcount(a, 0, 8) as u<8>;");
    assert_eq!(simulate(&ones, &[0b1100_1000, 0]), [3]);
    assert_eq!(simulate(&ones, &[0xff, 0]), [8]);

    let named = program("", "y = scale(shift: 2, x: a);");
    assert_eq!(simulate(&named, &[200, 0]), [50]);

    // Locals may shadow parameters and earlier locals. A typed `const` is a constant node.
    let shadow = "fn bump(x: u<8>) -> u<8> {
        let x = x +% 1;
        const K: u<8> = 2;
        let x = x +% K;
        x
    }";
    assert_eq!(simulate(&program(shadow, "y = bump(a);"), &[5, 0]), [8]);

    // A call to a function that returns nothing is a statement, in `comb` blocks too.
    let check = "fn check(x: u<8>) { let unused = x; }";
    assert_eq!(simulate(&program(check, "check(a); y = b;"), &[1, 2]), [2]);
    assert_eq!(
        simulate(&program(check, "comb { check(a); y = b; }"), &[1, 2]),
        [2]
    );

    let peek = program("fn peek() -> u<8> { a }", "y = peek();");
    assert_eq!(
        lower_error(&peek),
        ElabErrorKind::UnknownName(Symbol::from("a"))
    );
    assert_eq!(error_text(&peek), "a");
}

#[test]
fn argument_errors() {
    assert_eq!(
        lower_error(&program("", "y = max(a);")),
        ElabErrorKind::ArgumentCount {
            callee: Symbol::from("max"),
            expected: 2,
            found: 1
        }
    );
    assert_eq!(
        lower_error(&program("", "y = max(a, b: b);")),
        ElabErrorKind::MixedArguments
    );
    assert_eq!(
        lower_error(&program("", "y = max(a: a, c: b);")),
        ElabErrorKind::UnknownName(Symbol::from("c"))
    );
    assert_eq!(
        lower_error(&program("", "y = max(a: a, a: b);")),
        ElabErrorKind::DuplicateName(Symbol::from("a"))
    );

    // A `const` parameter's argument must be compile-time.
    let scale = program("", "y = scale(a, a);");
    assert_eq!(
        lower_error(&scale),
        ElabErrorKind::UnknownName(Symbol::from("a"))
    );
    assert_eq!(
        lower_source(&scale).unwrap_err().labels[0].1,
        "`a` is a signal, not a compile-time value"
    );

    let uint = program("fn f(n: uint) -> u<8> { 0 }", "y = f(3);");
    assert_eq!(
        lower_error(&uint),
        ElabErrorKind::NotPackable(Symbol::from("uint"))
    );

    // `T` stands nowhere in the parameters or the return type.
    let generic = program("fn id<T>(x: u<8>) -> u<8> { x }", "y = id(a);");
    assert_eq!(
        lower_error(&generic),
        ElabErrorKind::InvalidGenericArgument(crate::elab::error::GenericProblem::Uninferred(
            Symbol::from("T")
        ))
    );
}

#[test]
fn what_functions_cannot_do() {
    let not_in_function = |item: &str| lower_error(&program(item, "y = f(a);"));
    assert_eq!(
        not_in_function("fn f(x: u<8>) -> u<8> { reg r: u<8>; x }"),
        ElabErrorKind::NotInFunction("declare a register")
    );
    assert_eq!(
        not_in_function("fn f(x: u<8>) -> u<8> { comb { } x }"),
        ElabErrorKind::NotInFunction("contain a `comb` block")
    );
    assert_eq!(
        not_in_function("fn f(x: u<8>) -> u<8> { Inc(x) }"),
        ElabErrorKind::NotInFunction("instantiate a module")
    );
    assert_eq!(
        not_in_function("fn f(x: u<8>) -> u<8> { assert x > 0; x }"),
        ElabErrorKind::Unsupported("assertions")
    );

    assert_eq!(
        lower_error(&program("", "y = a; return 1;")),
        ElabErrorKind::ReturnOutsideFunction
    );
    assert_eq!(
        not_in_function("fn f(x: u<8>) -> u<8> { { return 1; } }"),
        ElabErrorKind::ReturnOutsideFunction
    );

    let value = program("fn g(x: u<8>) { x }", "g(a); y = a;");
    assert_eq!(
        lower_error(&value),
        ElabErrorKind::ReturnMismatch {
            function: Symbol::from("g"),
            returns: false
        }
    );
    assert_eq!(error_text(&value), "x");

    let nothing = program("fn g(x: u<8>) {}", "y = g(a);");
    assert_eq!(
        lower_error(&nothing),
        ElabErrorKind::NotPackable(Symbol::from("()"))
    );

    assert_eq!(
        not_in_function("fn f(x: u<8>) -> u<8> { if x > 0 { } x }"),
        ElabErrorKind::HardwareControlOutsideComb
    );
}

#[test]
fn limits() {
    let recursive = "fn r(const n: uint) -> uint { r(n + 1) }";
    let source = format!("{recursive}\nmodule M() -> (y: out u<16>) {{ y = r(0); }}");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ElaborationLimit(Limit::Depth)
    );

    // The range is longer than the steps left, so the loop fails before its first iteration.
    let spin = "fn spin(const n: uint) -> uint { for i in 0..20_000_000 {} n }";
    let source = format!("{spin}\nmodule M() -> (y: out u<16>) {{ y = spin(1); }}");
    assert!(matches!(
        lower_error(&source),
        ElabErrorKind::ElaborationLimit(Limit::Steps(_))
    ));
    assert_eq!(error_text(&source), "for i in 0..20_000_000 {}");
}

#[test]
fn value_blocks() {
    let mean = "module M(a: in u<8>, b: in u<8>) -> (y: out u<8>) {
        y = { let s = a + b; (s >> 1).trunc::<8>() };
    }";
    assert_eq!(simulate(mean, &[200, 56]), [128]);

    let comb = "module M(a: in u<8>) -> (y: out u<8>) { comb { let k = 3; y = a +% k; } }";
    assert_eq!(simulate(comb, &[254]), [1]);

    let width = "module M(a: in u<4>) -> (y: out u<{ let w = 2; w * 2 }>) { y = a; }";
    assert_eq!(lower_source(width).unwrap().top().outputs[0].width, 4);

    let shadow = "module M(a: in u<8>) -> (y: out u<8>) { y = { let a = 1; a }; }";
    assert_eq!(
        lower_error(shadow),
        ElabErrorKind::DuplicateName(Symbol::from("a"))
    );
}

#[test]
fn uint_is_not_a_hardware_type() {
    let source = "module M() -> (y: out u<8>) { let x: uint = 3; y = 0; }";
    let failure = lower_source(source).unwrap_err();
    assert_eq!(
        failure.kind,
        ElabErrorKind::NotPackable(Symbol::from("uint"))
    );
    assert_eq!(failure.message, "`uint` is not a hardware type");
}

#[test]
fn deferred_divisor_gap() {
    let source = "module M(a: in u<8>) -> (y: out u<8>) { y = a / if true { 0 } else { 1 }; }";
    assert_eq!(lower_error(source), ElabErrorKind::DivisionByZero);
}

#[test]
fn compile_time_functions_run_only_at_elaboration_time() {
    // A typed constant is its value, as an argument and in the body.
    let argument = format!("{CLOG2}\nconst K: u<8> = 12;");
    assert_eq!(value(&argument, "clog2(K)"), 4);

    let local = "fn f(const n: uint) -> uint { const K: u<8> = 3; n + K }";
    assert_eq!(value(local, "f(2)"), 5);
    assert_eq!(value(&format!("{local}\nconst D: uint = f(2);"), "D"), 5);

    let lets = "fn g(const n: uint) -> uint { let _ = n; let x: u<4> = 3; n + x }";
    assert_eq!(value(lets, "g(2)"), 5);

    // A typed `let` checks that its value fits.
    let wide = "fn h(const n: uint) -> uint { let x: u<4> = 16; n + x }";
    let source = format!("{wide}\nmodule M() -> (y: out u<16>) {{ y = h(1); }}");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::ValueOutOfRange { ty: Ty::U(4) }
    );

    // What isn't compile-time is reported where it is.
    let signal = program(CLOG2, "y = clog2(a);");
    assert_eq!(
        lower_error(&signal),
        ElabErrorKind::UnknownName(Symbol::from("a"))
    );
    assert_eq!(error_text(&signal), "a");

    let hardware = program(
        "fn twice(const n: uint) -> uint { max(n, n) }",
        "y = twice(1);",
    );
    assert_eq!(
        lower_error(&hardware),
        ElabErrorKind::Unsupported(
            "calls to functions that aren't compile-time in compile-time expressions"
        )
    );
    assert_eq!(error_text(&hardware), "max(n, n)");

    let destructuring = program(
        "fn pair(const n: uint) -> uint { let (p, q) = (n, n); p }",
        "y = pair(1);",
    );
    assert_eq!(
        lower_error(&destructuring),
        ElabErrorKind::Unsupported("destructuring in compile-time functions")
    );
    assert_eq!(error_text(&destructuring), "(p, q)");
}

#[test]
fn functions_that_return_nothing() {
    let check = "fn check(x: u<8>) {}";

    // A block at the end of the body runs as a block.
    let nested = format!("{check}\nfn g(x: u<8>) {{ {{ let t = x; check(t); }} }}");
    assert_eq!(simulate(&program(&nested, "g(a); y = b;"), &[1, 2]), [2]);

    let escape = format!("{check}\nfn g(x: u<8>) {{ {{ return; }} }}");
    assert_eq!(
        lower_error(&program(&escape, "g(a); y = b;")),
        ElabErrorKind::ReturnOutsideFunction
    );

    // A hardware `if` would be a multiplexer, which needs values.
    let choice =
        format!("{check}\nfn h(c: bool, x: u<8>) {{ if c {{ check(x) }} else {{ check(x) }} }}");
    assert_eq!(
        lower_error(&program(&choice, "h(a > b, a); y = b;")),
        ElabErrorKind::HardwareControlOutsideComb
    );
}

#[test]
fn attempts_that_need_hardware_give_back_their_steps() {
    // The block runs once while the sum is tried at compile time, and again when it is lowered.
    let source = "module M(a: in u<8>) -> (y: out u<8>) {
        y = { for i in 0..4_000_000 {} 3 } +% a;
    }";
    assert_eq!(simulate(source, &[1]), [4]);
}

#[test]
fn an_if_without_else_has_no_value_when_its_condition_is_false() {
    let width = "const N: uint = 2;
    module M(a: in u<8>) -> (y: out u<if N > 4 { 8 }>) { y = a; }";
    assert_eq!(
        lower_error(width),
        ElabErrorKind::NotPackable(Symbol::from("()"))
    );
    assert_eq!(error_text(width), "if N > 4 { 8 }");

    let value = "const N: uint = 2;
    module M(a: in u<8>) -> (y: out u<8>) { y = if N > 4 { a }; }";
    assert_eq!(
        lower_error(value),
        ElabErrorKind::NotPackable(Symbol::from("()"))
    );
    assert_eq!(error_text(value), "if N > 4 { a }");
}

#[test]
fn compile_time_bodies_check_statement_attributes() {
    let named = program(
        "fn f(const n: uint) -> uint { #[name(\"k\")] let k = n; k }",
        "y = f(2);",
    );
    assert_eq!(lower_error(&named), ElabErrorKind::Unsupported("`#[name]`"));

    let unknown = program(
        "fn f(const n: uint) -> uint { #[bogus] let k = n; k }",
        "y = f(2);",
    );
    assert_eq!(
        lower_error(&unknown),
        ElabErrorKind::UnknownName(Symbol::from("bogus"))
    );
}

#[test]
fn block_constants_refer_to_each_other_in_any_order() {
    let block = "{ const B: uint = A + 1; const A: uint = 2; B }";

    let function = format!("fn f() -> uint {block}");
    assert_eq!(value(&function, "f()"), 3);
    assert_eq!(value("", block), 3);

    let width = format!("module M(a: in u<3>) -> (y: out u<{block}>) {{ y = a; }}");
    assert_eq!(lower_source(&width).unwrap().top().outputs[0].width, 3);

    let comb = "module M(a: in u<8>) -> (y: out u<8>) {
        comb { const B: uint = A + 1; const A: uint = 2; y = a +% B; }
    }";
    assert_eq!(simulate(comb, &[1]), [4]);

    let hardware = program(
        "fn add(x: u<8>) -> u<8> { const K: u<8> = J + 1; const J: u<8> = 2; x +% K }",
        "y = add(a);",
    );
    assert_eq!(simulate(&hardware, &[1, 0]), [4]);

    // A name bound inside a constant's value hides the block's constants.
    let shadowed = "{ const N: uint = 3; const M: uint = { let N = 1; N + 1 }; M }";
    assert_eq!(value("", shadowed), 2);
}

#[test]
fn block_constants_see_the_names_at_the_start_of_their_block() {
    let function = "fn f() -> uint { const C: uint = k; let k = 3; C }";
    let source = format!("{function}\nmodule M() -> (y: out u<16>) {{ y = f(); }}");
    assert_eq!(
        lower_error(&source),
        ElabErrorKind::UnknownName(Symbol::from("k"))
    );

    let block = "module M() -> (y: out u<16>) { y = { const C: uint = k; let k = 3; C }; }";
    assert_eq!(
        lower_error(block),
        ElabErrorKind::UnknownName(Symbol::from("k"))
    );

    let cycle = "module M() -> (y: out u<16>) { y = { const A: uint = B; const B: uint = A; A }; }";
    assert!(matches!(
        lower_error(cycle),
        ElabErrorKind::ElaborationLimit(Limit::Constant(_))
    ));

    let twice = "module M() -> (y: out u<16>) { y = { const A: uint = 1; const A: uint = 2; A }; }";
    assert_eq!(
        lower_error(twice),
        ElabErrorKind::DuplicateName(Symbol::from("A"))
    );
}
