use super::*;
use crate::elab::error::GenericProblem;

const ITEMS: &str = "struct Pair<T, U = T> { hi: T, lo: U }
enum Maybe<T> { None, Some(T) }
type Word<const W: uint> = u<W>;

fn swap<T>(p: Pair<T>) -> Pair<T> { Pair { hi: p.lo, lo: p.hi } }
fn or_else<T>(m: Maybe<T>, d: T) -> T { match m { Maybe::Some(v) => v, Maybe::None => d } }
fn id<T>(x: T) -> T { x }

module Hold<T>(x: in T) -> (y: out T) { y = x; }";

/// `ITEMS`, `items` and a top module with inputs `a: u<8>`, `b: u<8>` and `en: bool`.
fn program(items: &str, outputs: &str, body: &str) -> String {
    format!(
        "{ITEMS}
        {items}
        #[top]
        module Top(a: in u<8>, b: in u<8>, en: in bool) -> ({outputs}) {{ {body} }}"
    )
}

fn names(design: &Design) -> Vec<&str> {
    design
        .modules
        .iter()
        .map(|module| module.name.as_str())
        .collect()
}

/// How messages name each module: `Delay::<8>`.
fn written(design: &Design) -> Vec<&str> {
    design
        .modules
        .iter()
        .map(|module| module.written.as_str())
        .collect()
}

fn invalid(problem: GenericProblem) -> ElabErrorKind {
    ElabErrorKind::InvalidGenericArgument(problem)
}

fn uninferred(parameter: &str) -> ElabErrorKind {
    invalid(GenericProblem::Uninferred(Symbol::from(parameter)))
}

/// The text `source`'s error points at.
fn error_text(source: &str) -> &str {
    let span = lower_source(source).unwrap_err().span;
    &source[span.start as usize..span.end as usize]
}

/// The error's labels, each as the source text it points at.
fn labels(source: &str) -> Vec<(&str, String)> {
    let error = lower_source(source).unwrap_err();
    error
        .labels
        .into_iter()
        .map(|(span, label)| (&source[span.start as usize..span.end as usize], label))
        .collect()
}

#[test]
fn generic_structs_enums_and_aliases() {
    let source = program(
        "",
        "s: out Pair<u<8>>, w: out Word<9>, m: out u<8>",
        "s = swap(Pair { hi: a, lo: b });
        w = a as Word<9>;
        let mb: Maybe<u<8>> = if en { Maybe::Some(a) } else { Maybe::None };
        m = or_else(mb, 7);",
    );
    assert_eq!(simulate(&source, &[3, 5, 1]), vec![5 << 8 | 3, 3, 3]);
    assert_eq!(simulate(&source, &[3, 5, 0]), vec![5 << 8 | 3, 3, 7]);

    // A default sees the parameters before it, and an alias is the type it names.
    let defaults = program(
        "",
        "y: out u<12>",
        "let p: Pair<u<8>, u<4>> = Pair { hi: a, lo: 3 };
        let q: Pair<u<8>> = Pair { hi: a, lo: b };
        let w: Word<8> = q.lo;
        y = (p.hi ++ p.lo) +% (w as u<12>);",
    );
    assert_eq!(simulate(&defaults, &[1, 2, 0]), vec![(1 << 4 | 3) + 2]);
}

#[test]
fn instances_are_memoized_and_named_with_their_arguments() {
    let same = program(
        "",
        "y: out Pair<u<8>, u<8>>",
        "let p: Pair<u<8>> = Pair { hi: a, lo: b }; y = p;",
    );
    assert!(lower_source(&same).is_ok());

    let different = program(
        "",
        "y: out Pair<u<8>>",
        "let p: Pair<u<8>, u<4>> = Pair { hi: a, lo: 1 }; y = p;",
    );
    assert_eq!(
        lower_source(&different).unwrap_err().message,
        "expected Pair<u<8>, u<8>>, found Pair<u<8>, u<4>>"
    );

    let unknown = program("", "y: out u<8>", "y = Hold::<u<8>>(nope: a);");
    assert_eq!(
        lower_source(&unknown).unwrap_err().message,
        "`Hold::<u<8>>` has no input `nope`"
    );
}

