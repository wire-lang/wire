use logos::{Lexer as LogosLexer, Logos};
use num_bigint::BigUint;

use crate::source::{SourceId, Span, Spanned};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol(Box<str>);

impl Symbol {
    pub fn new(value: impl Into<Box<str>>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Symbol {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl From<&str> for Symbol {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Radix {
    Binary,
    Octal,
    Decimal,
    Hex,
}

impl Radix {
    pub const fn value(self) -> u32 {
        match self {
            Self::Binary => 2,
            Self::Octal => 8,
            Self::Decimal => 10,
            Self::Hex => 16,
        }
    }

    /// Bits per digit for the power-of-two radixes.
    pub const fn bits_per_digit(self) -> Option<u32> {
        match self {
            Self::Binary => Some(1),
            Self::Octal => Some(3),
            Self::Hex => Some(4),
            Self::Decimal => None,
        }
    }

    const fn prefix_len(self) -> usize {
        match self {
            Self::Decimal => 0,
            _ => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IntLiteral {
    pub value: BigUint,
    pub radix: Radix,
    pub digits: u32,
}

impl IntLiteral {
    pub fn written_width(&self) -> Option<u32> {
        self.radix.bits_per_digit().map(|bits| bits * self.digits)
    }
}

/// `0b10??_01??`, `0o7?`, `0x?F`: each `?` digit is don't-care.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BitPattern {
    /// Required bit values. Don't-care positions are 0.
    pub value: BigUint,
    /// 1 where the bit must match.
    pub mask: BigUint,
    pub width: u32,
}

/// Contextual keywords (`in`, `out`, `inout`, `clock`, `reset`, `sync`,
/// `async`, `high`, `low`) lex as [`Token::Ident`].
///
/// `>` is never glued to a following `>` or `=`, so `Stream<u<8>>` closes
/// two type-argument lists. The parser forms `>>` and `>=` from two tokens
/// that touch. See [`glued`].
#[derive(Logos, Debug, Clone, PartialEq, Eq, strum::EnumDiscriminants)]
#[strum_discriminants(name(TokenKind), derive(Hash))]
#[logos(error = LexErrorKind)]
#[logos(skip r"[ \t\r\n\x0B\x0C]+")]
pub enum Token {
    #[regex(r"[A-Za-z_][A-Za-z0-9_]*", |lexer| Symbol::from(lexer.slice()))]
    Ident(Symbol),

    #[regex(r"[0-9][0-9_]*", |lexer| lex_int(lexer, Radix::Decimal))]
    #[regex(r"0[bB][01_]+", |lexer| lex_int(lexer, Radix::Binary))]
    #[regex(r"0[oO][0-7_]+", |lexer| lex_int(lexer, Radix::Octal))]
    #[regex(r"0[xX][0-9A-Fa-f_]+", |lexer| lex_int(lexer, Radix::Hex))]
    Int(IntLiteral),

    #[regex(r"0[bB][01_]*\?[01_?]*", |lexer| lex_bit_pattern(lexer, Radix::Binary))]
    #[regex(r"0[oO][0-7_]*\?[0-7_?]*", |lexer| lex_bit_pattern(lexer, Radix::Octal))]
    #[regex(r"0[xX][0-9A-Fa-f_]*\?[0-9A-Fa-f_?]*", |lexer| lex_bit_pattern(lexer, Radix::Hex))]
    BitPattern(BitPattern),

    #[token("\"", lex_string)]
    String(Box<str>),

    /// `/// text`: the text after `///`, without one leading space. `////`
    /// starts a line comment, which the longer skip pattern matches.
    #[regex(
        r"///([^/\r\n][^\r\n]*)?",
        lex_doc_comment,
        priority = 10,
        allow_greedy = true
    )]
    DocComment(Box<str>),

    /// `// text`, or `////` and longer runs of slashes. [`lex`] drops it.
    #[regex(r"//[^\r\n]*", allow_greedy = true)]
    LineComment,

    /// `/* text */`, nested. [`lex`] drops it.
    #[token("/*", lex_block_comment)]
    BlockComment,

    #[token("use")]
    Use,
    #[token("pub")]
    Pub,
    #[token("const")]
    Const,
    #[token("type")]
    Type,
    #[token("domain")]
    Domain,
    #[token("struct")]
    Struct,
    #[token("enum")]
    Enum,
    #[token("interface")]
    Interface,
    #[token("module")]
    Module,
    #[token("extern")]
    Extern,
    #[token("pipeline")]
    Pipeline,
    #[token("latency")]
    Latency,
    #[token("fn")]
    Fn,
    #[token("let")]
    Let,
    #[token("reg")]
    Reg,
    #[token("mem")]
    Mem,
    #[token("comb")]
    Comb,
    #[token("stage")]
    Stage,
    #[token("flip")]
    Flip,
    #[token("if")]
    If,
    #[token("else")]
    Else,
    #[token("match")]
    Match,
    #[token("for")]
    For,
    #[token("return")]
    Return,
    #[token("as")]
    As,
    #[token("assert")]
    Assert,
    #[token("assume")]
    Assume,
    #[token("cover")]
    Cover,
    #[token("true")]
    True,
    #[token("false")]
    False,
    #[token("dontcare")]
    Dontcare,
    #[token("_", priority = 3)]
    Underscore,

    #[token("+")]
    Plus,
    #[token("+%")]
    PlusPercent,
    #[token("++")]
    PlusPlus,
    #[token("-")]
    Minus,
    #[token("-%")]
    MinusPercent,
    #[token("*")]
    Star,
    #[token("*%")]
    StarPercent,
    #[token("/")]
    Slash,
    #[token("%")]
    Percent,
    #[token("&")]
    Ampersand,
    #[token("&&")]
    AmpersandAmpersand,
    #[token("|")]
    Pipe,
    #[token("||")]
    PipePipe,
    #[token("^")]
    Caret,
    #[token("!")]
    Bang,
    #[token("!=")]
    BangEqual,
    #[token("<")]
    Less,
    #[token("<=")]
    LessEqual,
    #[token("<<")]
    ShiftLeft,
    #[token("<>")]
    Connect,
    #[token(">")]
    Greater,
    #[token("=")]
    Equal,
    #[token("==")]
    EqualEqual,
    #[token("=>")]
    FatArrow,
    #[token("->")]
    Arrow,
    #[token("..")]
    DotDot,
    #[token("..=")]
    DotDotEqual,
    #[token(".")]
    Dot,
    #[token("@")]
    At,
    #[token("#")]
    Hash,

    #[token("(")]
    LeftParen,
    #[token(")")]
    RightParen,
    #[token("{")]
    LeftBrace,
    #[token("}")]
    RightBrace,
    #[token("[")]
    LeftBracket,
    #[token("]")]
    RightBracket,
    #[token("::")]
    DoubleColon,
    #[token(":")]
    Colon,
    #[token(";")]
    Semicolon,
    #[token(",")]
    Comma,

    Eof,
}

impl TokenKind {
    pub fn describe(self) -> &'static str {
        match self {
            TokenKind::Ident => "identifier",
            TokenKind::Int => "integer",
            TokenKind::BitPattern => "bit pattern",
            TokenKind::DocComment => "doc comment",
            TokenKind::LineComment | TokenKind::BlockComment => "comment",
            TokenKind::String => "string",
            TokenKind::Use => "`use`",
            TokenKind::Pub => "`pub`",
            TokenKind::Const => "`const`",
            TokenKind::Type => "`type`",
            TokenKind::Domain => "`domain`",
            TokenKind::Struct => "`struct`",
            TokenKind::Enum => "`enum`",
            TokenKind::Interface => "`interface`",
            TokenKind::Module => "`module`",
            TokenKind::Extern => "`extern`",
            TokenKind::Pipeline => "`pipeline`",
            TokenKind::Latency => "`latency`",
            TokenKind::Fn => "`fn`",
            TokenKind::Let => "`let`",
            TokenKind::Reg => "`reg`",
            TokenKind::Mem => "`mem`",
            TokenKind::Comb => "`comb`",
            TokenKind::Stage => "`stage`",
            TokenKind::Flip => "`flip`",
            TokenKind::If => "`if`",
            TokenKind::Else => "`else`",
            TokenKind::Match => "`match`",
            TokenKind::For => "`for`",
            TokenKind::Return => "`return`",
            TokenKind::As => "`as`",
            TokenKind::Assert => "`assert`",
            TokenKind::Assume => "`assume`",
            TokenKind::Cover => "`cover`",
            TokenKind::True => "`true`",
            TokenKind::False => "`false`",
            TokenKind::Dontcare => "`dontcare`",
            TokenKind::Underscore => "`_`",
            TokenKind::Plus => "`+`",
            TokenKind::PlusPercent => "`+%`",
            TokenKind::PlusPlus => "`++`",
            TokenKind::Minus => "`-`",
            TokenKind::MinusPercent => "`-%`",
            TokenKind::Star => "`*`",
            TokenKind::StarPercent => "`*%`",
            TokenKind::Slash => "`/`",
            TokenKind::Percent => "`%`",
            TokenKind::Ampersand => "`&`",
            TokenKind::AmpersandAmpersand => "`&&`",
            TokenKind::Pipe => "`|`",
            TokenKind::PipePipe => "`||`",
            TokenKind::Caret => "`^`",
            TokenKind::Bang => "`!`",
            TokenKind::BangEqual => "`!=`",
            TokenKind::Less => "`<`",
            TokenKind::LessEqual => "`<=`",
            TokenKind::ShiftLeft => "`<<`",
            TokenKind::Connect => "`<>`",
            TokenKind::Greater => "`>`",
            TokenKind::Equal => "`=`",
            TokenKind::EqualEqual => "`==`",
            TokenKind::FatArrow => "`=>`",
            TokenKind::Arrow => "`->`",
            TokenKind::DotDot => "`..`",
            TokenKind::DotDotEqual => "`..=`",
            TokenKind::Dot => "`.`",
            TokenKind::At => "`@`",
            TokenKind::Hash => "`#`",
            TokenKind::LeftParen => "`(`",
            TokenKind::RightParen => "`)`",
            TokenKind::LeftBrace => "`{`",
            TokenKind::RightBrace => "`}`",
            TokenKind::LeftBracket => "`[`",
            TokenKind::RightBracket => "`]`",
            TokenKind::DoubleColon => "`::`",
            TokenKind::Colon => "`:`",
            TokenKind::Semicolon => "`;`",
            TokenKind::Comma => "`,`",
            TokenKind::Eof => "end of file",
        }
    }
}

impl std::fmt::Display for TokenKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Ident => "an identifier",
            Self::Int => "an integer",
            Self::BitPattern => "a bit pattern",
            Self::String => "a string",
            Self::DocComment => "a doc comment",
            Self::LineComment | Self::BlockComment => "a comment",
            Self::Use => "`use`",
            Self::Pub => "`pub`",
            Self::Const => "`const`",
            Self::Type => "`type`",
            Self::Domain => "`domain`",
            Self::Struct => "`struct`",
            Self::Enum => "`enum`",
            Self::Interface => "`interface`",
            Self::Module => "`module`",
            Self::Extern => "`extern`",
            Self::Pipeline => "`pipeline`",
            Self::Latency => "`latency`",
            Self::Fn => "`fn`",
            Self::Let => "`let`",
            Self::Reg => "`reg`",
            Self::Mem => "`mem`",
            Self::Comb => "`comb`",
            Self::Stage => "`stage`",
            Self::Flip => "`flip`",
            Self::If => "`if`",
            Self::Else => "`else`",
            Self::Match => "`match`",
            Self::For => "`for`",
            Self::Return => "`return`",
            Self::As => "`as`",
            Self::Assert => "`assert`",
            Self::Assume => "`assume`",
            Self::Cover => "`cover`",
            Self::True => "`true`",
            Self::False => "`false`",
            Self::Dontcare => "`dontcare`",
            Self::Underscore => "`_`",
            Self::Plus => "`+`",
            Self::PlusPercent => "`+%`",
            Self::PlusPlus => "`++`",
            Self::Minus => "`-`",
            Self::MinusPercent => "`-%`",
            Self::Star => "`*`",
            Self::StarPercent => "`*%`",
            Self::Slash => "`/`",
            Self::Percent => "`%`",
            Self::Ampersand => "`&`",
            Self::AmpersandAmpersand => "`&&`",
            Self::Pipe => "`|`",
            Self::PipePipe => "`||`",
            Self::Caret => "`^`",
            Self::Bang => "`!`",
            Self::BangEqual => "`!=`",
            Self::Less => "`<`",
            Self::LessEqual => "`<=`",
            Self::ShiftLeft => "`<<`",
            Self::Connect => "`<>`",
            Self::Greater => "`>`",
            Self::Equal => "`=`",
            Self::EqualEqual => "`==`",
            Self::FatArrow => "`=>`",
            Self::Arrow => "`->`",
            Self::DotDot => "`..`",
            Self::DotDotEqual => "`..=`",
            Self::Dot => "`.`",
            Self::At => "`@`",
            Self::Hash => "`#`",
            Self::LeftParen => "`(`",
            Self::RightParen => "`)`",
            Self::LeftBrace => "`{`",
            Self::RightBrace => "`}`",
            Self::LeftBracket => "`[`",
            Self::RightBracket => "`]`",
            Self::DoubleColon => "`::`",
            Self::Colon => "`:`",
            Self::Semicolon => "`;`",
            Self::Comma => "`,`",
            Self::Eof => "end of file",
        })
    }
}

