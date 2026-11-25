use crate::ast::ItemKind;
use crate::elab::{ElabError, lower_module};
use crate::ir::Module;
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

/// Lexes, parses and lowers the first module in `source`.
pub fn compile(source_id: SourceId, source: &str) -> Result<Module, CompileError> {
    let tokens = lex(source_id, source)?;
    let file = parse_source_file(source_id, tokens)?;
    let item = file
        .items
        .iter()
        .find_map(|item| match &item.kind {
            ItemKind::Module(module) => Some(module),
            _ => None,
        })
        .ok_or(CompileError::NoModule(source_id))?;

    Ok(lower_module(item)?)
}
