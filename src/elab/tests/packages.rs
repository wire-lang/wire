use super::*;
use crate::compile::{Source, compile_sources, first_error, source_tests};
use crate::elab::error::{GenericProblem, Valueless};

/// The sources of a program, each its package's path (`""` for the root
/// package, `"a::b"` for `src/a/b.wire`) and its text. Source `i` has id `i`.
fn sources<'s>(files: &[(&str, &'s str)]) -> Vec<Source<'s>> {
    files
        .iter()
        .enumerate()
        .map(|(index, (package, text))| Source {
            package: package
                .split("::")
                .filter(|segment| !segment.is_empty())
                .map(Symbol::from)
                .collect(),
            id: SourceId::new(index as u32),
            text,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(""),
        })
        .collect()
}

/// Compiles the program `files`, whose top module the top module path
/// `top` names, if given. The path is given without a location.
fn compile_top(files: &[(&str, &str)], top: Option<&str>) -> Result<Design, CompileError> {
    let top = top.map(|text| {
        TopRequest::parse(text, Span::command_line(), None).expect("a top module path")
    });
    compile_sources(&sources(files), top.as_ref(), None).map_err(first_error)
}

fn lower_program(files: &[(&str, &str)]) -> Design {
    compile_top(files, None).unwrap_or_else(|error| panic!("the program should compile: {error}"))
}

/// The error of the program `files`: its kind, the text its span covers,
/// and the index of the file it is in, or `None` for the top module path.
fn program_error(
    files: &[(&str, &str)],
    top: Option<&str>,
) -> (ElabErrorKind, String, Option<usize>) {
    let error = match compile_top(files, top) {
        Err(CompileError::Elab(error)) => error,
        other => panic!("the program should fail to elaborate: {other:?}"),
    };
    if error.span.source == SourceId::COMMAND_LINE {
        return (error.kind, String::new(), None);
    }
    let index = (0..files.len())
        .find(|&index| SourceId::new(index as u32) == error.span.source)
        .expect("a source of the program");
    let text = &files[index].1[error.span.start as usize..error.span.end as usize];
    (error.kind, text.to_owned(), Some(index))
}

fn name(text: &str) -> Symbol {
    Symbol::from(text)
}

fn outputs(design: &Design, inputs: &[u64]) -> Vec<u64> {
    step_u64(&mut crate::sim::Simulator::new(design), inputs)
}

const ALU: &str = "
pub const WIDTH: uint = 8;
pub enum Op { Add, Sub }
pub struct Pair { a: u<WIDTH>, b: u<WIDTH> }
pub fn apply(op: Op, p: Pair) -> u<WIDTH> {
    match op {
        Op::Add => p.a +% p.b,
        Op::Sub => p.a -% p.b,
    }
}
pub module Twice(x: in u<WIDTH>) -> (y: out u<WIDTH>) { y = x +% x; }
";

#[test]
fn qualified_paths_name_items_of_other_packages() {
    let root = "#[top]
        module Top(a: in u<8>, b: in u<8>) -> (sum: out u<8>, diff: out u<8>, two: out u<8>) {
        let p: root::alu::Pair = root::alu::Pair { a: a, b: b };
        sum = root::alu::apply(root::alu::Op::Add, p);
        diff = root::alu::apply(root::alu::Op::Sub, p);
        two = root::alu::Twice(x: a);
    }";
    let design = lower_program(&[("", root), ("alu", ALU)]);
    assert_eq!(outputs(&design, &[5, 3]), [8, 2, 10]);
}

#[test]
fn top_level_packages_are_in_every_files_scope() {
    let root = "#[top]
        module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>, h: out u<4>, g: out u<4>) {
            y = alu::Twice(x: a);
            z = deep::inner::Width();
            h = hides::K;
            g = globs::K;
        }";
    let inner = "pub module Width() -> (y: out u<8>) { y = alu::WIDTH; }";
    let hides = "const alu: uint = 3;\npub const K: uint = alu;";
    let globs = "use root::other::*;\npub const K: uint = alu;";
    let other = "pub const alu: uint = 5;";
    let design = lower_program(&[
        ("", root),
        ("alu", ALU),
        ("deep::inner", inner),
        ("hides", hides),
        ("globs", globs),
        ("other", other),
    ]);
    assert_eq!(outputs(&design, &[5]), [10, 8, 3, 5]);
}

#[test]
fn imports_bind_names_in_their_file() {
    let root = "use root::alu;
        use root::alu::{Op, Pair as P};
        #[top]
        module Top(a: in u<8>, b: in u<8>) -> (sum: out u<8>, two: out u<8>, w: out u<4>) {
            sum = alu::apply(Op::Add, P { a: a, b: b });
            two = alu::Twice(x: b);
            w = alu::WIDTH;
        }";
    let design = lower_program(&[("", root), ("alu", ALU)]);
    assert_eq!(outputs(&design, &[5, 3]), [8, 6, 8]);
}

#[test]
fn glob_imports_bring_items_and_packages() {
    let root = "use root::*;
        use alu::*;
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>) {
            y = apply(Op::Sub, Pair { a: a, b: 1 });
            z = Twice(x: a);
        }";
    let design = lower_program(&[("", root), ("alu", ALU)]);
    assert_eq!(outputs(&design, &[5]), [4, 10]);
}

#[test]
fn qualified_paths_in_patterns_types_and_generic_arguments() {
    let defs = "pub enum Mode { Off, On(u<4>) }
        pub struct Point { x: u<4>, y: u<4> }
        pub const N: uint = 4;
        pub module Hold<T, const K: uint = 1>(a: in T) -> (y: out T) { y = a; }";
    let root = "#[top]
        module Top(a: in u<4>, on: in bool) -> (y: out u<4>, z: out u<4>, h: out u<4>) {
        let m = if on { root::defs::Mode::On(a) } else { root::defs::Mode::Off };
        y = match m {
            root::defs::Mode::On(v) => v,
            root::defs::Mode::Off => 0,
        };
        let p = root::defs::Point { x: a, y: 1 };
        z = match p { root::defs::Point { x, .. } => x };
        h = root::defs::Hold::<u<root::defs::N>, root::defs::N>(a: a);
    }";
    let design = lower_program(&[("", root), ("defs", defs)]);
    assert_eq!(outputs(&design, &[7, 1]), [7, 7, 7]);
    assert_eq!(outputs(&design, &[7, 0]), [0, 7, 7]);

    let bits = "#[top]
        module Top(a: in u<8>) -> (y: out u<4>) {
        y = root::defs::Point::from_bits(a).x;
    }";
    let design = lower_program(&[("", bits), ("defs", defs)]);
    assert_eq!(outputs(&design, &[0x35]), [3]);
}