#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("{kind}")]
pub struct LexError {
    pub kind: LexErrorKind,
    pub span: Span,
}

#[derive(Debug, thiserror::Error, Default, Clone, Copy, PartialEq, Eq, strum::IntoStaticStr)]
pub enum LexErrorKind {
    #[default]
    #[error("unexpected character")]
    UnexpectedCharacter,
    #[error("invalid number")]
    InvalidNumber,
    #[error("invalid escape sequence")]
    InvalidEscapeSequence,
    #[error("unterminated string")]
    UnterminatedString,
    #[error("unterminated block comment")]
    UnterminatedBlockComment,
    #[error("source exceeds 4 GiB")]
    SourceTooLarge,
}

pub type LexResult<T> = Result<T, LexError>;

/// The tokens of `source`, without line and block comments.
pub fn lex(source_id: SourceId, source: &str) -> LexResult<Vec<Spanned<Token>>> {
    let mut tokens = lex_with_comments(source_id, source)?;
    tokens.retain(|token| !matches!(token.value, Token::LineComment | Token::BlockComment));
    Ok(tokens)
}

/// The tokens of `source`, line and block comments included.
pub fn lex_with_comments(source_id: SourceId, source: &str) -> LexResult<Vec<Spanned<Token>>> {
    let source_len = u32::try_from(source.len()).map_err(|_| LexError {
        kind: LexErrorKind::SourceTooLarge,
        span: Span::new(source_id, 0, 0),
    })?;

    let mut tokens = Vec::new();
    for (result, range) in Token::lexer(source).spanned() {
        let span = Span::new(source_id, range.start as u32, range.end as u32);
        match result {
            Ok(token) => tokens.push(Spanned { value: token, span }),
            Err(kind) => return Err(LexError { kind, span }),
        }
    }

    tokens.push(Spanned {
        value: Token::Eof,
        span: Span::new(source_id, source_len, source_len),
    });
    Ok(tokens)
}