#[test]
fn type_parameters_wherever_a_type_goes() {
    let items = "enum Color { Red, Green }
        struct Box<T, const N: uint> { items: [T; N] }
        module Store<T, const N: uint>(x: in T, i: in Index<N>) -> (y: out T, raw: out u<8>) {
            let b: Box<T, N> = Box { items: [x; N] };
            y = b.items[i];
            raw = T::from_bits(x.bits()).bits() as u<8>;
        }
        module Pick<E>(x: in u<1>) -> (y: out E) { y = E::from_bits(x); }";
    let source = program(
        items,
        "y: out u<8>, raw: out u<8>, c: out Color",
        "let s = Store::<u<8>, 4>(x: a, i: 2);
        y = s.y;
        raw = s.raw;
        c = Pick::<Color>(1);",
    );
    assert_eq!(simulate(&source, &[9, 0, 0]), vec![9, 9, 1]);
}

#[test]
fn inference_from_arguments_then_expected_type_then_defaults() {
    let items = "fn width<const W: uint>(x: u<W>) -> u<8> { W }
        fn length<const N: uint>(x: [u<4>; N]) -> u<8> { N }
        fn bound<const N: uint>(x: Index<N>) -> u<8> { N }
        struct Vec<const N: uint> { v: [u<4>; N] }
        fn size<const N: uint>(v: Vec<N>) -> u<8> { N }
        fn ones<const W: uint = 4>() -> u<W> { let z: u<W> = 0; !z }
        fn pair<T>(x: T) -> Pair<T> { Pair { hi: x, lo: x } }";
    let source = program(
        items,
        "w: out u<8>, n: out u<8>, i: out u<8>, v: out u<8>, o: out u<8>, d: out u<8>,
        s: out s<9>, p: out u<16>",
        "let arr: [u<4>; 3] = [1, 2, 3];
        let ix: Index<10> = 3;
        let vec: Vec<5> = Vec { v: [0; 5] };
        w = width(b ++ a);
        n = length(arr);
        i = bound(ix);
        v = size(vec);
        o = ones();
        d = ones() as u<8>;
        s = -id(a);
        let q = pair(a);
        p = q.hi ++ q.lo;",
    );
    // `-id(a)` passes `s<9>` down, but the argument binds `T` first.
    assert_eq!(
        simulate(&source, &[2, 1, 0]),
        vec![16, 3, 10, 5, 255, 15, bits(-2, 9), 2 << 8 | 2]
    );
}

#[test]
fn arguments_that_take_their_type_from_context() {
    let items = "fn second<U>(p: (u<8>, U)) -> U { p.1 }
        fn last<T, const N: uint>(v: [T; N]) -> T { v[N - 1] }
        fn keep<T>(ignored: T, kept: T) -> T { kept }
        struct Holder<T> { m: Maybe<T>, v: T }
        module Pick<T>(m: in Maybe<T>, d: in T) -> (y: out T) { y = or_else(m, d); }";
    let source = program(
        items,
        "o: out u<8>, s: out u<8>, l: out u<8>, h: out u<8>, i: out u<8>, e: out u<8>",
        "o = or_else(Maybe::None, a);
        s = second((3, b));
        l = last([7, a, b]);
        let holder = Holder { m: Maybe::None, v: b };
        h = or_else(holder.m, holder.v);
        i = Pick(Maybe::None, a);
        e = keep(dontcare, a);",
    );
    assert_eq!(simulate(&source, &[5, 9, 0]), vec![5, 9, 9, 9, 5, 5]);

    // Nothing else binds `T`, so the context-typed argument is lowered on its own.
    let alone = program("", "y: out u<8>", "let m = or_else(Maybe::None, 3); y = m;");
    assert_eq!(
        lower_error(&alone),
        invalid(GenericProblem::UninferredType {
            parameter: Symbol::from("T"),
            item: Symbol::from("Maybe")
        })
    );
    assert_eq!(error_text(&alone), "Maybe::None");
}