#[test]
fn definitions_see_the_scope_of_their_own_file() {
    let low = "pub const K: uint = 3;
        pub struct Word { v: u<K> }";
    // `mid` imports what its items use. The root package imports none of it.
    let mid = "use root::low::{K, Word};
        pub const TWICE: uint = K * 2;
        pub fn wrap(v: u<K>) -> Word { Word { v: v } }
        pub module Pass(a: in u<K>) -> (y: out u<TWICE>) { y = wrap(a).v as u<TWICE>; }";
    let root = "#[top]
        module Top(a: in u<3>) -> (y: out u<6>, z: out u<3>) {
        y = root::mid::Pass(a: a);
        z = root::mid::wrap(a).v;
    }";
    let design = lower_program(&[("", root), ("low", low), ("mid", mid)]);
    assert_eq!(outputs(&design, &[5]), [5, 5]);
}

#[test]
fn imports_resolve_in_any_order() {
    let a = "pub use root::b::Second as First;";
    let b = "pub use root::c::Third as Second;";
    let c = "pub const Third: uint = 6;";
    let root = "use root::a::First;
        module Top() -> (y: out u<4>) { y = First; }";
    let design = lower_program(&[("", root), ("a", a), ("b", b), ("c", c)]);
    assert_eq!(outputs(&design, &[]), [6]);
}

#[test]
fn domains_are_imported_like_items() {
    let clocks = "pub domain Fast { clock: fclk, reset: frst sync high }";
    let root = "use root::clocks::Fast;
        module Top(a: in bool @Fast) -> (y: out bool @Fast) @Fast {
            reg r: bool = false;
            r.next = a;
            y = r;
        }";
    let design = lower_program(&[("", root), ("clocks", clocks)]);
    assert_eq!(design.domains[1].name, name("Fast"));
}

#[test]
fn private_items_are_visible_only_in_their_file() {
    let hidden = "const SECRET: uint = 2;
        pub const SHOWN: uint = SECRET;
        module Inner() -> (y: out u<2>) { y = 0; }";

    let (kind, text, file) = program_error(
        &[
            (
                "",
                "use root::p::SECRET;\n#[top]\nmodule T() -> (y: out u<2>) { y = 0; }",
            ),
            ("p", hidden),
        ],
        None,
    );
    assert_eq!(kind, ElabErrorKind::PrivateItem(name("SECRET")));
    assert_eq!((text.as_str(), file), ("SECRET", Some(0)));

    let (kind, text, _) = program_error(
        &[
            (
                "",
                "#[top]\nmodule T() -> (y: out u<2>) { y = root::p::SECRET; }",
            ),
            ("p", hidden),
        ],
        None,
    );
    assert_eq!(kind, ElabErrorKind::PrivateItem(name("SECRET")));
    assert_eq!(text, "SECRET");

    let (kind, text, _) = program_error(
        &[
            (
                "",
                "#[top]\nmodule T() -> (y: out u<2>) { y = root::p::Inner(); }",
            ),
            ("p", hidden),
        ],
        None,
    );
    assert_eq!(kind, ElabErrorKind::PrivateItem(name("Inner")));
    assert_eq!(text, "Inner");

    // A private item is visible in its own file, even through `root::`.
    let own =
        "const K: uint = 1;\n#[top]\nmodule T() -> (y: out u<2>) { y = root::K + root::p::SHOWN; }";
    let design = lower_program(&[("", own), ("p", hidden)]);
    assert_eq!(outputs(&design, &[]), [3]);
}

#[test]
fn private_items_are_reported_with_their_definition() {
    let error = match compile_top(
        &[
            (
                "",
                "use root::p::SECRET;\nmodule T() -> (y: out u<2>) { y = 0; }",
            ),
            ("p", "const SECRET: uint = 2;"),
        ],
        None,
    ) {
        Err(CompileError::Elab(error)) => error,
        other => panic!("{other:?}"),
    };
    assert_eq!(error.to_string(), "`SECRET` is private to its file");
    assert_eq!(error.labels.len(), 1);
    assert_eq!(error.labels[0].0.source, SourceId::new(1));
    assert_eq!(error.labels[0].1, "defined here without `pub`");
}

#[test]
fn pub_use_re_exports_only_pub_items() {
    let inner = "pub const K: uint = 5;\nconst SECRET: uint = 1;";
    let outer = "pub use root::outer::inner::K;\nuse root::outer::inner::K as Private;";
    let root = "module T() -> (y: out u<4>) { y = root::outer::K; }";
    let design = lower_program(&[("", root), ("outer", outer), ("outer::inner", inner)]);
    assert_eq!(outputs(&design, &[]), [5]);

    // An import without `pub` is not visible outside its file.
    let private = "module T() -> (y: out u<4>) { y = root::outer::Private; }";
    let (kind, text, _) = program_error(
        &[("", private), ("outer", outer), ("outer::inner", inner)],
        None,
    );
    assert_eq!(kind, ElabErrorKind::UnknownName(name("Private")));
    assert_eq!(text, "Private");

    let leak = "pub use root::outer::inner::SECRET;";
    let (kind, text, file) = program_error(
        &[
            ("", "module T() -> (y: out u<4>) { y = 0; }"),
            ("outer", leak),
            ("outer::inner", inner),
        ],
        None,
    );
    assert_eq!(kind, ElabErrorKind::PrivateItem(name("SECRET")));
    assert_eq!((text.as_str(), file), ("SECRET", Some(1)));
}

#[test]
fn unresolved_imports() {
    let module = "module T() -> (y: out u<4>) { y = 0; }";
    let error = |root: &str| {
        let source = format!("{root}\n{module}");
        let (kind, text, _) = program_error(&[("", &source), ("p", "pub enum E { A }")], None);
        let ElabErrorKind::UnresolvedImport { path, problem } = kind else {
            panic!("expected `UnresolvedImport`, got {kind:?}");
        };
        (path.to_string(), problem, text)
    };

    assert_eq!(
        error("use nowhere::X;"),
        (
            "nowhere::X".to_owned(),
            ImportProblem::Unknown(name("nowhere")),
            "nowhere".to_owned()
        )
    );
    assert_eq!(
        error("use root::p::Nope;"),
        (
            "root::p::Nope".to_owned(),
            ImportProblem::Unknown(name("Nope")),
            "Nope".to_owned()
        )
    );
    assert_eq!(
        error("use root::p::E::A;"),
        (
            "root::p::E::A".to_owned(),
            ImportProblem::NotAnItem(name("A")),
            "A".to_owned()
        )
    );
    assert_eq!(
        error("use root::p::E::*;"),
        (
            "root::p::E::*".to_owned(),
            ImportProblem::NotAPackage(name("E")),
            "E".to_owned()
        )
    );
    assert_eq!(
        error("use q::*;"),
        (
            "q::*".to_owned(),
            ImportProblem::Unknown(name("q")),
            "q".to_owned()
        )
    );
    assert_eq!(
        error("use root::q::X as Y;\nuse Y as X;"),
        (
            "root::q::X".to_owned(),
            ImportProblem::Unknown(name("q")),
            "q".to_owned()
        )
    );

    let (path, problem, text) = error("use B as A;\nuse A as B;");
    assert_eq!((path.as_str(), problem), ("B", ImportProblem::Cycle));
    assert_eq!(text, "A");
    assert_eq!(
        ElabErrorKind::UnresolvedImport {
            path: name("B"),
            problem: ImportProblem::Cycle
        }
        .to_string(),
        "cannot import `B`: it can be resolved only through itself"
    );
}

