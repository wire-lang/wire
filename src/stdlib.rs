//! The standard library's sources, embedded in the binary. Each file is a
//! package under `std`.

use std::path::PathBuf;
use std::sync::LazyLock;

use crate::compile::Source;
use crate::lexer::Symbol;
use crate::source::{SourceFile, SourceId};

struct StdFile {
    /// The package's path below `std`: empty for `std` itself.
    package: &'static [&'static str],
    /// The file's name in diagnostics, after `<std>/`.
    name: &'static str,
    text: &'static str,
}

const FILES: [StdFile; 10] = [
    StdFile {
        package: &[],
        name: "root.wire",
        text: include_str!("../std/root.wire"),
    },
    StdFile {
        package: &["prelude"],
        name: "prelude.wire",
        text: include_str!("../std/prelude.wire"),
    },
    StdFile {
        package: &["math"],
        name: "math.wire",
        text: include_str!("../std/math.wire"),
    },
    StdFile {
        package: &["reduce"],
        name: "reduce.wire",
        text: include_str!("../std/reduce.wire"),
    },
    StdFile {
        package: &["bits"],
        name: "bits.wire",
        text: include_str!("../std/bits.wire"),
    },
    StdFile {
        package: &["fsm"],
        name: "fsm.wire",
        text: include_str!("../std/fsm.wire"),
    },
    StdFile {
        package: &["stream"],
        name: "stream.wire",
        text: include_str!("../std/stream.wire"),
    },
    StdFile {
        package: &["cdc"],
        name: "cdc.wire",
        text: include_str!("../std/cdc.wire"),
    },
    StdFile {
        package: &["reset"],
        name: "reset.wire",
        text: include_str!("../std/reset.wire"),
    },
    StdFile {
        package: &["test"],
        name: "test.wire",
        text: include_str!("../std/test.wire"),
    },
];

pub const FILE_COUNT: usize = FILES.len();

static SOURCE_FILES: LazyLock<Vec<SourceFile>> = LazyLock::new(|| {
    FILES
        .iter()
        .map(|file| SourceFile::new(format!("<std>/{}", file.name), file.text.to_owned()))
        .collect()
});

/// The source file of the standard library file `index`.
pub fn file(index: usize) -> &'static SourceFile {
    &SOURCE_FILES[index]
}