fn lex_doc_comment(lexer: &mut LogosLexer<'_, Token>) -> Box<str> {
    let text = &lexer.slice()[3..];
    text.strip_prefix(' ').unwrap_or(text).into()
}

/// True when `right` starts exactly where `left` ends. `>` `>` glued is a
/// shift, `>` `=` glued is `>=`.
pub fn glued(left: &Spanned<Token>, right: &Spanned<Token>) -> bool {
    left.span.source == right.span.source && left.span.end == right.span.start
}

fn lex_int(lexer: &mut LogosLexer<'_, Token>, radix: Radix) -> Result<IntLiteral, LexErrorKind> {
    reject_trailing_word(lexer)?;

    let digits: Vec<u8> = lexer.slice()[radix.prefix_len()..]
        .bytes()
        .filter(|byte| *byte != b'_')
        .collect();

    if digits.is_empty() {
        return Err(LexErrorKind::InvalidNumber);
    }

    let value = BigUint::parse_bytes(&digits, radix.value()).ok_or(LexErrorKind::InvalidNumber)?;

    Ok(IntLiteral {
        value,
        radix,
        digits: digits.len() as u32,
    })
}

fn lex_bit_pattern(
    lexer: &mut LogosLexer<'_, Token>,
    radix: Radix,
) -> Result<BitPattern, LexErrorKind> {
    reject_trailing_word(lexer)?;

    let bits = radix
        .bits_per_digit()
        .expect("bit patterns are binary, octal or hex");
    let digit_mask = (1_u32 << bits) - 1;
    let mut value = BigUint::default();
    let mut mask = BigUint::default();
    let mut width = 0_u32;

    for byte in lexer.slice()[radix.prefix_len()..].bytes() {
        let (digit, care) = match byte {
            b'_' => continue,
            b'?' => (0, 0),
            byte => (
                char::from(byte)
                    .to_digit(16)
                    .ok_or(LexErrorKind::InvalidNumber)?,
                digit_mask,
            ),
        };

        value = (value << bits) | BigUint::from(digit);
        mask = (mask << bits) | BigUint::from(care);
        width = width.checked_add(bits).ok_or(LexErrorKind::InvalidNumber)?;
    }

    Ok(BitPattern { value, mask, width })
}