#[test]
fn ambiguous_glob_imports() {
    let a = "pub const K: uint = 1;\npub const ONLY_A: uint = 2;";
    let b = "pub const K: uint = 3;";
    let globs = "use root::a::*;\nuse root::b::*;\n";

    let unused = format!("{globs}module T() -> (y: out u<4>) {{ y = ONLY_A; }}");
    let design = lower_program(&[("", &unused), ("a", a), ("b", b)]);
    assert_eq!(
        outputs(&design, &[]),
        [2],
        "an ambiguous name is an error only where it is used"
    );

    let used = format!("{globs}module T() -> (y: out u<4>) {{ y = K; }}");
    let (kind, text, _) = program_error(&[("", &used), ("a", a), ("b", b)], None);
    assert_eq!(kind, ElabErrorKind::AmbiguousName(name("K")));
    assert_eq!(text, "K");

    // An item or an explicit import hides glob imports.
    let item = format!("{globs}const K: uint = 7;\nmodule T() -> (y: out u<4>) {{ y = K; }}");
    assert_eq!(
        outputs(&lower_program(&[("", &item), ("a", a), ("b", b)]), &[]),
        [7]
    );
    let import = format!("{globs}use root::b::K;\nmodule T() -> (y: out u<4>) {{ y = K; }}");
    assert_eq!(
        outputs(&lower_program(&[("", &import), ("a", a), ("b", b)]), &[]),
        [3]
    );

    // Two globs that provide the same item are not ambiguous.
    let same = "use root::a::*;\nuse root::c::*;\nmodule T() -> (y: out u<4>) { y = K; }";
    let c = "pub use root::a::K;";
    assert_eq!(
        outputs(&lower_program(&[("", same), ("a", a), ("c", c)]), &[]),
        [1]
    );
}

#[test]
fn duplicate_names_across_items_imports_and_packages() {
    let p = "pub const K: uint = 1;";
    let module = "module T() -> (y: out u<4>) { y = 0; }";

    let item = format!("use root::p::K;\nconst K: uint = 2;\n{module}");
    let (kind, text, _) = program_error(&[("", &item), ("p", p)], None);
    assert_eq!(kind, ElabErrorKind::DuplicateName(name("K")));
    assert_eq!(text, "K");

    let imports = format!("use root::p::K;\nuse root::p::K as K;\n{module}");
    let (kind, _, _) = program_error(&[("", &imports), ("p", p)], None);
    assert_eq!(kind, ElabErrorKind::DuplicateName(name("K")));

    // A generic parameter may not have the name of an import.
    let generic =
        "use root::p::K;\nmodule G<const K: uint = 1>() -> (y: out u<4>) { y = 0; }".to_owned();
    let (kind, _, _) = program_error(&[("", &generic), ("p", p)], None);
    assert_eq!(kind, ElabErrorKind::DuplicateName(name("K")));

    // An item and a package with the same path.
    let clash = format!("pub const p: uint = 1;\n{module}");
    let (kind, text, _) = program_error(&[("", &clash), ("p", p)], None);
    assert_eq!(kind, ElabErrorKind::DuplicateName(name("p")));
    assert_eq!(text, "p");

    // An import with the path of a package is one only if it names that package.
    let alias = format!("use root::p::K as p;\n{module}");
    let (kind, text, file) = program_error(&[("", &alias), ("p", p)], None);
    assert_eq!(kind, ElabErrorKind::DuplicateName(name("p")));
    assert_eq!((text.as_str(), file), ("p", Some(0)));
    let package = format!("use root::p;\n{module}");
    lower_program(&[("", &package), ("p", p)]);

    // Each package has its own names.
    let same = format!("const K: uint = 2;\n{module}");
    lower_program(&[("", &same), ("p", p)]);
}

#[test]
fn packages_are_not_values_or_types() {
    let p = "pub const K: uint = 1;";

    let (kind, text, _) = program_error(
        &[
            ("", "use root::p;\nmodule T() -> (y: out u<4>) { y = p; }"),
            ("p", p),
        ],
        None,
    );
    assert_eq!(
        kind,
        ElabErrorKind::NotAValue {
            name: name("p"),
            what: Valueless::Package
        }
    );
    assert_eq!(text, "p");
    assert_eq!(kind.to_string(), "`p` is a package, not a value");

    let (kind, text, _) = program_error(
        &[
            ("", "module T() -> (y: out u<4>) { y = root::p; }"),
            ("p", p),
        ],
        None,
    );
    assert!(matches!(kind, ElabErrorKind::NotAValue { .. }), "{kind:?}");
    assert_eq!(text, "root::p");

    let (kind, text, _) = program_error(
        &[
            ("", "use root::p;\nmodule T() -> (y: out p) { y = 0; }"),
            ("p", p),
        ],
        None,
    );
    assert_eq!(kind, ElabErrorKind::UnknownName(name("p")));
    assert_eq!(text, "p");
}

#[test]
fn std_modules_are_never_the_top_module() {
    // The spool's only module is the top module, though `std` has others.
    let only = "module T(a: in u<4>) -> (y: out u<4>) { y = delay::<1>(a); }";
    assert_eq!(lower_program(&[("", only)]).top().name.as_str(), "T");

    let (kind, text, file) = program_error(&[("", only)], Some("delay"));
    assert_eq!(kind, ElabErrorKind::UnknownName(name("delay")));
    assert_eq!((text.as_str(), file), ("", None));

    let tests_only = "#[test(cycles = 1)] module t() { assert past(true) || true; }";
    assert!(matches!(
        compile_top(&[("", tests_only)], None),
        Err(CompileError::NoModule)
    ));
}

