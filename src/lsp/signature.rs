//! Signature help: the callee of the arguments around the cursor, found
//! from the tokens before it, and the parameter the cursor's argument fills.

use crate::lexer::{Symbol, Token, lex};
use crate::source::SourceId;

use super::analysis::Model;
use super::completion::{self, written};
use super::index::Kind;
use super::text::Edit;

/// A signature to show: its label, documentation and parameters, each
/// by its byte range in the label and with its documentation.
#[derive(Debug, PartialEq, Eq)]
pub struct Help {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<(usize, usize, Option<String>)>,
    /// The parameter the argument at the cursor fills, if it fills one.
    pub active: Option<usize>,
}

/// A bracket open before the cursor.
enum Open {
    /// `(`: a call of `callee` if a path comes right before it.
    Call {
        callee: Option<Vec<Symbol>>,
        /// Its offset in the document's text.
        at: usize,
        /// The commas of its list so far.
        commas: usize,
        /// The current argument's first tokens: its name, and whether `:` follows it.
        first: Option<Symbol>,
        named: bool,
        tokens: usize,
    },
    Bracket,
    Brace,
    /// The `<` of generic arguments after `::`, and the path before it.
    Angle(Option<Vec<Symbol>>),
}

/// The signature of the call whose arguments are around `cursor` in
/// `text`, a document's current text. `analyzed` is the text the model was
/// analyzed from.
pub fn help(
    model: &Model,
    source: SourceId,
    analyzed: &str,
    text: &str,
    cursor: usize,
) -> Option<Help> {
    let cursor = cursor.min(text.len());
    if completion::in_comment_or_string(text, cursor) {
        return None;
    }
    let (from, analyzed_from) = completion::item_start(model, source, analyzed, text, cursor);
    let offset = analyzed_from as u32
        + Edit::new(&analyzed[analyzed_from..], &text[from..]).to_old((cursor - from) as u32);
    let tokens = lex(source, &text[from..cursor]).ok()?;

    let mut stack: Vec<Open> = Vec::new();
    // The path that ends at the previous token, if one does.
    let mut path: Option<Vec<Symbol>> = None;
    let mut previous: Option<Token> = None;
    for token in tokens {
        let ended = path.take();
        if let Some(Open::Call {
            first,
            named,
            tokens,
            ..
        }) = stack.last_mut()
        {
            match (*tokens, &token.value) {
                (0, Token::Ident(name)) => *first = Some(name.clone()),
                (1, Token::Colon) => *named = first.is_some(),
                _ => {}
            }
            *tokens += 1;
        }
        match &token.value {
            Token::Ident(name) => {
                path = match (&previous, ended) {
                    (Some(Token::DoubleColon), Some(mut segments)) => {
                        segments.push(name.clone());
                        Some(segments)
                    }
                    (Some(Token::DoubleColon | Token::Dot), None) => None,
                    (Some(keyword), _) if declares(keyword) => None,
                    _ => Some(vec![name.clone()]),
                };
            }
            Token::DoubleColon => path = ended,
            Token::Less if matches!(previous, Some(Token::DoubleColon)) => {
                stack.push(Open::Angle(ended));
            }
            // A type's own arguments inside generic arguments: `u<8>` in `F::<u<8>, 4>`.
            Token::Less if matches!(stack.last(), Some(Open::Angle(_))) => {
                stack.push(Open::Angle(None));
            }
            Token::Greater if matches!(stack.last(), Some(Open::Angle(_))) => {
                if let Some(Open::Angle(before)) = stack.pop() {
                    path = before;
                }
            }
            Token::LeftParen => stack.push(Open::Call {
                callee: ended,
                at: from + token.span.start as usize,
                commas: 0,
                first: None,
                named: false,
                tokens: 0,
            }),
            Token::LeftBracket => stack.push(Open::Bracket),
            Token::LeftBrace => stack.push(Open::Brace),
            Token::RightParen | Token::RightBracket | Token::RightBrace => {
                stack.pop();
            }
            Token::Comma => {
                if let Some(Open::Call {
                    commas,
                    first,
                    named,
                    tokens,
                    ..
                }) = stack.last_mut()
                {
                    *commas += 1;
                    *first = None;
                    *named = false;
                    *tokens = 0;
                }
            }
            Token::Eof => break,
            _ => {}
        }
        previous = Some(token.value);
    }

    let (callee, at, commas, current) = stack.iter().rev().find_map(|open| match open {
        Open::Brace | Open::Angle(_) => Some(None),
        Open::Call {
            callee: Some(callee),
            at,
            commas,
            first,
            named,
            ..
        } => Some(Some((
            callee,
            *at,
            *commas,
            first.clone().filter(|_| *named),
        ))),
        Open::Call { .. } | Open::Bracket => None,
    })??;

    let path: Vec<String> = callee.iter().map(ToString::to_string).collect();
    let declaration = completion::resolve_at(model, source, offset, text, &path)?;
    let item = model.index.declarations.get(&declaration)?;
    if !matches!(
        item.kind,
        Kind::Module | Kind::ExternModule | Kind::Function | Kind::Pipeline
    ) {
        return None;
    }
    let signature = model.index.signatures.get(&declaration)?;
    let names: Vec<Option<&Symbol>> = signature
        .parameters
        .iter()
        .map(|(parameter, _, _)| {
            model
                .index
                .declarations
                .get(parameter)
                .map(|found| &found.name)
        })
        .collect();

    let others = written(text, at, ':', cursor);
    let active = match current {
        Some(name) => names.iter().position(|found| *found == Some(&name)),
        None if !others.is_empty() => names
            .iter()
            .position(|found| found.is_some_and(|name| !others.contains(name.as_str()))),
        None => (commas < names.len()).then_some(commas),
    };
    let parameters = signature
        .parameters
        .iter()
        .map(|&(parameter, start, end)| {
            let docs = model
                .index
                .declarations
                .get(&parameter)
                .and_then(|found| found.docs.as_deref())
                .map(str::to_owned);
            (start, end, docs)
        })
        .collect();
    Some(Help {
        label: signature.label.clone(),
        documentation: item.docs.as_deref().map(str::to_owned),
        parameters,
        active,
    })
}

/// Whether `token` is a keyword whose next name is being declared.
fn declares(token: &Token) -> bool {
    matches!(
        token,
        Token::Module
            | Token::Fn
            | Token::Pipeline
            | Token::Struct
            | Token::Enum
            | Token::Interface
            | Token::Domain
            | Token::Type
            | Token::Const
            | Token::Let
            | Token::Reg
            | Token::Mem
    )
}
