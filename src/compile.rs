use std::path::Path;

use crate::ast::ItemKind;
use crate::elab::{ElabError, lower_design};
use crate::ir::Design;
use crate::lexer::{LexError, lex};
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
    #[error("no module in file")]
    NoModule(SourceId),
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
    std::thread::scope(|scope| {
        let compiling = std::thread::Builder::new()
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, || compile_here(source_id, source, directory))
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
    if !file
        .items
        .iter()
        .any(|item| matches!(item.kind, ItemKind::Module(_)))
    {
        return Err(CompileError::NoModule(source_id));
    }
    Ok(lower_design(&file, directory)?)
}