#[test]
fn packages_hide_prelude_names() {
    let root = "#[top] module T(a: in u<4>) -> (y: out u<4>, z: out u<4>) {
        y = delay::Plus(a);
        z = std::delay::<0>(a);
    }";
    let plus = "pub module Plus(a: in u<4>) -> (y: out u<4>) { y = a +% 1; }";
    let design = lower_program(&[("", root), ("delay", plus)]);
    assert_eq!(outputs(&design, &[6]), [7, 6]);
}

#[test]
fn compile_time_functions_run_through_paths() {
    let root = "module T() -> (y: out u<{alu::double(3)}>) {
        assert alu::double(2) == 4;
        assert std::math::max(2, 5) == 5;
        y = 0;
    }";
    let alu = "pub fn double(const n: uint) -> uint { 2 * n }";
    let design = lower_program(&[("", root), ("alu", alu)]);
    assert_eq!(design.top().outputs[0].width, 6);
}

#[test]
fn root_is_reserved() {
    let (kind, text, _) = program_error(
        &[("", "module root() -> (y: out bool) { y = true; }")],
        None,
    );
    assert_eq!(kind, ElabErrorKind::ReservedName(name("root")));
    assert_eq!(text, "root");
}

const PASS: &str = "pub module Top(a: in u<4>) -> (y: out u<4>) { y = a; }";

#[test]
fn the_top_module_comes_from_top_requests_then_attributes() {
    let root = "module Top(a: in u<4>) -> (y: out u<4>) { y = a +% 1; }";
    let files = [("", root), ("sub", PASS)];

    let ambiguous = compile_top(&files, None).unwrap_err();
    assert!(
        matches!(ambiguous, CompileError::Elab(ref error) if error.kind == ElabErrorKind::AmbiguousTop(None))
    );

    let root_top = compile_top(&files, Some("Top")).unwrap();
    assert_eq!(
        outputs(&root_top, &[1]),
        [2],
        "a single name is the root package's item first"
    );
    let sub_top = compile_top(&files, Some("sub::Top")).unwrap();
    assert_eq!(outputs(&sub_top, &[1]), [1]);

    // A single name not in the root package searches every package.
    let files = [
        ("", "module Root() -> (y: out bool) { y = true; }"),
        ("a::b", PASS),
    ];
    let found = compile_top(&files, Some("Top")).unwrap();
    assert_eq!(outputs(&found, &[3]), [3]);
    let twice = [("", "pub const K: uint = 1;"), ("a", PASS), ("b", PASS)];
    let (kind, _, file) = program_error(&twice, Some("Top"));
    assert_eq!(
        (kind.clone(), file),
        (ElabErrorKind::AmbiguousTop(Some(name("a::Top"))), None)
    );
    assert_eq!(
        kind.to_string(),
        "more than one module has this name; give its path, such as `a::Top`"
    );

    // Test modules count only when no other module has the name.
    let test = "#[test(cycles = 1)]\nmodule Top() { }";
    let files = [("", ""), ("a", PASS), ("checks", test)];
    assert_eq!(
        outputs(&compile_top(&files, Some("Top")).unwrap(), &[3]),
        [3]
    );
    let other = "module Other() -> (y: out bool) { y = true; }";
    let files = [("", other), ("checks", test)];
    let (kind, _, _) = program_error(&files, Some("Top"));
    assert_eq!(kind, ElabErrorKind::InvalidTest(TestProblem::Top));

    // `#[top]` in any package marks the top module.
    let marked = "#[top]\npub module Top(a: in u<4>) -> (y: out u<4>) { y = a; }";
    let files = [("", root), ("sub", marked)];
    assert_eq!(outputs(&compile_top(&files, None).unwrap(), &[4]), [4]);

    // The only module of a spool is its top module, in any package.
    let files = [("", "pub const K: uint = 1;"), ("sub", PASS)];
    assert_eq!(outputs(&compile_top(&files, None).unwrap(), &[4]), [4]);
}

#[test]
fn top_requests_name_modules_with_bodies() {
    let p = "pub const K: uint = 1;
        pub extern module Ext() -> (y: out bool);
        #[test(cycles = 1)]
        module check() { }
        module M() -> (y: out bool) { y = true; }";
    let files = [("", ""), ("p", p)];

    for (top, kind) in [
        ("p::Nope", ElabErrorKind::UnknownName(name("Nope"))),
        ("nope::M", ElabErrorKind::UnknownName(name("nope"))),
        ("p::nope::M", ElabErrorKind::UnknownName(name("nope"))),
        ("p::K::M", ElabErrorKind::UnknownName(name("M"))),
        ("p::K", ElabErrorKind::UnknownName(name("K"))),
        ("p::Ext", ElabErrorKind::UnknownName(name("Ext"))),
        ("p", ElabErrorKind::UnknownName(name("p"))),
        ("p::check", ElabErrorKind::InvalidTest(TestProblem::Top)),
    ] {
        let (found, _, file) = program_error(&files, Some(top));
        assert_eq!((found, file), (kind, None), "top = {top}");
    }
    assert_eq!(
        outputs(&compile_top(&files, Some("p::M")).unwrap(), &[]),
        [1]
    );
}

#[test]
fn modules_of_the_same_name_get_distinct_verilog_names() {
    let a = "pub module Inc(x: in u<4>) -> (y: out u<4>) { y = x +% 1; }";
    let b = "pub module Inc(x: in u<4>) -> (y: out u<4>) { y = x +% 2; }";
    let root = "#[top]
        module Top(x: in u<4>) -> (p: out u<4>, q: out u<4>) {
        p = root::a::Inc(x: x);
        q = root::b::Inc(x: x);
    }";
    let design = lower_program(&[("", root), ("a", a), ("b", b)]);
    let names: Vec<&str> = design
        .modules
        .iter()
        .map(|module| module.name.as_str())
        .collect();
    assert_eq!(names, ["Inc", "Inc__2", "Top"]);
    assert_eq!(outputs(&design, &[1]), [2, 3]);

    // The top module takes its name first, though its instances finish first.
    let inner = "pub module Top(x: in u<4>) -> (y: out u<4>) { y = x +% 1; }";
    let outer = "#[top]\nmodule Top(x: in u<4>) -> (y: out u<4>) { y = root::inner::Top(x: x); }";
    let design = lower_program(&[("", outer), ("inner", inner)]);
    assert_eq!(design.top().name.as_str(), "Top");
    assert_eq!(design.modules[0].name.as_str(), "Top__2");

    // An extern module emits no module, so it takes no name.
    let ext = "#[name(\"SB_PLL\")]\npub extern module Pll(x: in u<4>) -> (y: out u<4>);";
    let root = "#[top]
        module Top(x: in u<4>) -> (p: out u<4>, q: out u<4>) {
        p = root::a::Pll(x: x);
        q = root::b::Inc(x: x);
    }";
    let b = "pub module Inc(x: in u<4>) -> (y: out u<4>) { y = Pll(x: x); }
        module Pll(x: in u<4>) -> (y: out u<4>) { y = x; }";
    let design = lower_program(&[("", root), ("a", ext), ("b", b)]);
    let mut names: Vec<&str> = design
        .modules
        .iter()
        .filter(|module| module.as_extern().is_none())
        .map(|module| module.name.as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["Inc", "Pll", "Top"]);
}

