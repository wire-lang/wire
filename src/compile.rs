use std::path::Path;

use crate::ast::ItemKind;
use crate::elab::{ElabError, TestSettings, lower_design, lower_test, test_modules};
use crate::ir::Design;
use crate::lexer::{LexError, Symbol, lex};
use crate::parser::{ParseError, parse_source_file};
use crate::source::SourceId;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum CompileError {
    #[error(transparent)]
    Lex(#[from] LexError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error(transparent)]
    Elab(#[from] ElabError),
    #[error("no module in file that can be the top")]
    NoModule(SourceId),
}

/// A test module, elaborated as the top module.
pub struct Test {
    pub name: Symbol,
    pub result: Result<(Design, TestSettings), CompileError>,
}

/// The compiler thread's stack size, with room for `MAX_DEPTH` nested constants in debug builds.
const STACK_SIZE: usize = 64 << 20;

/// Lexes, parses and elaborates `source`'s top module and its instances.
/// Paths in `source` are relative to the working directory.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compile(source_id: SourceId, source: &str) -> Result<Design, CompileError> {
    compile_in(source_id, source, Path::new(""))
}

/// `compile` for a source in `directory`, which its paths are relative to.
pub fn compile_in(
    source_id: SourceId,
    source: &str,
    directory: &Path,
) -> Result<Design, CompileError> {
    on_compiler_thread(|| compile_here(source_id, source, directory))
}

/// Lexes and parses `source`, then elaborates each test module whose name
/// contains `filter`, in declaration order. Paths in `source` are relative
/// to `directory`.
pub fn compile_tests(
    source_id: SourceId,
    source: &str,
    directory: &Path,
    filter: &str,
) -> Result<Vec<Test>, CompileError> {
    on_compiler_thread(|| {
        let tokens = lex(source_id, source)?;
        let file = parse_source_file(source_id, tokens)?;
        let tests = test_modules(&file)
            .into_iter()
            .map(|module| &module.signature.name.value)
            .filter(|name| name.as_str().contains(filter))
            .map(|name| Test {
                name: name.clone(),
                result: lower_test(&file, directory, name).map_err(CompileError::from),
            })
            .collect();
        Ok(tests)
    })
}

/// Runs `compile` on a thread with a large stack.
fn on_compiler_thread<T: Send>(compile: impl FnOnce() -> T + Send) -> T {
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

fn compile_here(
    source_id: SourceId,
    source: &str,
    directory: &Path,
) -> Result<Design, CompileError> {
    let tokens = lex(source_id, source)?;
    let file = parse_source_file(source_id, tokens)?;
    let modules = file
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::Module(_)))
        .count();
    if modules == test_modules(&file).len() {
        return Err(CompileError::NoModule(source_id));
    }
    Ok(lower_design(&file, directory)?)
}
