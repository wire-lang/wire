use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::ast::{ItemKind, SourceFile};
use crate::elab::{
    ElabError, TestSettings, Usage, Warning, check_unreached, has_module, lower_design, lower_test,
    test_modules,
};
use crate::ir::Design;
use crate::lexer::{LexError, Symbol, Token, lex};
use crate::parser::{ParseError, parse_source_file};
use crate::resolve::{Program, ProgramFile, Resolver, reserved_declarations};
use crate::source::{SourceId, SourceMap, Span, Spanned};
use crate::spool::{Spool, SpoolError, TopName, TopRequest};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum CompileError {
    #[error(transparent)]
    Lex(#[from] LexError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error(transparent)]
    Elab(#[from] ElabError),
    #[error(transparent)]
    Spool(#[from] SpoolError),
    #[error("no module can be the top module")]
    NoModule,
}

/// What compiling gives, and the warnings it found.
pub struct Compiled<T> {
    pub result: Result<T, Vec<CompileError>>,
    pub warnings: Vec<Warning>,
}

impl<T> Compiled<T> {
    fn failed(errors: Vec<CompileError>) -> Self {
        Self {
            result: Err(errors),
            warnings: Vec::new(),
        }
    }
}

/// What checking a program found.
#[derive(Default)]
pub struct Checked {
    pub errors: Vec<CompileError>,
    pub warnings: Vec<Warning>,
}

/// The test modules elaborated, and the warnings found in them.
pub struct Tests {
    pub tests: Vec<Test>,
    pub warnings: Vec<Warning>,
}

/// A test module, elaborated as the top module.
pub struct Test {
    /// Its path from the root package.
    pub name: Symbol,
    pub result: Result<(Design, TestSettings), Vec<CompileError>>,
}

/// A source file of a program: its package, and its text.
pub struct Source<'s> {
    /// The package's path from the root package: empty for the root package.
    pub package: Vec<Symbol>,
    pub id: SourceId,
    pub text: &'s str,
    /// The directory paths in the file are relative to.
    pub directory: PathBuf,
    /// The file as the Verilog output names it (`ProgramFile::file`).
    pub file: Symbol,
}

/// The compiler thread's stack size, with room for `MAX_DEPTH` nested constants in debug builds.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
const STACK_SIZE: usize = 64 << 20;

/// Lexes, parses and elaborates `source`'s top module and its instances.
/// Paths in `source` are relative to the working directory.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compile(source_id: SourceId, source: &str) -> Result<Design, Vec<CompileError>> {
    compile_in(source_id, source, Path::new(""))
}

/// `compile` for a source in `directory`, which its paths are relative to.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compile_in(
    source_id: SourceId,
    source: &str,
    directory: &Path,
) -> Result<Design, Vec<CompileError>> {
    let root = Source {
        package: Vec::new(),
        id: source_id,
        text: source,
        directory: directory.to_path_buf(),
        file: Symbol::from(""),
    };
    compile_sources(&[root], None, None)
}

/// Lexes, parses and elaborates the program made of `sources`, whose top
/// module `top` names, if given, under the name `name` gives, if given.
pub fn compile_sources(
    sources: &[Source],
    top: Option<&TopRequest>,
    name: Option<&TopName>,
) -> Result<Design, Vec<CompileError>> {
    build_sources(sources, top, name).result
}

/// `compile_sources`, with the warnings it finds.
pub fn build_sources(
    sources: &[Source],
    top: Option<&TopRequest>,
    name: Option<&TopName>,
) -> Compiled<Design> {
    on_compiler_thread(|| {
        let program = match parse(sources) {
            Ok(program) => program,
            Err(errors) => return Compiled::failed(errors),
        };
        let resolver = match resolve(&program) {
            Ok(resolver) => resolver,
            Err(errors) => return Compiled::failed(errors),
        };
        let mut usage = Usage::default();
        let result = elaborate_reaching(
            &program,
            &resolver,
            top,
            name,
            &mut HashSet::new(),
            &mut usage,
        );
        let result = match result {
            Ok(design) => match add_reserved(&program, Vec::new()) {
                errors if errors.is_empty() => Ok(design),
                errors => Err(errors),
            },
            Err(errors) => Err(add_reserved(&program, errors)),
        };
        Compiled {
            result,
            warnings: usage.warnings(),
        }
    })
}

/// Elaborates the top module of `program` that `top` names, if given,
/// under the name `name` gives, if given. Adds the key of each item it
/// instantiates or calls to `reached`, and what it finds read to `usage`.
fn elaborate_reaching(
    program: &Program,
    resolver: &Resolver,
    top: Option<&TopRequest>,
    name: Option<&TopName>,
    reached: &mut HashSet<Symbol>,
    usage: &mut Usage,
) -> Result<Design, Vec<CompileError>> {
    if !has_module(program) {
        return Err(vec![CompileError::NoModule]);
    }
    lower_design(program, resolver, top, name, reached, usage).map_err(elab_errors)
}