#[test]
fn tests_are_named_by_path_in_package_order() {
    let test = |name: &str| format!("#[test(cycles = 1)]\nmodule {name}() {{ }}\n");
    let root = test("first") + &test("second");
    let deep = test("inner");
    let other = test("first");
    let files = [
        ("", root.as_str()),
        ("a", ""),
        ("a::b", deep.as_str()),
        ("c", other.as_str()),
    ];

    let names = |filter: &str| -> Vec<String> {
        source_tests(&sources(&files), filter)
            .unwrap()
            .tests
            .into_iter()
            .map(|test| test.name.to_string())
            .collect()
    };
    assert_eq!(names(""), ["first", "second", "a::b::inner", "c::first"]);
    assert_eq!(names("c::"), ["c::first"]);
}

#[test]
fn inference_matches_types_by_item() {
    let p = "pub struct Pair<const N: uint> { a: u<N> }";
    let q = "pub struct Pair<const N: uint> { a: u<N> }";

    // An imported alias names the same item.
    let root = "use root::p::Pair as P;
        fn zero<const N: uint>(v: P<N>) -> bool { v.a == 0 }
        #[top]
        module Top(x: in u<4>) -> (y: out bool) {
            let v: p::Pair<4> = p::Pair { a: x };
            y = zero(v);
        }";
    let design = lower_program(&[("", root), ("p", p)]);
    assert_eq!(outputs(&design, &[0]), [1]);

    // A struct of the same name from another package binds nothing.
    let other = root.replace("p::Pair<4> = p::Pair", "q::Pair<4> = q::Pair");
    let (kind, text, _) = program_error(&[("", &other), ("p", p), ("q", q)], None);
    assert!(
        matches!(kind, ElabErrorKind::InvalidGenericArgument(_)),
        "{kind:?}"
    );
    assert_eq!(text, "zero");
}

#[test]
fn messages_write_paths_only_for_types_that_read_the_same() {
    let defs = "pub struct Pair<const N: uint> { a: u<N> }\npub enum E { X, Y }";
    let message = |root: &str| match compile_top(&[("", root), ("a", defs), ("b", defs)], None) {
        Err(CompileError::Elab(error)) => error.message,
        other => panic!("the program should fail to elaborate: {other:?}"),
    };

    let clash = "fn zero(p: a::Pair<4>) -> bool { p.a == 0 }
        #[top]
        module Top(x: in u<4>) -> (y: out bool) { y = zero(b::Pair { a: x }); }";
    assert_eq!(message(clash), "expected a::Pair<4>, found b::Pair<4>");

    let nested = "struct Box<T> { v: T }
        fn zero(p: Box<a::E>) -> bool { p.v == a::E::X }
        #[top]
        module Top(x: in bool) -> (y: out bool) {
            let p: Box<b::E> = Box { v: b::E::X };
            y = zero(p);
        }";
    assert_eq!(message(nested), "expected Box<a::E>, found Box<b::E>");

    let plain = "#[top]\nmodule Top(x: in u<4>) -> (y: out u<4>) { y = a::Pair { a: x }; }";
    assert_eq!(message(plain), "expected u<4>, found Pair<4>");
}

/// The error of the program `files` whose top module `top` names, as a
/// target's `top` does, with `top` the whole of its own source: the
/// error's kind and the text its span covers.
fn top_error(files: &[(&str, &str)], top: &str) -> (ElabErrorKind, String) {
    let source = SourceId::new(files.len() as u32);
    let span = Span::new(source, 0, top.len() as u32);
    let request = TopRequest::parse(top, span, Some(0)).expect("a top module path");
    let error = match compile_sources(&sources(files), Some(&request), None).map_err(first_error) {
        Err(CompileError::Elab(error)) => error,
        other => panic!("the program should fail to elaborate: {other:?}"),
    };
    assert_eq!(error.span.source, source, "{error:?}");
    let text = &top[error.span.start as usize..error.span.end as usize];
    (error.kind, text.to_owned())
}

const CORE: &str =
    "pub module Core<const W: uint, const B: uint = 1>(x: in u<W>) -> (y: out u<W>) {
    y = x +% B;
}";

#[test]
fn top_module_paths_give_generic_arguments() {
    let files = [("", "const WIDTH: uint = 6;"), ("a", CORE)];

    let design = compile_top(&files, Some("a::Core::<4>")).unwrap();
    assert_eq!(design.top().inputs[0].width, 4);
    assert_eq!(design.top().name.as_str(), "Core");
    assert_eq!(outputs(&design, &[15]), [0], "`B` takes its default");

    let design = compile_top(&files, Some("Core::<2 * 4, 3>")).unwrap();
    assert_eq!(design.top().inputs[0].width, 8);
    assert_eq!(outputs(&design, &[1]), [4]);

    // The arguments see the root package's file: its items and imports.
    let design = compile_top(&files, Some("Core::<WIDTH>")).unwrap();
    assert_eq!(design.top().inputs[0].width, 6);
    let root = "use a::Word; const N: uint = 3;";
    let hold = "pub type Word = u<5>;\npub module Hold<T>(x: in T) -> (y: out T) { y = x; }";
    let design = compile_top(&[("", root), ("a", hold)], Some("Hold::<Word>")).unwrap();
    assert_eq!(design.top().inputs[0].width, 5);
    let design = compile_top(&[("", root), ("a", hold)], Some("Hold::<[bool; N]>")).unwrap();
    assert_eq!(design.top().inputs[0].width, 3);

    // Without `src/root.wire` they see the root package's packages and the prelude.
    let constants = "pub const K: uint = 7;";
    let files = [("a", CORE), ("b", constants)];
    let design = compile_top(&files, Some("Core::<b::K>")).unwrap();
    assert_eq!(design.top().inputs[0].width, 7);
    let (kind, _, file) = program_error(&files, Some("Core::<K>"));
    assert_eq!((kind, file), (ElabErrorKind::UnknownName(name("K")), None));
}

