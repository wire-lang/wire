use std::path::{Path, PathBuf};

use crate::ast::SourceFile;
use crate::elab::{ElabError, TestSettings, has_module, lower_design, lower_test, test_modules};
use crate::ir::Design;
use crate::lexer::{LexError, Symbol, lex};
use crate::parser::{ParseError, parse_source_file};
use crate::resolve::{Program, ProgramFile, Resolver};
use crate::source::{SourceId, SourceMap, Span};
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

/// A test module, elaborated as the top module.
pub struct Test {
    /// Its path from the root package.
    pub name: Symbol,
    pub result: Result<(Design, TestSettings), CompileError>,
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
pub fn compile(source_id: SourceId, source: &str) -> Result<Design, CompileError> {
    compile_in(source_id, source, Path::new(""))
}

/// `compile` for a source in `directory`, which its paths are relative to.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compile_in(
    source_id: SourceId,
    source: &str,
    directory: &Path,
) -> Result<Design, CompileError> {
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
) -> Result<Design, CompileError> {
    on_compiler_thread(|| {
        let program = parse(sources)?;
        let resolver = Resolver::new(&program).map_err(ElabError::rendered)?;
        elaborate(&program, &resolver, top, name)
    })
}

/// Elaborates the top module of `program` that `top` names, if given,
/// under the name `name` gives, if given.
pub fn elaborate(
    program: &Program,
    resolver: &Resolver,
    top: Option<&TopRequest>,
    name: Option<&TopName>,
) -> Result<Design, CompileError> {
    if !has_module(program) {
        return Err(CompileError::NoModule);
    }
    Ok(lower_design(program, resolver, top, name)?)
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
) -> Result<Vec<Test>, CompileError> {
    let root = Source {
        package: Vec::new(),
        id: source_id,
        text: source,
        directory: directory.to_path_buf(),
        file: Symbol::from(""),
    };
    source_tests(&[root], filter)
}

/// Lexes and parses `sources`, then elaborates each test module whose
/// path contains `filter`: package by package, then in declaration order.
pub fn source_tests(sources: &[Source], filter: &str) -> Result<Vec<Test>, CompileError> {
    on_compiler_thread(|| {
        let program = parse(sources)?;
        let resolver = Resolver::new(&program).map_err(ElabError::rendered)?;
        Ok(elaborate_tests(&program, &resolver, filter))
    })
}

/// Elaborates each test module of `program` whose path contains `filter`.
pub fn elaborate_tests(program: &Program, resolver: &Resolver, filter: &str) -> Vec<Test> {
    test_modules(program, resolver)
        .into_iter()
        .filter(|(_, name)| name.as_str().contains(filter))
        .map(|(test, name)| Test {
            name,
            result: lower_test(program, resolver, test).map_err(CompileError::from),
        })
        .collect()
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
) -> Result<Design, CompileError> {
    compile_sources(&spool_sources(spool, sources), top, name)
}

/// The parsed files of `sources`, after an empty file for the root
/// package if `sources` has none, and then the standard library's files.
fn parse(sources: &[Source]) -> Result<Program, CompileError> {
    let files = sources
        .iter()
        .map(parse_file)
        .collect::<Result<Vec<_>, CompileError>>()?;
    Ok(program(files))
}

/// Lexes and parses `source`.
pub fn parse_file(source: &Source) -> Result<ProgramFile, CompileError> {
    let tokens = lex(source.id, source.text)?;
    let ast = parse_source_file(source.id, tokens)?;
    #[cfg(test)]
    if source.id.std_index().is_none() {
        crate::grammar::record(source.text);
    }
    Ok(ProgramFile {
        package: source.package.clone(),
        ast,
        directory: source.directory.clone(),
        file: source.file.clone(),
    })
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