/// `0b102`, `12abc`, `0x`: swallow the rest of the word so the whole thing
/// is reported as one invalid number.
fn reject_trailing_word(lexer: &mut LogosLexer<'_, Token>) -> Result<(), LexErrorKind> {
    let trailing = lexer
        .remainder()
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'?'))
        .count();

    if trailing == 0 {
        return Ok(());
    }

    lexer.bump(trailing);
    Err(LexErrorKind::InvalidNumber)
}

fn lex_string(lexer: &mut LogosLexer<'_, Token>) -> Result<Box<str>, LexErrorKind> {
    let remainder = lexer.remainder();
    let mut value = String::new();
    let mut error = None;
    let mut position = 0;

    while let Some(character) = remainder[position..].chars().next() {
        match character {
            '"' => {
                lexer.bump(position + 1);
                return match error {
                    Some(error) => Err(error),
                    None => Ok(value.into_boxed_str()),
                };
            }
            '\r' | '\n' => {
                lexer.bump(position);
                return Err(LexErrorKind::UnterminatedString);
            }
            '\\' => {
                let (consumed, decoded) = decode_escape(&remainder[position + 1..]);
                match decoded {
                    Some(decoded) => value.push(decoded),
                    None => {
                        error.get_or_insert(LexErrorKind::InvalidEscapeSequence);
                    }
                }
                position += 1 + consumed;
            }
            character => {
                value.push(character);
                position += character.len_utf8();
            }
        }
    }

    lexer.bump(remainder.len());
    Err(LexErrorKind::UnterminatedString)
}