#[test]
fn top_module_paths_bind_domains() {
    let root = "domain Fast { clock: fclk, reset: frst sync high }
        module Inv<domain D>(a: in bool @D) -> (y: out bool @D) { y = !a; }";
    let design = compile_top(&[("", root)], Some("Inv::<Fast>")).unwrap();
    assert_eq!(design.top().name.as_str(), "Inv");
    let domain = design.top().inputs[0].domain;
    assert_eq!(design.domain(domain).name.as_str(), "Fast");

    let (kind, _, _) = program_error(&[("", root)], Some("Inv"));
    assert_eq!(
        kind,
        ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(name("D")))
    );
}

#[test]
fn top_module_arguments_point_into_their_string() {
    let files = [("", "const WIDTH: uint = 6;"), ("a", CORE)];

    let (kind, text) = top_error(&files, "Core::<WIDHT>");
    assert_eq!(
        (kind, text.as_str()),
        (ElabErrorKind::UnknownName(name("WIDHT")), "WIDHT")
    );

    let (kind, text) = top_error(&files, "Core::<4, _>");
    assert_eq!(
        (kind.clone(), text.as_str()),
        (
            ElabErrorKind::InvalidGenericArgument(GenericProblem::UninferredTop(name("B"))),
            "_"
        )
    );
    assert_eq!(
        kind.to_string(),
        "cannot infer `B` of the top module; give its value"
    );

    let (kind, text) = top_error(&files, "Core::<4, 1, 2>");
    assert!(
        matches!(
            kind,
            ElabErrorKind::InvalidGenericArgument(GenericProblem::TooMany { .. })
        ),
        "{kind:?}"
    );
    assert_eq!(text, "2");

    let (kind, text) = top_error(&files, "Core::<6, bool>");
    assert_eq!(
        (kind, text.as_str()),
        (ElabErrorKind::UnknownName(name("bool")), "bool")
    );

    let (kind, text) = top_error(&files, "Core");
    assert_eq!(
        (kind, text.as_str()),
        (
            ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(name("W"))),
            "Core"
        )
    );

    // A default that is missing an argument of its own is reported where it is written.
    let pair = "struct Pair<const N: uint> { a: u<N> }
        module Hold<const W: uint = 2, T = Pair>(x: in u<W>) -> (y: out u<W>) { y = x; }";
    let (kind, text, file) = program_error(&[("", pair)], Some("Hold"));
    assert_eq!(
        (kind, text.as_str(), file),
        (
            ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(name("N"))),
            "Pair",
            Some(0)
        )
    );

    // Without a top module path, it points at the parameter.
    let only = [("", CORE)];
    let (kind, text, file) = program_error(&only, None);
    assert_eq!(
        (kind, text.as_str(), file),
        (
            ElabErrorKind::InvalidGenericArgument(GenericProblem::Missing(name("W"))),
            "W",
            Some(0)
        )
    );
}

#[test]
fn top_module_paths_are_parsed_with_the_parser() {
    let parse = |text: &str| TopRequest::parse(text, Span::command_line(), None);

    let request = parse("a::b::Core::<8, u<4>>").unwrap();
    assert_eq!(request.path, [name("a"), name("b"), name("Core")]);
    assert_eq!(request.arguments.len(), 2);
    assert!(parse("Top").unwrap().arguments.is_empty());

    for (text, message) in [
        (
            "",
            "`` is not a top module path: expected identifier, found end of file",
        ),
        (
            "a::",
            "`a::` is not a top module path: expected `<`, found end of file",
        ),
        (
            "Core<8>",
            "`Core<8>` is not a top module path: expected end of file, found `<`",
        ),
        (
            "Core::<8",
            "`Core::<8` is not a top module path: expected `>`, found end of file",
        ),
        (
            "root::Top",
            "`root::Top` is not a top module path: `root` is reserved",
        ),
        (
            "module",
            "`module` is not a top module path: expected identifier, found `module`",
        ),
        (
            "Top $",
            "`Top $` is not a top module path: unexpected character",
        ),
        (
            "Top // x",
            "`Top // x` is not a top module path: it contains a comment",
        ),
        (
            "Core::</* w */ 8>",
            "`Core::</* w */ 8>` is not a top module path: it contains a comment",
        ),
        (
            "Top /// x",
            "`Top /// x` is not a top module path: it contains a comment",
        ),
    ] {
        assert_eq!(parse(text).unwrap_err(), message, "{text}");
    }
}

/// The program `files` compiled with the top module `top` names, if
/// given, under the name `given`, which is the whole of its own source as
/// a target's `name` would be, quotes included. Also the error's span, as
/// the text it covers in `given`, or `None` if it is elsewhere.
fn compile_named(
    files: &[(&str, &str)],
    top: Option<&str>,
    given: &str,
) -> (Result<Design, CompileError>, Option<String>) {
    let source = SourceId::new(files.len() as u32);
    let span = Span::new(source, 0, given.len() as u32);
    let name = TopName::new(given.trim_matches('"'), span).expect("a top module name");
    let top = top.map(|text| {
        TopRequest::parse(text, Span::command_line(), None).expect("a top module path")
    });
    let result = compile_sources(&sources(files), top.as_ref(), Some(&name)).map_err(first_error);
    let at = match &result {
        Err(CompileError::Elab(error)) if error.span.source == source => {
            Some(given[error.span.start as usize..error.span.end as usize].to_owned())
        }
        _ => None,
    };
    (result, at)
}

fn module_names(design: &Design) -> Vec<&str> {
    design
        .modules
        .iter()
        .filter(|module| module.as_extern().is_none())
        .map(|module| module.name.as_str())
        .collect()
}

#[test]
fn the_top_module_takes_its_declared_name() {
    let files = [("", "use a::Core;"), ("a", CORE)];
    let design = compile_top(&files, Some("Core::<4, 2>")).unwrap();
    assert_eq!(design.top().name.as_str(), "Core");
    assert_eq!(design.top().declared.as_str(), "Core");

    // Instances of the same module below the top keep their generated names.
    let root = "module Leaf(x: in bool) -> (y: out bool) { y = !x; }
        module Tree<const N: uint>(x: in bool) -> (y: out bool) {
            if N > 0 { y = Tree::<N - 1>(x); } else { y = Leaf(x); }
        }";
    let design = compile_top(&[("", root)], Some("Tree::<2>")).unwrap();
    assert_eq!(
        module_names(&design),
        ["Leaf", "Tree__N_0", "Tree__N_1", "Tree"]
    );

    // A module of another package with the top module's name takes a suffix.
    let root = "#[top]
        module Top(x: in bool) -> (y: out bool) { y = b::Top(x); }";
    let other = "pub module Top(x: in bool) -> (y: out bool) { y = !x; }";
    let design = compile_top(&[("", root), ("b", other)], None).unwrap();
    assert_eq!(module_names(&design), ["Top__2", "Top"]);
}