/// The standard library's files, each with its package's path from the root.
pub fn sources() -> Vec<Source<'static>> {
    FILES
        .iter()
        .enumerate()
        .map(|(index, file)| Source {
            package: std::iter::once("std")
                .chain(file.package.iter().copied())
                .map(Symbol::from)
                .collect(),
            id: SourceId::std_file(index as u32),
            text: file.text,
            directory: PathBuf::new(),
            file: Symbol::from(self::file(index).name.as_str()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::compile::{compile_tests, source_tests, spool_sources};
    use crate::diagnostics::Diagnostic;
    use crate::source::SourceMap;
    use crate::spool;
    use crate::testbench::tests::parallel_map;
    use crate::testing::{Failure, run_test};

    /// Runs the standard library's behaviour tests in the simulator, and
    /// also in Verilator if `verilator`. Fails naming every test that fails.
    fn run_behaviour_tests(verilator: bool) {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("std/tests");
        let mut sources = SourceMap::default();
        let spool = spool::load(&directory, &mut sources).expect("the test spool loads");
        let tests = source_tests(&spool_sources(&spool, &sources), "")
            .expect("the tests parse")
            .tests;
        assert!(tests.len() >= 37, "found {} tests", tests.len());

        let runs = parallel_map(tests, |test| {
            let failures = match test.result {
                Ok((design, settings)) => {
                    let tested = run_test(&design, settings, verilator, None);
                    tested.expect("no trace to write").failures
                }
                Err(errors) => errors
                    .into_iter()
                    .map(|error| Failure::Diagnostic(Diagnostic::from(error)))
                    .collect(),
            };
            (test.name, failures)
        });

        let mut failed = Vec::new();
        for (name, failures) in runs {
            for failure in failures {
                let text = match failure {
                    Failure::Diagnostic(diagnostic) => {
                        diagnostic.render(&sources, crate::color::Palette::default())
                    }
                    Failure::Verilator(output) => output,
                };
                failed.push(format!("{name}:\n{text}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn behaviour_tests_pass_in_the_simulator() {
        run_behaviour_tests(false);
    }

    #[test]
    #[ignore = "needs Verilator 5"]
    fn behaviour_tests_pass_in_verilator() {
        run_behaviour_tests(true);
    }

    /// The diagnostics of running the single test in `source`, rendered.
    fn failures(source: &str) -> Vec<(String, String)> {
        let mut sources = SourceMap::default();
        let id = sources.add("t.wire", source.to_owned());
        let mut tests = compile_tests(id, source, Path::new(""), "").unwrap();
        let (design, settings) = tests.remove(0).result.unwrap();
        run_test(&design, settings, false, None)
            .unwrap()
            .failures
            .into_iter()
            .map(|failure| match failure {
                Failure::Diagnostic(diagnostic) => (
                    diagnostic.code.to_string(),
                    diagnostic.render(&sources, crate::color::Palette::default()),
                ),
                Failure::Verilator(output) => ("Verilator".to_owned(), output),
            })
            .collect()
    }

    #[test]
    fn a_gray_count_that_jumps_fails() {
        let source = "domain F { clock: fclk, period_ps: 5_000 }
            #[test(cycles = 6)]
            module t() {
                reg n: u<4> = 0;
                n.next = n +% 2;
                let y: u<4> @F = std::cdc::GrayCount(n);
            }";
        let failures = failures(source);
        let [(code, rendered)] = failures.as_slice() else {
            panic!("one failure: {failures:?}");
        };
        assert_eq!(code, "AssertionFailed");
        assert!(rendered.starts_with("<std>/cdc.wire:"), "{rendered}");
        assert!(
            rendered.contains("the count changes by more than one between edges"),
            "{rendered}"
        );
    }

    #[test]
    fn sync_bits_with_two_bits_changing_fails() {
        let source = "domain F { clock: fclk, period_ps: 5_000 }
            #[test(cycles = 6)]
            module t() {
                reg n: u<4> = 0;
                n.next = n +% 1;
                let y: u<4> @F = std::cdc::SyncBits(n);
            }";
        let failures = failures(source);
        let [(code, rendered)] = failures.as_slice() else {
            panic!("one failure: {failures:?}");
        };
        assert_eq!(code, "AssertionFailed");
        assert!(rendered.starts_with("<std>/cdc.wire:"), "{rendered}");
        assert!(
            rendered.contains("more than one bit changes between edges"),
            "{rendered}"
        );
    }

    #[test]
    fn a_failed_expectation_points_into_the_standard_library() {
        let source = "#[test(cycles = 3)]
            module t() {
                reg n: u<4> = 0;
                n.next = n +% 1;
                std::test::expect(n, [0, 1, 7]);
            }";
        let mut sources = SourceMap::default();
        let id = sources.add("t.wire", source.to_owned());
        let mut tests = compile_tests(id, source, Path::new(""), "").unwrap();
        let (design, settings) = tests.remove(0).result.unwrap();
        let failures = run_test(&design, settings, false, None).unwrap().failures;
        let [Failure::Diagnostic(diagnostic)] = failures.as_slice() else {
            panic!("one diagnostic");
        };
        let rendered = diagnostic.render(&sources, crate::color::Palette::default());
        assert_eq!(diagnostic.code, "AssertionFailed");
        assert!(
            rendered.starts_with("<std>/test.wire:"),
            "the assertion is in the standard library: {rendered}"
        );
        assert!(
            rendered.contains("at 30000 ps, in cycle 3 of `Sys`"),
            "the third edge after the reset edge fails: {rendered}"
        );
        assert!(
            rendered.contains("t.wire:5:17: note: in `expect_0`, instantiated here"),
            "the call is labelled: {rendered}"
        );
    }
}