#[test]
fn values_whose_parts_are_typed_by_an_alias_take_their_type_from_context() {
    let items = "enum Tagged<const W: uint> { Idle, Data(Word<W>) }
        struct Slot<const W: uint> { at: Tagged<W>, ok: bool }";
    let source = program(
        items,
        "y: out u<8>",
        "let s: Slot<8> = Slot { at: Tagged::Data(a), ok: en };
        y = match s.at { Tagged::Data(v) => v, Tagged::Idle => 0 };",
    );
    assert_eq!(simulate(&source, &[5, 9, 1]), vec![5]);

    // Without a context, nothing binds `W`.
    let alone = program(items, "y: out u<8>", "let t = Tagged::Data(a); y = a;");
    assert_eq!(
        lower_error(&alone),
        invalid(GenericProblem::UninferredType {
            parameter: Symbol::from("W"),
            item: Symbol::from("Tagged")
        })
    );
    assert_eq!(error_text(&alone), "Tagged::Data(a)");
}

#[test]
fn comptime_arguments_spend_their_steps_once() {
    // Each evaluation of `spin(1)` takes more than half the budget.
    let source = program(
        "fn spin(const n: uint) -> uint { for i in 0..6_000_000 {} n }",
        "y: out Pair<u<8>>",
        "y = Pair { hi: spin(1), lo: a };",
    );
    assert!(lower_source(&source).is_ok());
}

#[test]
fn what_binds_nothing() {
    let alias = program(
        "fn f<const W: uint>(x: Word<W>) -> u<8> { x }",
        "y: out u<8>",
        "y = f(a);",
    );
    assert_eq!(lower_error(&alias), uninferred("W"));

    let expression = program(
        "fn f<const W: uint>(x: u<{W + 1}>) -> bool { true }",
        "y: out bool",
        "y = f(a);",
    );
    assert_eq!(lower_error(&expression), uninferred("W"));
    assert_eq!(error_text(&expression), "f");

    // A comptime argument binds nothing, and a `let` without a type expects none.
    let comptime = program("", "y: out u<8>", "let x = id(3); y = a;");
    assert_eq!(lower_error(&comptime), uninferred("T"));

    // The first binding wins, and the other argument is checked against it.
    let conflict = program(
        "fn same<T>(x: T, y: T) -> T { x }",
        "y: out u<8>",
        "y = same(a, a[3:0]);",
    );
    assert_eq!(
        lower_error(&conflict),
        ElabErrorKind::TypeMismatch {
            expected: Ty::U(8),
            actual: Ty::U(4)
        }
    );
    assert_eq!(error_text(&conflict), "a[3:0]");

    let kind = program(
        "fn f<const B: bool>(x: u<B>) -> bool { B }",
        "y: out bool",
        "y = f(a);",
    );
    assert_eq!(
        lower_error(&kind),
        invalid(GenericProblem::WrongKind {
            parameter: Symbol::from("B"),
            expected: "a `bool`"
        })
    );
}

#[test]
fn struct_literals_and_variants_infer_their_arguments() {
    let source = program(
        "",
        "y: out Maybe<u<8>>, z: out Maybe<u<8>>, p: out Pair<u<8>, u<4>>",
        "y = Maybe::Some(a);
        z = Maybe::None;
        p = Pair { hi: a, lo: b[3:0] };",
    );
    assert_eq!(
        simulate(&source, &[5, 0x1f, 0]),
        vec![0x105, 0, 5 << 4 | 0xf]
    );

    let unit = program("", "y: out u<8>", "let m = Maybe::None; y = a;");
    let failure = lower_source(&unit).unwrap_err();
    assert_eq!(
        failure.kind,
        invalid(GenericProblem::UninferredType {
            parameter: Symbol::from("T"),
            item: Symbol::from("Maybe")
        })
    );
    assert_eq!(
        failure.message,
        "cannot infer `T` of `Maybe`; give the value a type"
    );
    assert_eq!(error_text(&unit), "Maybe::None");

    // Reset values take their arguments from the register's type.
    let reset = program(
        "",
        "y: out Maybe<u<8>>",
        "reg r: Maybe<u<8>> = Maybe::Some(3); r.next = r; y = r;",
    );
    assert_eq!(simulate(&reset, &[0, 0, 0]), vec![0x103]);
}