/// The emitted modules' names, sorted.
fn sorted_names(design: &Design) -> Vec<&str> {
    let mut names = module_names(design);
    names.sort_unstable();
    names
}

#[test]
fn a_generic_module_with_one_instance_takes_its_declared_name() {
    // An argument of the top module that only reaches its RAM's contents.
    let root = "module Ram<const IMAGE: str>(x: in u<8>) -> (y: out u<8>) { y = x +% IMAGE.len(); }
        module Soc<const IMAGE: str>(x: in u<8>) -> (y: out u<8>) { y = Ram::<IMAGE>(x); }";
    for top in ["Soc::<\"../build/fib\">", "Soc::<\"../build/sum\">"] {
        let design = compile_top(&[("", root)], Some(top)).unwrap();
        assert_eq!(module_names(&design), ["Ram", "Soc"]);
        assert_eq!(outputs(&design, &[1]), [13]);
    }

    // A second instance with other arguments gives both their mangled names.
    let two = root.replace("Ram::<IMAGE>(x)", "Ram::<IMAGE>(Ram::<\"boot\">(x))");
    let design = compile_top(&[("", &two)], Some("Soc::<\"fib\">")).unwrap();
    assert_eq!(
        sorted_names(&design),
        ["Ram__IMAGE_s3_666962", "Ram__IMAGE_s4_626f6f74", "Soc"]
    );

    // Two instances with the same arguments are one module.
    let same = root.replace("Ram::<IMAGE>(x)", "Ram::<IMAGE>(Ram::<IMAGE>(x))");
    let design = compile_top(&[("", &same)], Some("Soc::<\"fib\">")).unwrap();
    assert_eq!(module_names(&design), ["Ram", "Soc"]);

    // The top module is not counted, and takes the name first.
    let chain = "module Chain<const N: uint>(x: in u<4>) -> (y: out u<4>) {
            if N > 0 { y = Chain::<N - 1>(x) +% 1; } else { y = x; }
        }";
    let design = compile_top(&[("", chain)], Some("Chain::<1>")).unwrap();
    assert_eq!(module_names(&design), ["Chain__N_0", "Chain"]);
}

#[test]
fn a_declared_name_another_module_wants_is_mangled() {
    // A non-generic module of another package.
    let root = "module Counter<const S: uint>(x: in u<4>) -> (y: out u<4>) { y = x +% S; }
        #[top]
        module Top(x: in u<4>) -> (p: out u<4>, q: out u<4>) {
            p = Counter::<3>(x);
            q = b::Counter(x);
        }";
    let other = "pub module Counter(x: in u<4>) -> (y: out u<4>) { y = x +% 1; }";
    let design = compile_top(&[("", root), ("b", other)], None).unwrap();
    assert_eq!(sorted_names(&design), ["Counter", "Counter__S_3", "Top"]);
    assert_eq!(outputs(&design, &[1]), [4, 2]);

    // Two generic modules of the same name with one instance each.
    let a = "pub module Inc<const K: uint>(x: in u<4>) -> (y: out u<4>) { y = x +% K; }";
    let root = "#[top]
        module Top(x: in u<4>) -> (p: out u<4>, q: out u<4>) {
            p = a::Inc::<1>(x);
            q = b::Inc::<2>(x);
        }";
    let design = compile_top(&[("", root), ("a", a), ("b", a)], None).unwrap();
    assert_eq!(sorted_names(&design), ["Inc__K_1", "Inc__K_2", "Top"]);

    // The top module's declared name.
    let inner = "pub module Top<const K: uint>(x: in u<4>) -> (y: out u<4>) { y = x +% K; }";
    let outer = "#[top]\nmodule Top(x: in u<4>) -> (y: out u<4>) { y = inner::Top::<1>(x); }";
    let design = compile_top(&[("", outer), ("inner", inner)], None).unwrap();
    assert_eq!(module_names(&design), ["Top__K_1", "Top"]);

    // The top module's given name, which is then no duplicate.
    let root = "module Leaf<const W: uint>(x: in u<W>) -> (y: out u<W>) { y = x; }
        #[top]
        module Top(x: in u<4>) -> (y: out u<4>) { y = Leaf::<4>(x); }";
    let (design, _) = compile_named(&[("", root)], None, "\"Leaf\"");
    assert_eq!(module_names(&design.unwrap()), ["Leaf__W_4", "Leaf"]);

    // An extern module's external name.
    let root = "module Delay<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }
        #[name(\"Delay\")]
        extern module Ip(a: in u<8>) -> (y: out u<8>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>) { y = Ip(a); z = Delay(a); }";
    let design = compile_top(&[("", root)], None).unwrap();
    assert_eq!(module_names(&design), ["Delay__W_8", "Top"]);
}

#[test]
fn emitted_names_that_differ_only_in_case_clash() {
    // std's `delay` would be `delay.v` next to `Delay.v`.
    let root = "module Delay(x: in u<8>) -> (y: out u<8>) {
            reg r: u<8> = 0;
            r.next = x;
            y = r;
        }
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>) {
            y = Delay(a);
            z = past::<2>(a);
        }";
    let design = compile_top(&[("", root)], None).unwrap();
    assert_eq!(
        sorted_names(&design),
        ["Delay", "Top", "delay__N_2__T_u8__D_Sys", "past"]
    );

    // Two non-generic modules take a suffix.
    let a = "pub module Inc(x: in u<4>) -> (y: out u<4>) { y = x +% 1; }";
    let b = "pub module inc(x: in u<4>) -> (y: out u<4>) { y = x +% 2; }";
    let root = "#[top]
        module Top(x: in u<4>) -> (p: out u<4>, q: out u<4>) {
            p = a::Inc(x);
            q = b::inc(x);
        }";
    let design = compile_top(&[("", root), ("a", a), ("b", b)], None).unwrap();
    assert_eq!(module_names(&design), ["Inc", "inc__2", "Top"]);
    assert_eq!(outputs(&design, &[1]), [2, 3]);

    // A given top module name.
    let (result, at) = compile_named(&[("", root), ("a", a), ("b", b)], None, "\"INC\"");
    let Err(CompileError::Elab(error)) = result else {
        panic!("the program should fail to elaborate: {result:?}");
    };
    assert_eq!(error.kind, ElabErrorKind::DuplicateName(name("INC")));
    assert_eq!(at.as_deref(), Some("\"INC\""));
    assert_eq!(
        error.labels[0].1,
        "module `Inc` is emitted as `Inc`, a name that differs only in case"
    );

    // An external name names no emitted file and is compared as written.
    let root = "module Delay<const W: uint>(a: in u<W>) -> (y: out u<W>) { y = a; }
        #[name(\"delay\")]
        extern module Ip(a: in u<8>) -> (y: out u<8>);
        #[top]
        module Top(a: in u<8>) -> (y: out u<8>, z: out u<8>) { y = Ip(a); z = Delay(a); }";
    let design = compile_top(&[("", root)], None).unwrap();
    assert_eq!(module_names(&design), ["Delay", "Top"]);
}

