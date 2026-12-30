use super::*;
use crate::compile::{Source, check_sources};
use crate::diagnostics::Diagnostic;

/// Every distinct error `wire check` finds in the program `files`, each
/// its package's path and its text, in order of file and position: the
/// index of its file, its kind, and the text its span covers.
fn program_errors(files: &[(&str, &str)]) -> Vec<(usize, &'static str, String)> {
    let sources: Vec<Source> = files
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
        .collect();
    let mut seen = HashSet::new();
    let mut diagnostics: Vec<Diagnostic> = check_sources(&sources, None, None)
        .errors
        .into_iter()
        .map(Diagnostic::from)
        .filter(|diagnostic| seen.insert((diagnostic.span, diagnostic.message.clone())))
        .collect();
    let file = |source: SourceId| {
        (0..files.len())
            .find(|&index| SourceId::new(index as u32) == source)
            .expect("an error is in one of the files")
    };
    diagnostics.sort_by_key(|diagnostic| (file(diagnostic.span.source), diagnostic.span.start));
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            let span = diagnostic.span;
            let index = file(span.source);
            let text = &files[index].1[span.start as usize..span.end as usize];
            (index, diagnostic.code, text.to_owned())
        })
        .collect()
}

/// `program_errors` for the program of the one file `source`: each
/// error's kind and the text its span covers.
fn errors(source: &str) -> Vec<(&'static str, String)> {
    let errors = program_errors(&[("", source)]);
    errors
        .into_iter()
        .map(|(_, kind, text)| (kind, text))
        .collect()
}

fn found(errors: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    errors
        .iter()
        .map(|&(kind, text)| (kind, text.to_owned()))
        .collect()
}

#[test]
fn each_statement_is_lowered_after_an_error_in_another() {
    let source = "#[top]
        module Top(a: u<8>, en: bool) -> (y: u<8>, z: u<8>) {
            let wide: u<4> = 300;
            y = a + en;
            z = a & 0x1ff;
        }";
    assert_eq!(
        errors(source),
        found(&[
            ("ValueOutOfRange", "300"),
            ("NotInteger", "a + en"),
            ("ValueOutOfRange", "0x1ff"),
        ])
    );
}

#[test]
fn reads_of_a_let_with_an_error_are_not_reported() {
    let source = "#[top]
        module Top(en: bool) -> (y: u<8>) {
            reg count: u<8> = 0;
            let step: u<8> = en + 1;
            count.next = count +% step;
            y = step;
        }";
    assert_eq!(errors(source), found(&[("IntegerAsBool", "1")]));
}

#[test]
fn reads_of_a_declaration_with_an_error_are_not_reported() {
    let source = "#[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            reg r: u<0> = 0;
            r.next = a;
            y = r;
            z = a;
            z = a;
        }";
    assert_eq!(
        errors(source),
        found(&[("InvalidWidth", "u<0>"), ("MultipleDrivers", "z")])
    );
}

#[test]
fn an_unknown_name_is_reported_at_its_first_read_in_an_instance() {
    let source = "#[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            y = count;
            z = count +% a;
        }";
    assert_eq!(errors(source), found(&[("UnknownName", "count")]));
}

#[test]
fn a_signal_a_statement_with_an_error_assigns_is_not_checked_for_drivers() {
    let source = "#[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>, w: u<8>) {
            y = missing;
            y = a;
            comb {
                z = a;
                if a == 0 {
                    z = true;
                }
            }
            let part: [u<8>; 2];
            part[0] = a;
            part[1] = bad;
            w = part[0] +% part[1];
        }";
    assert_eq!(
        errors(source),
        found(&[
            ("UnknownName", "missing"),
            ("TypeMismatch", "true"),
            ("UnknownName", "bad"),
        ])
    );
}