#[test]
fn patterns_take_the_scrutinee_arguments() {
    let source = program(
        "",
        "y: out u<8>, z: out u<8>",
        "let m: Maybe<u<8>> = if en { Maybe::Some(a) } else { Maybe::None };
        comb {
            match m {
                Maybe::Some(v) => { y = v; }
                Maybe::None => { y = 0; }
            }
        }
        let Pair { hi, lo } = Pair { hi: a, lo: b };
        z = hi +% lo;",
    );
    assert_eq!(simulate(&source, &[4, 3, 1]), vec![4, 7]);

    let other = program(
        "enum Other<T> { None, Some(T) }",
        "y: out u<8>",
        "let m: Maybe<u<8>> = Maybe::None;
        y = match m { Other::Some(v) => v, _ => 0 };",
    );
    assert!(matches!(
        lower_error(&other),
        ElabErrorKind::PatternMismatch { .. }
    ));
}

#[test]
fn module_type_parameters() {
    let source = program(
        "module Delay<const N: uint, T>(x: in T) -> (y: out T) {
            reg r: T;
            r.next = x;
            if N == 1 { y = r; } else { y = Delay::<{N - 1}>(r); }
        }",
        "y: out u<8>, z: out bool, w: out u<8>",
        "y = Delay::<2>(a);
        z = Delay::<1, _>(en);
        w = Hold::<u<8>>(b);",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        names(&design),
        [
            "Delay__N_1__T_u8",
            "Delay__N_2__T_u8",
            "Delay__N_1__T_bool",
            "Hold",
            "Top"
        ]
    );

    // A default applies when nothing else binds its parameter.
    let defaults = program(
        "module Fill<T = u<4>>() -> (y: out T) { y = T::from_bits(0); }",
        "y: out u<4>",
        "let f = Fill(); y = f;",
    );
    assert!(lower_source(&defaults).is_ok());

    // The expected type binds the output of an instance used as a value.
    let expected = program(
        "module Zero<T>() -> (y: out T) { y = T::from_bits(0); }",
        "y: out u<8>",
        "y = Zero();",
    );
    assert_eq!(
        written(&lower_source(&expected).unwrap())[0],
        "Zero::<u<8>>"
    );
}

#[test]
fn named_instances_are_created_at_their_first_use() {
    // `second` reads `first` before `first` is declared.
    let source = program(
        "",
        "y: out u<8>",
        "let second = Hold(first);
        let first = Hold(a +% b);
        y = second;",
    );
    assert_eq!(simulate(&source, &[2, 3, 0]), vec![5]);

    let cycle = program("", "y: out u<8>", "let h = Hold(h.y); y = a;");
    assert_eq!(lower_error(&cycle), uninferred("T"));
    assert_eq!(error_text(&cycle), "Hold");

    // An input that binds nothing may read the instance's own outputs.
    let feedback = "module Acc<const W: uint>(x: in u<W>, en: in bool) -> (y: out u<W>) {
            reg r: u<W> = 0;
            r.next = if en { r +% x } else { r };
            y = r;
        }
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>) { let acc = Acc(a, acc.y == 0); y = acc.y; }";
    assert!(lower_source(feedback).is_ok());
}