/// Lexes, parses and checks the program made of `sources`, as
/// `check_program` does with the one top module `top` and `name` give.
pub fn check_sources(
    sources: &[Source],
    top: Option<&TopRequest>,
    name: Option<&TopName>,
) -> Checked {
    on_compiler_thread(|| {
        let program = match parse(sources) {
            Ok(program) => program,
            Err(errors) => return Checked::from(errors),
        };
        match resolve(&program) {
            Ok(resolver) => check_program(&program, &resolver, &[(top, name)]),
            Err(errors) => Checked::from(errors),
        }
    })
}

impl From<Vec<CompileError>> for Checked {
    fn from(errors: Vec<CompileError>) -> Self {
        Self {
            errors,
            warnings: Vec::new(),
        }
    }
}

/// Elaborates each top module of `tops`, each a top module path and a
/// name, then each test module, then the modules, pipelines and extern
/// modules of the spool's own files that none of them reaches and whose
/// generic parameters all have defaults, and checks such functions that
/// none of them calls. Returns every error found, and the warnings about
/// what none of them reads.
pub fn check_program(
    program: &Program,
    resolver: &Resolver,
    tops: &[(Option<&TopRequest>, Option<&TopName>)],
) -> Checked {
    let mut errors = Vec::new();
    let mut reached = HashSet::new();
    let mut usage = Usage::default();
    for &(top, name) in tops {
        let elaborated = elaborate_reaching(program, resolver, top, name, &mut reached, &mut usage);
        errors.extend(elaborated.err().into_iter().flatten());
    }
    for (test, _) in test_modules(program, resolver) {
        let elaborated = lower_test(program, resolver, test, &mut reached, &mut usage);
        errors.extend(elaborated.err().into_iter().flat_map(elab_errors));
    }
    let unreached = check_unreached(program, resolver, &reached, &mut usage);
    errors.extend(unreached.into_iter().map(CompileError::Elab));
    let errors = add_reserved(program, errors);
    let mut warnings = usage.warnings();
    warnings.extend(resolver.unused_imports(program));
    Checked { errors, warnings }
}

/// The resolved names of `program`.
pub fn resolve(program: &Program) -> Result<Resolver, Vec<CompileError>> {
    Resolver::new(program).map_err(|errors| {
        let rendered = errors.into_iter().map(ElabError::rendered);
        rendered.map(CompileError::Elab).collect()
    })
}

/// The first of `errors`, found first.
#[cfg(test)]
pub fn first_error(errors: Vec<CompileError>) -> CompileError {
    errors.into_iter().next().expect("a failure has an error")
}

/// `errors` and each reserved name that `program` declares and
/// `errors` doesn't report yet, since elaboration checks only what it reaches.
fn add_reserved(program: &Program, mut errors: Vec<CompileError>) -> Vec<CompileError> {
    for reserved in reserved_declarations(program) {
        let reported = errors.iter().any(|found| match found {
            CompileError::Elab(found) => found.span == reserved.span && found.kind == reserved.kind,
            _ => false,
        });
        if !reported {
            errors.push(CompileError::Elab(reserved.rendered()));
        }
    }
    errors
}

fn elab_errors(errors: Vec<ElabError>) -> Vec<CompileError> {
    errors.into_iter().map(CompileError::Elab).collect()
}

/// Lexes and parses `source`, then elaborates each test module whose name
/// contains `filter`, in declaration order. Paths in `source` are relative
/// to `directory`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compile_tests(
    source_id: SourceId,
    source: &str,
    directory: &Path,
    filter: &str,
) -> Result<Vec<Test>, Vec<CompileError>> {
    let root = Source {
        package: Vec::new(),
        id: source_id,
        text: source,
        directory: directory.to_path_buf(),
        file: Symbol::from(""),
    };
    source_tests(&[root], filter).map(|tests| tests.tests)
}

/// Lexes and parses `sources`, then elaborates each test module whose
/// path contains `filter`: package by package, then in declaration order.
pub fn source_tests(sources: &[Source], filter: &str) -> Result<Tests, Vec<CompileError>> {
    on_compiler_thread(|| {
        let program = parse(sources)?;
        let resolver = resolve(&program)?;
        match add_reserved(&program, Vec::new()) {
            errors if errors.is_empty() => Ok(elaborate_tests(&program, &resolver, filter)),
            errors => Err(errors),
        }
    })
}

/// Elaborates each test module of `program` whose path contains `filter`.
pub fn elaborate_tests(program: &Program, resolver: &Resolver, filter: &str) -> Tests {
    let mut usage = Usage::default();
    let tests = test_modules(program, resolver)
        .into_iter()
        .filter(|(_, name)| name.as_str().contains(filter))
        .map(|(test, name)| {
            let elaborated = lower_test(program, resolver, test, &mut HashSet::new(), &mut usage);
            Test {
                name,
                result: elaborated.map_err(elab_errors),
            }
        })
        .collect();
    Tests {
        tests,
        warnings: usage.warnings(),
    }
}