#[test]
fn a_module_that_is_not_emitted_takes_no_name() {
    // The model elaborates before `Model`, but only `Model` is emitted.
    let a = "pub module Model(x: in u<4>) -> (y: out u<4>) { y = x; }
        #[sim(Model)]
        pub extern module Ip(x: in u<4>) -> (y: out u<4>);";
    let root = "module Model(x: in u<4>) -> (y: out u<4>) { y = x +% 1; }
        #[top]
        module Top(x: in u<4>) -> (p: out u<4>, q: out u<4>) {
            p = a::Ip(x);
            q = Model(x);
        }";
    let design = compile_top(&[("", root), ("a", a)], None).unwrap();
    let emitted = crate::verilog::emit_verilog(&design);
    let mut names: Vec<&str> = emitted.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Model", "Top"]);
}

#[test]
fn a_given_name_names_the_top_module() {
    let files = [("", "use a::Core;"), ("a", CORE)];
    let (design, _) = compile_named(&files, Some("Core::<4>"), "\"core_4\"");
    let design = design.unwrap();
    assert_eq!(design.top().name.as_str(), "core_4");
    assert_eq!(design.top().declared.as_str(), "Core");
    let verilog = crate::verilog::emit_verilog(&design);
    assert_eq!(verilog[0].0.as_str(), "core_4");
    assert!(verilog[0].1.contains("module core_4 ("), "{}", verilog[0].1);

    // A name equal to a name the top module's own module could take below it.
    let root = "module Leaf(x: in bool) -> (y: out bool) { y = x; }
        #[top]
        module Top(x: in bool) -> (y: out bool) { y = Leaf(x); }";
    let (design, _) = compile_named(&[("", root)], None, "\"Top\"");
    assert_eq!(module_names(&design.unwrap()), ["Leaf", "Top"]);
}

#[test]
fn a_given_name_another_module_takes_is_a_duplicate() {
    let root = "module Leaf<const W: uint>(x: in u<W>) -> (y: out u<W>) { y = x; }
        #[top]
        module Top(x: in u<4>) -> (y: out u<4>, z: out u<8>) {
            let a = Leaf::<4>(x);
            y = Leaf::<4>(a);
            z = Leaf::<8>(0);
        }";
    let (result, at) = compile_named(&[("", root)], None, "\"Leaf__W_4\"");
    let Err(CompileError::Elab(error)) = result else {
        panic!("the program should fail to elaborate: {result:?}");
    };
    assert_eq!(error.kind, ElabErrorKind::DuplicateName(name("Leaf__W_4")));
    assert_eq!(at.as_deref(), Some("\"Leaf__W_4\""));
    assert_eq!(error.labels.len(), 1);
    let (span, label) = &error.labels[0];
    assert_eq!(&root[span.start as usize..span.end as usize], "Leaf::<4>");
    assert_eq!(label, "module `Leaf::<4>` is emitted under the same name");

    // A non-generic module's name, and in another package.
    let root = "#[top]
        module Top(x: in bool) -> (y: out bool) { y = b::Inner(x); }";
    let other = "pub module Inner(x: in bool) -> (y: out bool) { y = !x; }";
    let (result, at) = compile_named(&[("", root), ("b", other)], None, "\"Inner\"");
    let Err(CompileError::Elab(error)) = result else {
        panic!("the program should fail to elaborate: {result:?}");
    };
    assert_eq!(error.kind, ElabErrorKind::DuplicateName(name("Inner")));
    assert_eq!(at.as_deref(), Some("\"Inner\""));
}

#[test]
fn a_given_name_an_extern_module_has_is_a_duplicate() {
    let root = "#[name(\"ip_core\")]
        extern module Ip(x: in bool) -> (y: out bool);
        #[top]
        module Top(x: in bool) -> (y: out bool) { y = Ip(x); }";
    let (result, _) = compile_named(&[("", root)], None, "\"ip_core\"");
    let Err(CompileError::Elab(error)) = result else {
        panic!("the program should fail to elaborate: {result:?}");
    };
    assert_eq!(error.kind, ElabErrorKind::DuplicateName(name("ip_core")));
    let at = &root[error.span.start as usize..error.span.end as usize];
    assert_eq!(at, "\"ip_core\"");
    let (span, label) = &error.labels[0];
    assert_eq!(
        span.source,
        SourceId::new(1),
        "the label is at the given name"
    );
    assert_eq!((span.start, span.end), (0, 9));
    assert_eq!(label, "module `Top` is emitted under the same name");
}

#[test]
fn a_given_name_a_model_takes_is_free() {
    // A model is not emitted, so the top module may have its name.
    let root = "module IpModel(x: in bool) -> (y: out bool) { y = !x; }
        #[name(\"ip_core\"), sim(IpModel)]
        extern module Ip(x: in bool) -> (y: out bool);
        #[top]
        module Top(x: in bool) -> (y: out bool) { y = Ip(x); }";
    let (design, _) = compile_named(&[("", root)], None, "\"IpModel\"");
    let design = design.unwrap();
    assert_eq!(design.top().name.as_str(), "IpModel");
    let verilog = crate::verilog::emit_verilog(&design);
    let names: Vec<&str> = verilog.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["IpModel"]);

    // Nor is `--top-name` checked against it.
    let name = TopName::new("IpModel", Span::command_line()).unwrap();
    let design = compile_sources(&sources(&[("", root)]), None, Some(&name)).unwrap();
    assert_eq!(design.top().name.as_str(), "IpModel");
}

#[test]
fn a_duplicate_top_name_from_the_command_line_says_so() {
    let root = "module Leaf(x: in bool) -> (y: out bool) { y = !x; }
        #[top]
        module Top(x: in bool) -> (y: out bool) { y = Leaf(x); }";
    let given = TopName::new("Leaf", Span::command_line()).unwrap();
    let Err(CompileError::Elab(error)) =
        compile_sources(&sources(&[("", root)]), None, Some(&given)).map_err(first_error)
    else {
        panic!("the program should fail to elaborate");
    };
    assert_eq!(error.kind, ElabErrorKind::DuplicateName(name("Leaf")));
    assert_eq!(error.span, Span::command_line());
    let labels: Vec<&str> = error
        .labels
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "module `Leaf` is emitted under the same name",
            "`--top-name` gives the top module this name"
        ]
    );
}