/// Decodes the escape after a `\`. Returns the bytes consumed and the
/// character, or `None` if the escape is invalid. Never consumes the
/// closing quote or a newline.
fn decode_escape(source: &str) -> (usize, Option<char>) {
    let Some(escape) = source.chars().next() else {
        return (0, None);
    };

    let decoded = match escape {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '0' => '\0',
        '\\' | '"' | '\'' => escape,
        'x' => {
            let hex = source[1..]
                .bytes()
                .take(2)
                .take_while(u8::is_ascii_hexdigit)
                .count();

            if hex == 2 {
                let value = u8::from_str_radix(&source[1..3], 16).unwrap();
                if value <= 0x7F {
                    return (3, Some(char::from(value)));
                }
            }

            return (1 + hex, None);
        }
        'u' => return decode_unicode_escape(source),
        '\r' | '\n' => return (0, None),
        other => return (other.len_utf8(), None),
    };

    (1, Some(decoded))
}

/// `u{...}` with 1 to 6 hex digits naming a Unicode scalar value.
fn decode_unicode_escape(source: &str) -> (usize, Option<char>) {
    let Some(body) = source[1..].strip_prefix('{') else {
        return (1, None);
    };

    let Some(end) = body.find(['}', '"', '\r', '\n']) else {
        return (source.len(), None);
    };

    if !body[end..].starts_with('}') {
        return (2 + end, None);
    }

    let digits = &body[..end];
    let decoded = (!digits.is_empty()
        && digits.len() <= 6
        && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then(|| u32::from_str_radix(digits, 16).ok())
    .flatten()
    .and_then(char::from_u32);

    (2 + end + 1, decoded)
}

fn lex_block_comment(lexer: &mut LogosLexer<'_, Token>) -> Result<(), LexErrorKind> {
    let bytes = lexer.remainder().as_bytes();
    let mut depth = 1_usize;
    let mut index = 0;

    while index < bytes.len() {
        match (bytes[index], bytes.get(index + 1)) {
            (b'/', Some(b'*')) => {
                depth += 1;
                index += 2;
            }
            (b'*', Some(b'/')) => {
                depth -= 1;
                index += 2;

                if depth == 0 {
                    lexer.bump(index);
                    return Ok(());
                }
            }
            _ => index += 1,
        }
    }

    lexer.bump(bytes.len());
    Err(LexErrorKind::UnterminatedBlockComment)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE_ID: SourceId = SourceId::new(7);

    fn tokens(source: &str) -> Vec<Token> {
        lex(SOURCE_ID, source)
            .expect("source should lex")
            .into_iter()
            .map(|token| token.value)
            .collect()
    }

    fn ident(name: &str) -> Token {
        Token::Ident(Symbol::from(name))
    }

    fn int(value: u64, radix: Radix, digits: u32) -> Token {
        Token::Int(IntLiteral {
            value: BigUint::from(value),
            radix,
            digits,
        })
    }

    fn dec(value: u64) -> Token {
        int(value, Radix::Decimal, value.to_string().len() as u32)
    }

    fn span(start: u32, end: u32) -> Span {
        Span {
            source: SOURCE_ID,
            start,
            end,
        }
    }

    fn error(source: &str) -> LexError {
        lex(SOURCE_ID, source).expect_err("source should fail to lex")
    }

    #[test]
    fn lexes_a_counter_module() {
        assert_eq!(
            tokens(
                "module Counter(en: in bool) -> (count: out u<8>) @Sys \
                 { reg c: u<8> = 0; c.next = c +% 1; count = c; }"
            ),
            vec![
                Token::Module,
                ident("Counter"),
                Token::LeftParen,
                ident("en"),
                Token::Colon,
                ident("in"),
                ident("bool"),
                Token::RightParen,
                Token::Arrow,
                Token::LeftParen,
                ident("count"),
                Token::Colon,
                ident("out"),
                ident("u"),
                Token::Less,
                dec(8),
                Token::Greater,
                Token::RightParen,
                Token::At,
                ident("Sys"),
                Token::LeftBrace,
                Token::Reg,
                ident("c"),
                Token::Colon,
                ident("u"),
                Token::Less,
                dec(8),
                Token::Greater,
                Token::Equal,
                dec(0),
                Token::Semicolon,
                ident("c"),
                Token::Dot,
                ident("next"),
                Token::Equal,
                ident("c"),
                Token::PlusPercent,
                dec(1),
                Token::Semicolon,
                ident("count"),
                Token::Equal,
                ident("c"),
                Token::Semicolon,
                Token::RightBrace,
                Token::Eof,
            ]
        );
    }

    #[test]
    fn keeps_keyword_prefixes_as_identifiers() {
        assert_eq!(
            tokens("modules regular stage2 if_ _ _x"),
            vec![
                ident("modules"),
                ident("regular"),
                ident("stage2"),
                ident("if_"),
                Token::Underscore,
                ident("_x"),
                Token::Eof,
            ]
        );
    }

    #[test]
    fn contextual_keywords_are_identifiers() {
        let words = [
            "in", "out", "inout", "sync", "async", "high", "low", "clock", "reset",
        ];
        let mut expected: Vec<Token> = words.iter().map(|word| ident(word)).collect();
        expected.push(Token::Eof);

        assert_eq!(tokens(&words.join(" ")), expected);
    }

    #[test]
    fn lexes_integers_in_every_radix() {
        assert_eq!(
            tokens("0 1_000 0xff 0o17 0b0000 0x00_ff"),
            vec![
                int(0, Radix::Decimal, 1),
                int(1000, Radix::Decimal, 4),
                int(255, Radix::Hex, 2),
                int(15, Radix::Octal, 2),
                int(0, Radix::Binary, 4),
                int(255, Radix::Hex, 4),
                Token::Eof,
            ]
        );
    }

    #[test]
    fn integers_are_arbitrary_precision() {
        assert_eq!(
            tokens("0x1_0000_0000_0000_0000_0000_0000_0000_0000"),
            vec![
                Token::Int(IntLiteral {
                    value: BigUint::from(1_u8) << 128_u32,
                    radix: Radix::Hex,
                    digits: 33
                }),
                Token::Eof,
            ]
        );
    }

    #[test]
    fn lexes_bit_patterns() {
        let patterns: Vec<BitPattern> = tokens("0b10?1 0x?F 0o7?")
            .into_iter()
            .filter_map(|token| match token {
                Token::BitPattern(pattern) => Some(pattern),
                _ => None,
            })
            .collect();

        let pattern = |value: u32, mask: u32, width| BitPattern {
            value: BigUint::from(value),
            mask: BigUint::from(mask),
            width,
        };

        assert_eq!(
            patterns,
            vec![
                pattern(0b1001, 0b1101, 4),
                pattern(0x0F, 0x0F, 8),
                pattern(0o70, 0o70, 6),
            ]
        );
    }

    #[test]
    fn reports_malformed_numbers_as_one_error() {
        for (source, end) in [
            ("0b102", 5),
            ("12abc", 5),
            ("0x", 2),
            ("0x_", 3),
            ("0b1?2z", 6),
        ] {
            assert_eq!(
                error(source),
                LexError {
                    kind: LexErrorKind::InvalidNumber,
                    span: span(0, end),
                },
                "{source}"
            );
        }
    }

    #[test]
    fn ranges_after_integers() {
        assert_eq!(
            tokens("0..4 0..=N"),
            vec![
                dec(0),
                Token::DotDot,
                dec(4),
                dec(0),
                Token::DotDotEqual,
                ident("N"),
                Token::Eof,
            ]
        );
    }

    #[test]
    fn never_glues_greater_than() {
        assert_eq!(
            tokens("Stream<u<8>> a >> b a >= b"),
            vec![
                ident("Stream"),
                Token::Less,
                ident("u"),
                Token::Less,
                dec(8),
                Token::Greater,
                Token::Greater,
                ident("a"),
                Token::Greater,
                Token::Greater,
                ident("b"),
                ident("a"),
                Token::Greater,
                Token::Equal,
                ident("b"),
                Token::Eof,
            ]
        );

        let spanned = lex(SOURCE_ID, "a >> b > > c").unwrap();
        assert!(glued(&spanned[1], &spanned[2]));
        assert!(!glued(&spanned[4], &spanned[5]));
    }

    #[test]
    fn lexes_operators_and_punctuation() {
        assert_eq!(
            tokens(
                "+ +% ++ - -% * *% / % & && | || ^ ! != < <= << <> > = == => -> \
                 .. ..= . @ # : :: ; , ( ) [ ] { }"
            ),
            vec![
                Token::Plus,
                Token::PlusPercent,
                Token::PlusPlus,
                Token::Minus,
                Token::MinusPercent,
                Token::Star,
                Token::StarPercent,
                Token::Slash,
                Token::Percent,
                Token::Ampersand,
                Token::AmpersandAmpersand,
                Token::Pipe,
                Token::PipePipe,
                Token::Caret,
                Token::Bang,
                Token::BangEqual,
                Token::Less,
                Token::LessEqual,
                Token::ShiftLeft,
                Token::Connect,
                Token::Greater,
                Token::Equal,
                Token::EqualEqual,
                Token::FatArrow,
                Token::Arrow,
                Token::DotDot,
                Token::DotDotEqual,
                Token::Dot,
                Token::At,
                Token::Hash,
                Token::Colon,
                Token::DoubleColon,
                Token::Semicolon,
                Token::Comma,
                Token::LeftParen,
                Token::RightParen,
                Token::LeftBracket,
                Token::RightBracket,
                Token::LeftBrace,
                Token::RightBrace,
                Token::Eof,
            ]
        );
    }

    #[test]
    fn decodes_strings() {
        assert_eq!(
            tokens(r#""a\n\"b\" \x41 \u{2603}""#),
            vec![Token::String(Box::from("a\n\"b\" A ☃")), Token::Eof]
        );
    }

    #[test]
    fn reports_a_bad_string_as_one_error() {
        assert_eq!(
            error(r#""bad\q" x"#),
            LexError {
                kind: LexErrorKind::InvalidEscapeSequence,
                span: span(0, 7),
            }
        );

        assert_eq!(error(r#""\x80""#).kind, LexErrorKind::InvalidEscapeSequence);
        assert_eq!(
            error(r#""\u{D800}""#).kind,
            LexErrorKind::InvalidEscapeSequence
        );

        let unterminated_unicode = error(r#""\u{12" x"#);
        assert_eq!(
            unterminated_unicode.kind,
            LexErrorKind::InvalidEscapeSequence
        );
        assert_eq!(unterminated_unicode.span, span(0, 7));
    }

    #[test]
    fn reports_unterminated_strings() {
        assert_eq!(
            error("\"abc"),
            LexError {
                kind: LexErrorKind::UnterminatedString,
                span: span(0, 4),
            }
        );

        assert_eq!(
            error("\"ab\ncd\""),
            LexError {
                kind: LexErrorKind::UnterminatedString,
                span: span(0, 3),
            }
        );
    }

    #[test]
    fn keeps_doc_comments() {
        assert_eq!(
            tokens("/// one\n///two\n///\n////x\na"),
            vec![
                Token::DocComment("one".into()),
                Token::DocComment("two".into()),
                Token::DocComment("".into()),
                ident("a"),
                Token::Eof
            ]
        );
    }

    #[test]
    fn skips_line_and_nested_block_comments() {
        assert_eq!(
            tokens("a // line\n/* outer /* inner */ still */ b //// rule\nc"),
            vec![ident("a"), ident("b"), ident("c"), Token::Eof]
        );

        assert_eq!(
            error("/* /* */"),
            LexError {
                kind: LexErrorKind::UnterminatedBlockComment,
                span: span(0, 8),
            }
        );
    }

    #[test]
    fn attaches_source_spans_and_includes_one_eof() {
        let tokens = lex(SOURCE_ID, "reg x").unwrap();

        assert_eq!(tokens.len(), 3);
        assert_eq!(tokens[0].span, span(0, 3));
        assert_eq!(tokens[1].span, span(4, 5));
        assert_eq!(tokens[2].value, Token::Eof);
        assert_eq!(tokens[2].span, span(5, 5));
    }

    #[test]
    fn reports_unexpected_characters() {
        for source in ["$", "?", "'"] {
            assert_eq!(
                error(source),
                LexError {
                    kind: LexErrorKind::UnexpectedCharacter,
                    span: span(0, 1),
                },
                "{source}"
            );
        }
    }
}