/// The sources of `spool`, whose texts are in `sources`.
pub fn spool_sources<'s>(spool: &Spool, sources: &'s SourceMap) -> Vec<Source<'s>> {
    spool
        .files
        .iter()
        .map(|file| Source {
            package: file.package.clone(),
            id: file.source,
            text: &sources.file(file.source).text,
            directory: file.directory.clone(),
            file: header_name(spool, &sources.file(file.source).name),
        })
        .collect()
}

/// How the Verilog output names the file at `path`: relative to the spool's
/// directory, or by its name alone for a file without a spool.
pub fn header_name(spool: &Spool, path: &str) -> Symbol {
    let path = Path::new(path);
    let relative = match &spool.directory {
        Some(directory) => path.strip_prefix(directory).unwrap_or(path),
        None => path.file_name().map_or(path, Path::new),
    };
    let parts: Vec<_> = relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    Symbol::from(parts.join("/").as_str())
}

/// Compiles `spool`, whose top module `top` names, if given, under the
/// name `name` gives, if given.
pub fn compile_spool(
    spool: &Spool,
    sources: &SourceMap,
    top: Option<&TopRequest>,
    name: Option<&TopName>,
) -> Compiled<Design> {
    build_sources(&spool_sources(spool, sources), top, name)
}

/// The parsed files of `sources`, after an empty file for the root
/// package if `sources` has none, and then the standard library's files.
/// Fails with the first error of each file that does not lex or parse.
fn parse(sources: &[Source]) -> Result<Program, Vec<CompileError>> {
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for source in sources {
        match parse_file(source) {
            Ok(file) => files.push(file),
            Err(error) => errors.push(error),
        }
    }
    match errors.is_empty() {
        true => Ok(program(files)),
        false => Err(errors),
    }
}

/// Lexes and parses `source`.
pub fn parse_file(source: &Source) -> Result<ProgramFile, CompileError> {
    let tokens = lex(source.id, source.text)?;
    let words = match source.id.std_index() {
        Some(_) => Vec::new(),
        None => words(&tokens),
    };
    let ast = parse_source_file(source.id, tokens)?;
    #[cfg(test)]
    if source.id.std_index().is_none() {
        crate::grammar::record(source.text);
    }
    let uses: Vec<Span> = ast
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::Use(_)))
        .map(|item| item.span)
        .collect();
    let words = words
        .into_iter()
        .filter(|word| !in_any(&uses, word.span))
        .map(|word| word.value)
        .collect();
    Ok(ProgramFile {
        package: source.package.clone(),
        ast,
        directory: source.directory.clone(),
        file: source.file.clone(),
        words,
    })
}

/// The identifiers of `tokens` that follow no `.` or `::` and come before
/// no single `:`.
fn words(tokens: &[Spanned<Token>]) -> Vec<Spanned<Symbol>> {
    let mut found = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        let Token::Ident(name) = &token.value else {
            continue;
        };
        let before = at.checked_sub(1).map(|before| &tokens[before].value);
        let after = tokens.get(at + 1).map(|after| &after.value);
        if matches!(before, Some(Token::Dot | Token::DoubleColon))
            || matches!(after, Some(Token::Colon))
        {
            continue;
        }
        found.push(Spanned {
            value: name.clone(),
            span: token.span,
        });
    }
    found
}

/// Whether `span` is inside one of `spans`, which are in order and apart.
fn in_any(spans: &[Span], span: Span) -> bool {
    let after = spans.partition_point(|other| other.start <= span.start);
    after > 0 && span.end <= spans[after - 1].end
}

/// The program of `files`: an empty file for the root package if `files`
/// has none, then `files`, then the standard library's files.
pub fn program(files: Vec<ProgramFile>) -> Program {
    let root = match files.iter().any(|file| file.package.is_empty()) {
        true => None,
        false => Some(ProgramFile {
            package: Vec::new(),
            ast: SourceFile {
                items: Vec::new(),
                span: Span::command_line(),
            },
            directory: PathBuf::new(),
            file: Symbol::from(""),
            words: HashSet::new(),
        }),
    };
    let std = crate::stdlib::sources()
        .iter()
        .map(|source| parse_file(source).expect("the standard library parses"))
        .collect::<Vec<_>>();
    let files = root.into_iter().chain(files).chain(std).collect();
    Program { files }
}

/// Runs `compile` on a thread with a large stack.
#[cfg(not(target_family = "wasm"))]
pub fn on_compiler_thread<T: Send>(compile: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let compiling = std::thread::Builder::new()
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, compile)
            .expect("the compiler thread starts");
        compiling
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Runs `compile` on the current thread. WebAssembly has no threads, so the
/// linker gives the main stack `STACK_SIZE` instead.
#[cfg(target_family = "wasm")]
pub fn on_compiler_thread<T: Send>(compile: impl FnOnce() -> T + Send) -> T {
    compile()
}