#[test]
fn a_generate_construct_with_an_error_is_skipped() {
    let source = "#[top]
        module Top<const N: uint = 2>(a: u<8>) -> (y: u<8>, z: u<8>) {
            if N / 0 == 1 {
                y = a;
            } else {
                y = 0;
            }
            for i in 0..N {
                let t: u<8> = a +% i;
            }
            z = a & 0x1ff;
        }";
    assert_eq!(
        errors(source),
        found(&[("DivisionByZero", "0"), ("ValueOutOfRange", "0x1ff")])
    );
}

#[test]
fn a_constant_with_an_error_is_reported_once() {
    let source = "const BAD: uint = 1 / 0;
        const MORE: uint = BAD + 1;
        module Child<const W: uint>(a: u<8>) -> (y: u<8>) { y = a; }
        #[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            const LOCAL: uint = MORE;
            y = Child::<BAD>(a);
            z = a +% LOCAL;
        }";
    assert_eq!(errors(source), found(&[("DivisionByZero", "0")]));
}

#[test]
fn an_instance_with_an_error_is_reported_once_and_still_connected() {
    let source = "module Broken(a: u<8>) -> (y: u<8>) {
            y = a + true;
        }
        #[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            let first = Broken(a);
            let second = Broken(a);
            y = first.y +% second.y;
            z = first.missing;
        }";
    let errors = errors(source);
    assert_eq!(
        errors,
        found(&[("NotInteger", "a + true"), ("UnknownOutput", "missing")])
    );
}

#[test]
fn an_instance_whose_ports_have_an_error_is_failed() {
    let source = "module Odd<const W: uint>(a: u<W>) -> (y: u<W>) { y = a; }
        #[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            let odd = Odd::<0>(a);
            y = odd.y;
            z = Odd::<0>(a);
        }";
    assert_eq!(errors(source), found(&[("InvalidWidth", "u<W>")]));
}

#[test]
fn whole_module_checks_are_left_out_after_an_error() {
    let looped = "#[top]
        module Top(a: u<8>) -> (y: u<8>) {
            let w: u<8>;
            w = w +% a;
            y = w;
        }";
    assert_eq!(errors(looped)[0].0, "CombinationalLoop");

    let broken = "#[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            let w: u<8>;
            w = w +% a;
            y = w;
            z = missing;
        }";
    assert_eq!(errors(broken), found(&[("UnknownName", "missing")]));
}

#[test]
fn errors_in_several_items_are_reported() {
    let source = "#[reset]
        struct P { a: u<8> }
        domain Fast { clock: clk, edge: sideways }
        #[top]
        module Top(a: u<8>) -> (y: u<8>) {
            y = a;
        }";
    assert_eq!(
        errors(source),
        found(&[
            ("UnknownName", "reset"),
            ("InvalidDomainSetting", "sideways")
        ])
    );
}

#[test]
fn modules_that_nothing_reaches_are_checked() {
    let source = "module Plain(a: u<8>) -> (y: u<8>) {
            y = missing;
        }
        module Defaulted<const W: uint = 4>(a: u<W>) -> (y: u<W>) {
            y = a + true;
        }
        module Generic<const W: uint>(a: u<W>) -> (y: u<W>) {
            y = nope;
        }
        module Clocked<domain D>(a: u<8> @D) -> (y: u<8> @D) {
            y = nope;
        }
        module Bidirectional(pad: inout u<8>) -> () {
            let unused = also_missing;
        }
        pipeline twice(x: u<8>) -> u<8> latency 1 {
            stage;
            x + undefined
        }
        extern module Ip(a: u<8>) -> (y: u<8> @Unknown);
        #[top]
        module Top(a: u<8>) -> (y: u<8>) {
            y = a;
        }";
    assert_eq!(
        errors(source),
        found(&[
            ("UnknownName", "missing"),
            ("NotInteger", "a + true"),
            ("UnknownName", "also_missing"),
            ("UnknownName", "undefined"),
            ("UnknownName", "Unknown"),
        ])
    );
}

