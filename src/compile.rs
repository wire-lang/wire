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

/// Lexes, parses and elaborates `source`'s top module and its instances.
pub fn compile(source_id: SourceId, source: &str) -> Result<Design, CompileError> {
    let tokens = lex(source_id, source)?;
    let file = parse_source_file(source_id, tokens)?;
    if !file
        .items
        .iter()
        .any(|item| matches!(item.kind, ItemKind::Module(_)))
    {
        return Err(CompileError::NoModule(source_id));
    }
    Ok(lower_design(&file)?)
}
