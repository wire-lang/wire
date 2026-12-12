use super::*;

const FUNCTIONS: &str = "fn inc(x: u<8>) -> u<8> { x +% 1 }
fn narrow(x: u<4>) -> u<4> { x }
fn twice<T>(x: T) -> T { x +% x }
fn apply(const f: fn(u<8>) -> u<8>, x: u<8>) -> u<8> { f(x) }";

/// The value of `expr` in a file with `items`, as a `u<16>`.
fn value(items: &str, expr: &str) -> u64 {
    let source = format!("{items}\nmodule M() -> (y: out u<16>) {{ y = {expr}; }}");
    simulate(&source, &[])[0]
}

/// `items`, `FUNCTIONS` and a top module with input `a` whose body is `body`.
fn program(items: &str, body: &str) -> String {
    format!(
        "{items}
        {FUNCTIONS}
        #[top]
        module M(a: in u<8>, i: in u<2>) -> (y: out u<8>) {{ {body} }}"
    )
}

/// The error `source` fails with, rendered.
fn message(source: &str) -> String {
    lower_source(source).unwrap_err().to_string()
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The names of the modules `source` elaborates to.
fn module_names(source: &str) -> Vec<String> {
    let design = lower_source(source).unwrap();
    design
        .modules
        .iter()
        .map(|module| module.name.to_string())
        .collect()
}

#[test]
fn strings_tuples_and_arrays() {
    let items = "const T = (3, (true, 7), \"hi\");
        const A = [1, 2, 3] ++ [4];
        const S = \"ab\" ++ \"cd\";";
    assert_eq!(value(items, "T.0 + T.1.1"), 10);
    assert_eq!(value(items, "A.len() * 10 + S.len()"), 44);
    assert_eq!(value(items, "A[3]"), 4);
    assert_eq!(value(items, "[[1, 2], [3, 4]][1][0]"), 3);
    assert_eq!(value(items, "\"\".len()"), 0);
    assert_eq!(value(items, "([] ++ [5]).len()"), 1);

    let equal = |expr: &str| value(items, &format!("if {expr} {{ 1 }} else {{ 0 }}"));
    assert_eq!(equal("S == \"abcd\""), 1);
    assert_eq!(equal("T == (3, (true, 7), \"hi\")"), 1);
    assert_eq!(equal("T != (3, (true, 7), \"ho\")"), 1);
    assert_eq!(equal("[1, 2] == [1, 2, 3]"), 0);
    assert_eq!(equal("A == [1, 2, 3, 4]"), 1);

    // A tuple or array constant compares part by part where it is a value.
    let typed =
        format!("{items}\nconst P: (u<4>, bool) = (1, true);\nconst B: [u<4>; 2] = [1, 2];");
    let equal = |expr: &str| {
        let items = format!("{typed}\nconst R: uint = if {expr} {{ 1 }} else {{ 0 }};");
        value(&items, "R")
    };
    assert_eq!(equal("P == (1, true)"), 1);
    assert_eq!(equal("P == (1, true, 3)"), 0);
    assert_eq!(equal("[1, 2] == B"), 1);
    assert_eq!(equal("B != [1, 2, 3]"), 1);

    let strings =
        "fn code(const s: str) -> uint { match s { \"add\" => 1, \"sub\" => 2, _ => 3 } }";
    assert_eq!(value(strings, "code(\"sub\") * 10 + code(\"xor\")"), 23);
}

#[test]
fn comptime_operators_check_their_operands() {
    let constant = |item: &str| program(item, "y = a;");

    let plus = constant("const X = \"a\" + 1;");
    assert_eq!(message(&plus), "expected an integer, found a string");
    assert_eq!(error_text(&plus), "\"a\"");

    let concat = constant("const X = [1] ++ \"a\";");
    assert_eq!(message(&concat), "expected an array, found a string");
    assert_eq!(error_text(&concat), "\"a\"");

    let compare = constant("const X = inc == inc;");
    assert_eq!(
        message(&compare),
        "expected a value that can be compared, found function `inc`"
    );
    assert_eq!(error_text(&compare), "inc");

    let length = constant("const X = 3.len();");
    assert_eq!(
        message(&length),
        "expected a comptime array, string or array constant, found `3`"
    );
    assert_eq!(error_text(&length), "3");

    let string = constant("const X = \"abc\"[1];");
    assert_eq!(message(&string), "expected an array, found a string");
    assert_eq!(error_text(&string), "\"abc\"");
    let tuple = constant("const X = (1, 2)[1];");
    assert_eq!(
        message(&tuple),
        "expected an array, found a tuple of 2 elements"
    );
    assert_eq!(error_text(&tuple), "(1, 2)");

    let out_of_range = program("const A = [1, 2, 3, 4];", "y = A[4];");
    assert_eq!(
        lower_error(&out_of_range),
        ElabErrorKind::IndexOutOfRange {
            index: 4,
            of: Symbol::from("an array of 4 elements")
        }
    );
    assert_eq!(error_text(&out_of_range), "4");
}

#[test]
fn comptime_types_check_values() {
    let constant = |item: &str| program(item, "y = a;");

    let element = constant("const X: (uint, bool) = (1, 2);");
    assert_eq!(
        lower_error(&element),
        ElabErrorKind::ComptimeTypeMismatch(Box::new(ComptimeMismatch {
            name: Some(Symbol::from("X")),
            expected: Symbol::from("a `bool`"),
            found: Symbol::from("`2`"),
        }))
    );
    assert_eq!(error_text(&element), "(1, 2)");

    let length = constant("const X: (uint, uint) = (1, 2, 3);");
    assert_eq!(
        message(&length),
        "`X` must be a `(uint, uint)`, found a tuple of 3 elements"
    );
    assert_eq!(error_text(&length), "(1, 2, 3)");

    let array = constant("const X: [u<8>; 3] = [1, 2];");
    assert_eq!(message(&array), "expected [u<8>; 3], found [u<8>; 2]");
    assert_eq!(error_text(&array), "[1, 2]");

    let typed = "fn f(const n: uint) -> uint { let t: (uint, uint) = (n, n + 1); t.1 }";
    assert_eq!(value(typed, "f(4)"), 5);

    let destructuring =
        "fn f(const n: uint) -> uint { let (p, (q, r)) = (n, (n + 1, n + 2)); p * q + r }";
    assert_eq!(value(destructuring, "f(2)"), 10);

    let shape = program(
        "fn f(const n: uint) -> uint { let (p, q) = (n, n, n); p }",
        "y = f(1);",
    );
    assert_eq!(
        message(&shape),
        "this pattern doesn't match `(uint, uint, uint)`"
    );
    assert_eq!(error_text(&shape), "(p, q)");

    // A `let` pattern must cover every value, whatever this one is.
    let refutable = program(
        "fn f(const n: uint) -> uint { let (1, x) = (1, n); x }",
        "y = f(1);",
    );
    assert_eq!(
        message(&refutable),
        "this match doesn't cover every value of `(uint, uint)`"
    );
    assert_eq!(error_text(&refutable), "(1, x)");

    let variants = "enum E { A(u<4>), B }
        enum One { Only(u<4>) }
        const X: E = E::A(3);
        const O: One = One::Only(5);";
    let variant = program(
        &format!("{variants}\nfn f(const n: uint) -> uint {{ let E::A(v) = X; v }}"),
        "y = f(1);",
    );
    assert_eq!(
        message(&variant),
        "this match doesn't cover every value of `E`"
    );
    assert_eq!(error_text(&variant), "E::A(v)");
    let only = format!("{variants}\nfn f(const n: uint) -> uint {{ let One::Only(v) = O; v + n }}");
    assert_eq!(value(&only, "f(1)"), 6);
}

#[test]
fn comptime_values_are_not_hardware() {
    let string = program("const S = \"hi\";", "y = S;");
    assert_eq!(
        lower_error(&string),
        ElabErrorKind::NotPackable(Symbol::from("str"))
    );
    assert_eq!(error_text(&string), "S");

    let function = program("", "y = inc;");
    assert_eq!(message(&function), "`fn inc` is not a hardware type");
    assert_eq!(error_text(&function), "inc");

    let port = "module M(a: in fn(u<8>) -> u<8>) -> (y: out u<8>) { y = 0; }";
    assert_eq!(message(port), "`fn(u<8>) -> u<8>` is not a hardware type");
    assert_eq!(error_text(port), "fn(u<8>) -> u<8>");

    for kind in ["type", "domain"] {
        let constant = format!("const X: {kind} = 1;\nmodule M() -> (y: out bool) {{ y = true; }}");
        assert_eq!(
            lower_error(&constant),
            ElabErrorKind::NotPackable(Symbol::from(kind))
        );
        assert_eq!(error_text(&constant), kind);
    }
}

#[test]
fn comptime_arrays_indexed_in_hardware() {
    let table = program("const TABLE = [10, 20, 30, 40];", "y = TABLE[i];");
    for (index, expected) in [(0, 10), (1, 20), (3, 40)] {
        assert_eq!(simulate(&table, &[0, index]), [expected]);
    }

    let flags = "const FLAGS = [true, false];
        module M(i: in u<1>) -> (y: out bool) { let f = FLAGS[i]; y = f; }";
    assert_eq!(simulate(flags, &[1]), [0]);

    let unsized_ = program("const TABLE = [1, 2, 3, 4];", "let t = TABLE[i]; y = t;");
    assert_eq!(lower_error(&unsized_), ElabErrorKind::UnsizedValue);
    assert_eq!(error_text(&unsized_), "TABLE");

    // A tuple or array literal keeps its written widths.
    let written = "module M() -> (y: out (u<4>, u<2>)) { y = (0b1010, 0b11); }";
    assert_eq!(simulate(written, &[]), [0b10_1011]);
}

#[test]
fn typed_aggregate_constants_at_compile_time() {
    let items = "struct Cfg { w: u<8>, deep: bool }
        enum Mode { Fast, Slow(u<4>) }
        const CFG: Cfg = Cfg { w: 6, deep: true };
        const PAIR: (u<4>, bool) = (5, false);
        const TABLE: [u<8>; 3] = [7, 8, 9];
        const MODE: Mode = Mode::Slow(3);
        const DEPTH: uint = match MODE { Mode::Fast => 1, Mode::Slow(n) => n * 2 };";
    assert_eq!(value(items, "DEPTH"), 6);
    assert_eq!(value(items, "TABLE[2] as u<16>"), 9);
    assert_eq!(value(items, "PAIR.0 as u<16>"), 5);

    let width = format!("{items}\nmodule M(a: in u<CFG.w>) -> (y: out u<CFG.w>) {{ y = a; }}");
    assert_eq!(lower_source(&width).unwrap().top().outputs[0].width, 6);

    let length = format!("{items}\nmodule M() -> (y: out [bool; TABLE[0]]) {{ y = [true; 7]; }}");
    assert_eq!(lower_source(&length).unwrap().top().outputs[0].width, 7);

    let length = format!("{items}\nmodule M() -> (y: out u<TABLE.len()>) {{ y = 0; }}");
    assert_eq!(lower_source(&length).unwrap().top().outputs[0].width, 3);

    // A function result or a constant is a reset value.
    let reset = format!(
        "{items}
        fn pair(const n: uint) -> (uint, bool) {{ (n, n > 2) }}
        module M() -> (y: out (u<4>, bool), z: out (u<4>, bool)) {{
            reg r: (u<4>, bool) = pair(3);
            reg s: (u<4>, bool) = PAIR;
            y = r;
            z = s;
        }}"
    );
    assert_eq!(simulate(&reset, &[]), [0b111, 0b1010]);

    // A generic struct literal takes its arguments from the declared type.
    let generic = "struct Boxed<const W: uint> { v: u<W> }
        const B: Boxed<4> = Boxed { v: 3 };
        module M() -> (y: out u<B.v>) { y = 0b111; }";
    assert_eq!(lower_source(generic).unwrap().top().outputs[0].width, 3);
}

#[test]
fn hardware_typed_const_parameters() {
    let module = "module Add<const K: u<4>>(a: in u<8>) -> (y: out u<8>) { y = a +% (K as u<8>); }";
    let fits = format!(
        "{module}\n#[top] module M(a: in u<8>) -> (y: out u<8>) {{ y = Add::<15>(Add::<1>(a)); }}"
    );
    assert_eq!(simulate(&fits, &[1]), [17]);
    assert!(module_names(&fits).contains(&"Add__K_15".to_string()));

    let wide =
        format!("{module}\n#[top] module M(a: in u<8>) -> (y: out u<8>) {{ y = Add::<16>(a); }}");
    assert_eq!(
        lower_error(&wide),
        ElabErrorKind::ValueOutOfRange { ty: Ty::U(4) }
    );
    assert_eq!(error_text(&wide), "16");

    let function = "fn add(x: u<8>, const k: u<4>) -> u<8> { x +% (k as u<8>) }";
    assert_eq!(
        simulate(&program(function, "y = add(a, 15);"), &[5, 0]),
        [20]
    );
    let wide = program(function, "y = add(a, 16);");
    assert_eq!(
        lower_error(&wide),
        ElabErrorKind::ValueOutOfRange { ty: Ty::U(4) }
    );
    assert_eq!(error_text(&wide), "16");

    // A struct constant is a hardware value of its type.
    let point = "struct P { a: u<4>, b: u<4> }
        module Pt<const K: P>(x: in u<8>) -> (y: out u<8>) { y = x +% (K.b as u<8>); }
        #[top]
        module M(a: in u<8>) -> (y: out u<8>) { y = Pt::<{P { a: 1, b: 15 }}>(Pt::<{P { a: 0, b: 1 }}>(a)); }";
    assert_eq!(simulate(point, &[5]), [21]);
    assert!(module_names(point).contains(&"Pt__K_x1f".to_string()));

    // Without braces, as an argument and as a default, it is the same instance.
    let bare = point.replace("Pt::<{P { a: 1, b: 15 }}>", "Pt::<P { a: 1, b: 15 }>");
    assert_eq!(simulate(&bare, &[5]), [21]);
    assert!(module_names(&bare).contains(&"Pt__K_x1f".to_string()));
    let default = point
        .replace("const K: P>", "const K: P = P { a: 1, b: 15 }>")
        .replace("Pt::<{P { a: 1, b: 15 }}>", "Pt");
    assert_eq!(simulate(&default, &[5]), [21]);
    let unknown = point.replace("Pt::<{P { a: 1, b: 15 }}>", "Pt::<P { a: 1, c: 15 }>");
    assert_eq!(
        lower_error(&unknown),
        ElabErrorKind::UnknownName(Symbol::from("c"))
    );
    assert_eq!(error_text(&unknown), "c");

    // A typed constant binds a type parameter.
    let infer = "const K: u<6> = 9;
        fn same<T>(const k: T) -> T { k }
        module M() -> (y: out u<6>) { y = same(K); }";
    assert_eq!(simulate(infer, &[]), [9]);

    let parts = "struct Cfg { w: u<6>, t: (bool, u<3>) }
        const C: Cfg = Cfg { w: 9, t: (true, 5) };
        const A: [u<5>; 2] = [3, 4];
        fn same<T>(const k: T) -> T { k }
        module M() -> (x: out u<6>, y: out u<6>, z: out u<3>, w: out u<5>) {
            x = same((C.w));
            y = same(C.w);
            z = same(C.t.1);
            w = same(A[1]);
        }";
    assert_eq!(simulate(parts, &[]), [9, 9, 5, 4]);
}

#[test]
fn function_values() {
    assert_eq!(simulate(&program("", "y = apply(inc, a);"), &[5, 0]), [6]);
    // A generic function takes its arguments from the expected function type.
    assert_eq!(
        simulate(&program("", "y = apply(twice, a);"), &[5, 0]),
        [10]
    );

    let stored = "const F: fn(u<8>) -> u<8> = inc;";
    assert_eq!(simulate(&program(stored, "y = F(a);"), &[1, 0]), [2]);
    let open = "const F = twice;";
    assert_eq!(simulate(&program(open, "y = F(a);"), &[3, 0]), [6]);

    let mismatch = program("", "y = apply(narrow, a);");
    assert_eq!(
        message(&mismatch),
        "`f` must be a `fn(u<8>) -> u<8>`, found function `narrow` of type `fn(u<4>) -> u<4>`"
    );
    assert_eq!(error_text(&mismatch), "narrow");

    let shape = |function: &str| {
        let source = program(function, "y = apply(f, a);");
        (message(&source), error_text(&source).to_owned())
    };
    assert_eq!(
        shape("fn f<T>(x: T, y: T) -> T { x +% y }"),
        (
            "`f` must be a `fn(u<8>) -> u<8>`, found function `f` with 2 parameters".to_owned(),
            "f".to_owned()
        )
    );
    assert_eq!(
        shape("fn f<T>(x: T) {}").0,
        "`f` must be a `fn(u<8>) -> u<8>`, found function `f` with no return value"
    );

    // A `const` parameter of a hardware type has no function type.
    let bump = "fn bump(const x: u<8>) -> u<8> { x +% 1 }";
    let passed = program(bump, "y = apply(bump, a);");
    assert_eq!(
        message(&passed),
        "`f` must be a `fn(u<8>) -> u<8>`, found function `bump`, whose parameter `x` is `const`"
    );
    assert_eq!(error_text(&passed), "bump");
    let held = format!("{bump}\nconst G = bump;");
    assert_eq!(simulate(&program(&held, "y = G(4);"), &[0, 0]), [5]);

    let turbofish = program(
        "fn call(const f: fn(u<8>) -> u<8>, x: u<8>) -> u<8> { f::<u<8>>(x) }",
        "y = call(inc, a);",
    );
    assert!(matches!(
        lower_error(&turbofish),
        ElabErrorKind::InvalidGenericArgument(_)
    ));
    assert_eq!(error_text(&turbofish), "u<8>");

    // A compile-time function takes compile-time functions.
    let fold = "fn add(const a: uint, const b: uint) -> uint { a + b }
        fn fold<const N: uint>(const f: fn(uint, uint) -> uint, const xs: [uint; N], const i: uint) -> uint {
            if i == N { 0 } else { f(xs[i], fold(f, xs, i + 1)) }
        }";
    assert_eq!(value(fold, "fold(add, [1, 2, 3, 4], 0)"), 10);
}

#[test]
fn mangled_names() {
    let items = "fn inc(x: u<8>) -> u<8> { x +% 1 }
        fn id<T>(x: T) -> T { x }
        module Map<const F: fn(u<8>) -> u<8>>(x: in u<8>) -> (y: out u<8>) { y = F(x); }
        module Tag<const NAME: str, const T: (uint, bool), const A: [uint; 3]>(x: in u<8>) -> (y: out u<8>) {
            y = x +% A[1];
        }
        module Long<const NAME: str>(x: in u<8>) -> (y: out u<8>) { y = x +% NAME.len(); }";
    let source = format!(
        "{items}
        #[top]
        module Top(a: in u<8>) -> (y0: out u<8>, y1: out u<8>, y2: out u<8>, y3: out u<8>, y4: out u<8>, y5: out u<8>) {{
            y0 = Map::<inc>(a);
            y1 = Map::<id>(a);
            y2 = Tag::<\"hi\", {{(1, true)}}, {{[1, 2, 3]}}>(a);
            y3 = Tag::<\"\", {{(0, false)}}, {{[0, 0, 0]}}>(a);
            y4 = Long::<\"a string argument long enough that the mangled name hashes it\">(a);
            y5 = Long::<\"x\">(a);
        }}"
    );
    let names = module_names(&source);
    assert_eq!(
        names[..4],
        [
            "Map__F_3inc",
            "Map__F_2id_u8",
            "Tag__NAME_s2_6869__T_t2_1_true__A_a3_1_2_3",
            "Tag__NAME_s0__T_t2_0_false__A_a3_0_0_0",
        ]
    );
    let hashed = names[4].strip_prefix("Long__NAME_h").unwrap();
    assert_eq!(hashed.len(), 16);
    assert!(hashed.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(simulate(&source, &[5]), [6, 5, 7, 5, 5 + 61, 6]);
}

/// `Name__h` and the hash of `mangled`: FNV-1a, then MurmurHash3's
/// finalizer.
fn hashed_name(name: &str, mangled: &str) -> String {
    let hash = mangled
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let hash = (hash ^ (hash >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    let hash = (hash ^ (hash >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    format!("{name}__h{:016x}", hash ^ (hash >> 33))
}

/// The mangled form of a string argument.
fn mangled_str(text: &str) -> String {
    let hex: String = text.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("s{}_{hex}", text.len())
}

#[test]
fn long_module_names_are_hashed() {
    let strings = ["a", "b", "c", "d"].map(|letter| letter.repeat(30));
    let arguments = strings.each_ref().map(|text| format!("\"{text}\""));
    let source = format!(
        "module Leaf<const A: str, const B: str, const C: str, const D: str, const N: uint>(x: in u<8>) -> (y: out u<8>) {{
            y = x ^ (N as u<8>);
        }}
        #[top]
        module Top(x: in u<8>) -> (y: out u<8>, z: out u<8>) {{
            y = Leaf::<{list}, 1>(x);
            z = Leaf::<{list}, 2>(x);
        }}",
        list = arguments.join(", ")
    );
    let unhashed = |n: u32| {
        let mut name = "Leaf".to_owned();
        for (param, text) in ["A", "B", "C", "D"].iter().zip(&strings) {
            name.push_str(&format!("__{param}_{}", mangled_str(text)));
        }
        format!("{name}__N_{n}")
    };
    assert_eq!(unhashed(1).len(), 281);
    let names = module_names(&source);
    assert_eq!(
        names[..2],
        [
            hashed_name("Leaf", &unhashed(1)),
            hashed_name("Leaf", &unhashed(2))
        ]
    );
    assert_ne!(names[0], names[1]);
    assert_eq!(names[0].len(), "Leaf__h".len() + 16);
    assert_eq!(simulate(&source, &[0x10]), [0x11, 0x12]);
}

#[test]
fn a_hashed_argument_counts_as_its_hash() {
    // Two arguments of 100 characters each hash to 17, so the name fits.
    let text = "x".repeat(50);
    let source = format!(
        "module Leaf<const A: str, const B: str, const N: uint>(x: in u<8>) -> (y: out u<8>) {{
            y = x ^ (N as u<8>);
        }}
        #[top]
        module Top(x: in u<8>) -> (y: out u<8>, z: out u<8>) {{
            y = Leaf::<\"{text}\", \"{text}\", 1>(x);
            z = Leaf::<\"{text}\", \"{text}\", 2>(x);
        }}"
    );
    let names = module_names(&source);
    assert!(names[0].starts_with("Leaf__A_h"), "{}", names[0]);
    assert!(names[0].contains("__B_h"), "{}", names[0]);
    assert!(names[0].ends_with("__N_1"), "{}", names[0]);
}

#[test]
fn names_are_hashed_from_121_characters() {
    // A module name of `length` characters with one argument of 64.
    let name_of = |length: usize| format!("M{}", "m".repeat(length - 1));
    let source = |length: usize| {
        let name = name_of(length);
        let a = "a".repeat(30);
        let b = "b".repeat(30);
        format!(
            "module {name}<const S: str>(x: in u<8>) -> (y: out u<8>) {{ y = x +% S.len(); }}
            #[top]
            module Top(x: in u<8>) -> (y: out u<8>, z: out u<8>) {{
                y = {name}::<\"{a}\">(x);
                z = {name}::<\"{b}\">(x);
            }}"
        )
    };
    let unhashed = |length: usize, letter: &str| {
        format!("{}__S_{}", name_of(length), mangled_str(&letter.repeat(30)))
    };

    assert_eq!(unhashed(52, "a").len(), 120);
    assert_eq!(
        module_names(&source(52))[..2],
        [unhashed(52, "a"), unhashed(52, "b")]
    );

    assert_eq!(unhashed(53, "a").len(), 121);
    assert_eq!(
        module_names(&source(53))[..2],
        [
            hashed_name(&name_of(53), &unhashed(53, "a")),
            hashed_name(&name_of(53), &unhashed(53, "b"))
        ]
    );
}

#[test]
fn growing_values_count_against_the_budget() {
    let source = "fn grow(const s: str, const k: uint) -> uint {
            if k == 0 { s.len() } else { grow(s ++ s, k - 1) }
        }
        module M() -> (y: out u<64>) { y = grow(\"ab\", 40); }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::ElaborationLimit(Limit::Steps(_))
    ));
}

#[test]
fn a_written_bool_is_the_bool_a_type_parameter_stands_for() {
    let source = "enum Light { Red, Green }
        fn step(light: Light, go: bool) -> Light { if go { Light::Green } else { light } }
        fn pair(a: bool, b: (bool, bool)) -> [bool; 2] { [a, b.0] }
        module Hold<S, I, const f: fn(S, I) -> S>(x: in I, s: in S) -> (y: out S) { y = f(s, x); }
        module Pairs<A, B, R, const f: fn(A, B) -> R>(a: in A, b: in B) -> (y: out R) { y = f(a, b); }
        #[top]
        module M(go: in bool, b: in (bool, bool)) -> (y: out Light, z: out [bool; 2]) {
            y = Hold::<Light, bool, step>(go, Light::Red);
            z = Pairs::<bool, (bool, bool), [bool; 2], pair>(go, b);
        }";
    assert_eq!(simulate(source, &[1, 0b10]), [1, 0b11]);
}

#[test]
fn a_variant_is_a_generic_argument() {
    let source = "enum Light { Red, Green }
        module Hold<const L: Light>() -> (y: out Light) { y = L; }
        #[top]
        module M() -> (y: out Light, z: out Light) {
            y = Hold::<Light::Green>();
            z = Hold::<{Light::Red}>();
        }";
    assert_eq!(simulate(source, &[]), [1, 0]);

    let payload = "enum Maybe { Some(u<4>), None }
        module Hold<const m: Maybe>() -> (y: out Maybe) { y = m; }
        #[top]
        module M() -> (y: out Maybe) { y = Hold::<Maybe::Some>(); }";
    assert_eq!(message(payload), "`m` expects a compile-time value");
    assert_eq!(error_text(payload), "Maybe::Some");
}

#[test]
fn explicit_const_arguments_bind_the_types_they_are_declared_with() {
    let source = "enum Light { Red, Green }
        fn step(light: Light, go: bool) -> (Light, u<4>) { (if go { Light::Green } else { light }, 9) }
        module Machine<S, I, O, const f: fn(S, I) -> (S, O), const init: S>(x: in I) -> (y: out O) {
            reg s: S = init;
            let (next, out) = f(s, x);
            s.next = next;
            y = out;
        }
        module Start<S, const init: S>() -> (y: out S) { y = init; }
        #[top]
        module M(go: in bool) -> (y: out u<4>, z: out Light) {
            y = Machine::<_, _, _, step, Light::Red>(go);
            z = Start::<_, Light::Green>();
        }";
    assert_eq!(simulate(source, &[1]), [9, 1]);
}

#[test]
fn an_explicit_type_must_agree_with_a_const_argument() {
    let source = "fn inc(x: u<8>) -> u<8> { x +% 1 }
        module Apply<T, const f: fn(T) -> T>(x: in T) -> (y: out T) { y = f(x); }
        #[top]
        module M(a: in u<4>) -> (y: out u<4>) { y = Apply::<u<4>, inc>(a); }";
    assert!(matches!(
        lower_error(source),
        ElabErrorKind::ComptimeTypeMismatch { .. }
    ));
    assert_eq!(error_text(source), "inc");
}