#[test]
fn a_module_reached_from_the_top_is_not_checked_again_on_its_own() {
    let source = "module Leaf<const W: uint = 8>(a: u<W>) -> (y: u<W>) {
            y = a +% W;
        }
        #[top]
        module Top(a: u<4>) -> (y: u<4>) {
            y = Leaf::<4>(a);
        }";
    assert_eq!(errors(source), found(&[]));
}

#[test]
fn each_file_reports_its_first_lex_or_parse_error() {
    let files = [
        (
            "",
            "#[top] module Top(a: u<8>) -> (y: u<8>) { y = a +; y = ; }",
        ),
        ("a", "pub module A(a: u<8>) -> (y: u<8>) { y = (a; }"),
        ("b", "pub module B() -> () { let s = \"open; }"),
    ];
    assert_eq!(
        program_errors(&files),
        vec![
            (0, "ExpectedExpression", ";".to_owned()),
            (1, "ExpectedToken", ";".to_owned()),
            (2, "UnterminatedString", "\"open; }".to_owned()),
        ]
    );
}

#[test]
fn resolving_reports_every_error_of_its_step() {
    let duplicates = [
        ("", "#[top] module Top() -> () {} module Top() -> () {}"),
        ("a", "pub module A() -> () {} module A() -> () {}"),
    ];
    assert_eq!(
        program_errors(&duplicates),
        vec![
            (0, "DuplicateName", "Top".to_owned()),
            (1, "DuplicateName", "A".to_owned()),
        ]
    );

    let imports = [
        (
            "",
            "use a::Missing;\nuse b::Other;\n#[top] module Top() -> () {}",
        ),
        ("a", "pub module A() -> () {}"),
    ];
    assert_eq!(
        program_errors(&imports),
        vec![
            (0, "UnresolvedImport", "Missing".to_owned()),
            (0, "UnresolvedImport", "b".to_owned()),
        ]
    );
}

#[test]
fn a_budget_an_instance_exceeds_stops_only_that_instance() {
    let source = "module Spin(a: bool) -> (y: bool) {
            for i in 0..1_000_000_000 {}
            y = missing;
        }
        #[top]
        module Top(a: bool) -> (y: bool, z: u<4>) {
            y = Spin(a);
            z = 300;
        }";
    assert_eq!(
        errors(source),
        found(&[
            ("ElaborationLimit", "for i in 0..1_000_000_000 {}"),
            ("ValueOutOfRange", "300"),
        ])
    );
}

#[test]
fn nesting_too_deep_stops_only_the_innermost_instance() {
    let source = "module Deep<const N: uint>(a: u<8>) -> (y: u<8>) {
            y = Deep::<N + 1>(a);
        }
        module Other(a: u<8>) -> (y: u<8>) { y = a & 0x1ff; }
        #[top]
        module Top(a: u<8>) -> (y: u<8>, z: u<8>) {
            y = Deep::<0>(a);
            z = Other(a);
        }";
    assert_eq!(
        errors(source),
        found(&[
            ("ElaborationLimit", "Deep::<N + 1>"),
            ("ValueOutOfRange", "0x1ff"),
        ])
    );

    // `Other` is found from `Top`, not as a module nothing reaches.
    let source = [Source {
        package: Vec::new(),
        id: SourceId::new(0),
        text: source,
        directory: std::path::PathBuf::new(),
        file: Symbol::from(""),
    }];
    let labels: Vec<String> = check_sources(&source, None, None)
        .errors
        .into_iter()
        .map(Diagnostic::from)
        .filter(|diagnostic| diagnostic.code == "ValueOutOfRange")
        .flat_map(|diagnostic| diagnostic.labels)
        .map(|(_, label)| label)
        .collect();
    assert_eq!(labels, ["in `Other`, instantiated here"]);
}