#[test]
fn verilog_names_of_type_arguments() {
    let source = program(
        "struct Tag<const N: int> { x: u<4> }",
        "y: out bool",
        "let i: Index<10> = 3;
        let s: s<8> = 0;
        let t: Tag<-2> = Tag { x: 1 };
        let arr: [u<4>; 2] = [1, 2];
        let p: Pair<u<8>> = Pair { hi: a, lo: b };
        let h1 = Hold(i);
        let h2 = Hold(s);
        let h3 = Hold(t);
        let h4 = Hold(arr);
        let h5 = Hold((a, en));
        let h6 = Hold(p);
        y = en;",
    );
    let design = lower_source(&source).unwrap();
    assert_eq!(
        names(&design),
        [
            "Hold__T_idx10",
            "Hold__T_s8",
            "Hold__T_3Tag_n2",
            "Hold__T_a2_u4",
            "Hold__T_t2_u8_bool",
            "Hold__T_4Pair_u8_u8",
            "Top"
        ]
    );

    // A struct whose name spells another instance's arguments gets a name of its own.
    let lookalike = program(
        "struct Pair_u8_u8 { x: u<8>, y: u<8> }
        struct u8 { x: u<8> }",
        "y: out bool",
        "let p: Pair<u<8>> = Pair { hi: a, lo: b };
        let q: Pair_u8_u8 = Pair_u8_u8 { x: a, y: b };
        let w: u8 = u8 { x: a };
        let h1 = Hold(p);
        let h2 = Hold(q);
        let h3 = Hold(a);
        let h4 = Hold(w);
        y = en;",
    );
    assert_eq!(
        names(&lower_source(&lookalike).unwrap()),
        [
            "Hold__T_4Pair_u8_u8",
            "Hold__T_10Pair_u8_u8",
            "Hold__T_u8",
            "Hold__T_2u8",
            "Top"
        ]
    );
}

#[test]
fn domain_parameters_only_on_modules() {
    for item in [
        "struct S<domain D> { x: bool }",
        "enum E<domain D> { A }",
        "type A<domain D> = bool;",
        "fn f<domain D>(x: bool) -> bool { x }",
    ] {
        let source = program(item, "y: out bool", "y = en;");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::InvalidDomainParameter,
            "{item}"
        );
        assert_eq!(error_text(&source), "domain D", "{item}");
    }
    assert_eq!(
        ElabErrorKind::InvalidDomainParameter.to_string(),
        "only modules, pipelines and interfaces take domain parameters"
    );
}

#[test]
fn type_arguments_are_hardware_types() {
    let comptime = program("", "y: out bool", "let p: Pair<uint>; y = en;");
    assert_eq!(
        lower_error(&comptime),
        ElabErrorKind::NotPackable(Symbol::from("uint"))
    );

    let constant = program("", "y: out u<8>", "y = Hold::<3>(a);");
    assert_eq!(
        lower_error(&constant),
        invalid(GenericProblem::WrongKind {
            parameter: Symbol::from("T"),
            expected: "a type"
        })
    );

    let with_arguments = program(
        "module M<T>(x: in T) -> (y: out T) { let z: T<u<8>> = x; y = z; }",
        "y: out u<8>",
        "y = M(a);",
    );
    assert_eq!(
        lower_error(&with_arguments),
        invalid(GenericProblem::TooMany {
            module: Symbol::from("T"),
            count: 0
        })
    );

    let missing = program("", "y: out bool", "let m: Maybe; y = en;");
    assert_eq!(
        lower_error(&missing),
        invalid(GenericProblem::Missing(Symbol::from("T")))
    );
}

#[test]
fn types_that_contain_themselves() {
    for (item, ty) in [
        ("struct S<const N: uint> { x: S<{N + 1}> }", "S<0>"),
        ("struct S<T = S<u<8>>> { x: T }", "S"),
        ("enum S<T> { A(S<T>) }", "S<bool>"),
    ] {
        let source = program(item, "y: out bool", &format!("let s: {ty}; y = en;"));
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::ElaborationLimit(Limit::Type(Symbol::from("S"))),
            "{item}"
        );
    }

    // An argument is lowered before its item is entered.
    let nested = program("", "y: out bool", "let p: Pair<Pair<u<4>>>; y = en;");
    assert_eq!(
        lower_error(&nested),
        ElabErrorKind::UndrivenSignal(Symbol::from("p"))
    );
}