#[test]
fn an_enum_whose_encoding_has_an_error_is_still_declared() {
    let source = "#[encoding(sideways)]
        enum E { A, B }
        #[top]
        module Top(a: bool) -> (y: bool) {
            let e: E = E::A;
            y = e == E::B;
        }";
    assert_eq!(errors(source), found(&[("UnknownName", "sideways")]));
}

#[test]
fn types_nothing_uses_are_checked() {
    let source = "type A = Nope;
        type Wide = u<4> @Sys;
        struct P { x: Missing }
        enum E { V(Lost) }
        interface I { v: out Gone }
        interface Stream<T> { valid: out bool, data: out T }
        type Words = Stream<u<4>>;
        type Fine = [u<4>; 2];
        struct Pair<T> { a: T, b: Unknown }
        #[top]
        module Top(a: u<4>) -> (y: u<4>) { y = a; }";
    assert_eq!(
        errors(source),
        found(&[
            ("UnknownName", "Nope"),
            ("UnexpectedDomain", "u<4> @Sys"),
            ("UnknownName", "Missing"),
            ("UnknownName", "Lost"),
            ("UnknownName", "Gone"),
            ("NotPackable", "Stream<u<4>>"),
        ])
    );

    // A type that is used reports its error once.
    let used = "struct P { x: Missing }
        #[top]
        module Top(a: P) -> (y: P) { y = a; }";
    assert_eq!(errors(used), found(&[("UnknownName", "Missing")]));
}

#[test]
fn an_unreached_module_is_checked_at_its_defaults_in_any_order() {
    let top = "#[top] module Top(a: u<4>) -> (y: u<4>) @Sys { y = a; }";
    let inner = "module Inner<const N: uint = 9>(a: u<N>) -> (y: u<8>) @Sys { y = a; }";
    let outer = "module Outer(a: u<8>) -> (y: u<8>) @Sys { y = Inner::<8>(a); }";
    let expected = found(&[("TypeMismatch", "a")]);
    assert_eq!(errors(&format!("{top} {inner} {outer}")), expected);
    assert_eq!(errors(&format!("{top} {outer} {inner}")), expected);

    // The same for modules in a domain that is a guess.
    let inner = inner.replace(" @Sys", "");
    let outer = outer.replace(" @Sys", "");
    let used = "module Used<const B: bool = false>(a: u<8>) -> (y: u<8>) { if B { y = Outer(a); } else { y = a; } }";
    assert_eq!(errors(&format!("{top} {inner} {outer} {used}")), expected);
    assert_eq!(errors(&format!("{top} {used} {outer} {inner}")), expected);
}

#[test]
fn a_module_without_a_domain_is_checked_at_its_defaults_too() {
    let source = |narrow: &str| {
        format!(
            "domain A {{ clock: aclk, reset: none }}
            #[top] module Top(a: u<4>) -> (y: u<4>) @Sys {{ y = a; }}
            module Inner<const N: uint = {narrow}>(a: u<N>, idle: bool) -> (y: u<8>) {{ y = a; }}
            module Outer(a: u<8>) -> (y: u<8>) @A {{ y = Inner::<8>(a, true); }}"
        )
    };
    assert_eq!(errors(&source("9")), found(&[("TypeMismatch", "a")]));
    assert_eq!(errors(&source("8")), []);

    // The check at the defaults hides no warning.
    let sources = |text| {
        [Source {
            package: Vec::new(),
            id: SourceId::new(0),
            text,
            directory: std::path::PathBuf::new(),
            file: Symbol::from(""),
        }]
    };
    let same = source("8");
    let wide = source("4").replace("(y: u<8>) { y = a; }", "(y: u<8>) { y = a as u<8>; }");
    for text in [&same, &wide] {
        let checked = check_sources(&sources(text), None, None);
        assert!(checked.errors.is_empty(), "{:?}", checked.errors);
        let warnings: Vec<&str> = checked
            .warnings
            .iter()
            .map(|warning| warning.message.as_str())
            .collect();
        assert_eq!(warnings, ["input `idle` is never read"]);
    }
}