#[test]
fn errors_carry_the_trace() {
    let instance = program(
        "struct A<const N: uint> { x: Index<N> }",
        "y: out bool",
        "let s: A<1>; y = en;",
    );
    assert_eq!(lower_error(&instance), ElabErrorKind::InvalidIndexBound(1));
    assert_eq!(
        labels(&instance),
        [("A<1>", "in `A<1>`, used here".to_owned())]
    );

    let call = program(
        "fn inc<T>(x: T) -> T { x + 1 }
        fn twice<T>(x: T) -> T { inc(x) }",
        "y: out u<8>",
        "y = twice(a);",
    );
    assert_eq!(
        labels(&call),
        [
            ("inc(x)", "in `inc::<u<8>>`, called here".to_owned()),
            ("twice(a)", "in `twice::<u<8>>`, called here".to_owned())
        ]
    );

    // A depth limit keeps only the outermost call.
    let deep = program(
        "fn deep<T>(x: T, const n: uint) -> T { deep(x, n + 1) }",
        "y: out u<8>",
        "y = deep(a, 0);",
    );
    assert_eq!(
        lower_error(&deep),
        ElabErrorKind::ElaborationLimit(Limit::Depth)
    );
    assert_eq!(
        labels(&deep),
        [("deep(a, 0)", "in `deep::<u<8>>`, called here".to_owned())]
    );

    // Compile-time calls are traced too.
    let comptime = program(
        "fn half<const N: uint>() -> uint { 1 / (N - N) }",
        "y: out u<8>",
        "y = a; const H: uint = half::<4>();",
    );
    assert_eq!(lower_error(&comptime), ElabErrorKind::DivisionByZero);
    assert_eq!(
        labels(&comptime),
        [("half::<4>()", "in `half::<4>`, called here".to_owned())]
    );
}

#[test]
fn generic_parameter_names() {
    for (item, name) in [
        ("struct S<Top> { x: Top }", "Top"),
        ("fn f<T, T>(x: T) -> T { x }", "T"),
        ("fn f<T>(T: u<8>) -> u<8> { T }", "T"),
        ("struct S<u> { x: bool }", "u"),
    ] {
        let source = program(item, "y: out bool", "y = en;");
        assert_eq!(
            lower_error(&source),
            ElabErrorKind::DuplicateName(Symbol::from(name)),
            "{item}"
        );
    }
}

#[test]
fn top_module_type_parameters() {
    let source = "module Top<T = u<4>>(a: in T) -> (y: out T) { y = a; }";
    assert_eq!(lower_source(source).unwrap().top().inputs[0].width, 4);

    let missing = "module Top<T>(a: in T) -> (y: out T) { y = a; }";
    assert_eq!(
        lower_error(missing),
        invalid(GenericProblem::Missing(Symbol::from("T")))
    );
}

#[test]
fn compile_time_generic_functions() {
    let source = program(
        "fn scaled<const N: uint, const K: uint = 2>() -> uint { N * K }",
        "y: out u<{scaled::<3>()}>, z: out u<{scaled::<2, 4>()}>",
        "y = 0; z = 0;",
    );
    let design = lower_source(&source).unwrap();
    let widths: Vec<u32> = design
        .top()
        .outputs
        .iter()
        .map(|output| output.width)
        .collect();
    assert_eq!(widths, [6, 8]);
}

#[test]
fn built_in_types_count_their_arguments() {
    let module = |ty: &str| format!("module M(a: in {ty}) -> (y: out bool) {{ y = false; }}");
    for (ty, name, count) in [
        ("u<4, 5>", "u", 1),
        ("s<4, 5>", "s", 1),
        ("bool<4>", "bool", 0),
    ] {
        assert_eq!(
            lower_error(&module(ty)),
            invalid(GenericProblem::TooMany {
                module: Symbol::from(name),
                count,
            }),
            "{ty}"
        );
    }
    assert_eq!(
        lower_error(&module("Index<1>")),
        ElabErrorKind::InvalidIndexBound(1)
    );
}
