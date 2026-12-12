use std::collections::VecDeque;

use crate::source::{SourceId, Span, Spanned};
use strum::IntoDiscriminant;

use crate::ast::*;
use crate::lexer::{Symbol, Token, TokenKind, glued};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{kind}")]
pub struct ParseError {
    pub kind: ParseErrorKind,
    pub span: Span,
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq, strum::IntoStaticStr)]
pub enum ParseErrorKind {
    #[error("expected {}, found {}", .expected.describe(), found(.actual))]
    ExpectedToken {
        expected: TokenKind,
        actual: Option<TokenKind>,
    },
    #[error("expected `{expected}`, found {}", found(.actual))]
    ExpectedKeyword {
        expected: &'static str,
        actual: Option<TokenKind>,
    },
    #[error("expected an item, found {}", found(.actual))]
    ExpectedItem { actual: Option<TokenKind> },
    #[error("expected an expression, found {}", found(.actual))]
    ExpectedExpression { actual: Option<TokenKind> },
    #[error("expected a type, found {}", found(.actual))]
    ExpectedType { actual: Option<TokenKind> },
    #[error("expected a pattern, found {}", found(.actual))]
    ExpectedPattern { actual: Option<TokenKind> },
    #[error("expected a field name or tuple index, found {}", found(.actual))]
    ExpectedField { actual: Option<TokenKind> },
    #[error("comparisons cannot be chained; use `&&` or parentheses")]
    ChainedComparison,
    #[error("invalid assignment target")]
    InvalidAssignmentTarget,
    #[error("range patterns need integer literals on both ends")]
    InvalidRangePattern,
    #[error("tuple index is too large")]
    InvalidTupleIndex,
    #[error("unknown reset setting `{setting}`")]
    InvalidResetSetting { setting: Symbol },
    #[error("`..` must be the last field in a struct pattern")]
    FieldAfterRest,
    #[error(
        "a doc comment must come before an item, field, variant, port, parameter or declaration"
    )]
    MisplacedDocComment,
}

pub type ParseResult<T> = Result<T, ParseError>;

/// What the parser tests for where its tokens end, for completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// An item at a file's top level, after `pub` if `public`.
    Item {
        public: bool,
    },
    /// A statement in a block of kind `block`. `valued` if the block's tail
    /// may be its value.
    Statement {
        block: BlockKind,
        valued: bool,
    },
    /// An expression. `value` is the value it is assigned to or compared
    /// with, as a name and the fields read through it.
    Expression {
        value: Option<Vec<Symbol>>,
    },
    Type,
    /// A generic argument: a type or an expression.
    GenericArgument,
    /// A domain's name, after `@`.
    Domain,
    /// A `match` arm's pattern. `value` is the scrutinee, as for
    /// [`Expected::Expression`].
    Pattern {
        value: Option<Vec<Symbol>>,
    },
    /// A `let` pattern.
    LetPattern,
    /// The first segment of a `use` path.
    UsePath,
    /// A member of `path`, in a `use` path or list.
    UseMember(Vec<Symbol>),
    /// An attribute's name.
    Attribute(AttributePlace),
    /// An argument of attribute `name`, whose `(` is at offset `open`.
    AttributeArgument {
        name: Symbol,
        open: u32,
    },
    /// A field of a literal of the struct `path`, whose `{` is at offset
    /// `open`.
    LiteralField {
        path: Vec<Symbol>,
        open: u32,
    },
    /// An argument of a call of `callee`, whose `(` is at offset `open`.
    Argument {
        callee: Vec<Symbol>,
        open: u32,
    },
    /// A keyword no construct above covers.
    Keyword(&'static str),
}

/// The kind of block a statement is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// A module body, or a block of a generate construct in one.
    Module,
    /// A function body, or a block of a generate construct in one.
    Function,
    /// A pipeline body.
    Pipeline,
    Other,
}

/// Whose patterns a parser is parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Patterns {
    Let,
    Arm,
}

/// What an attribute is written on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributePlace {
    Item,
    Port,
    InterfacePort,
    Statement,
    Field,
    Variant,
}

/// What the parser tests for at the end of `tokens`, which start where an
/// item starts. `None` if it finds an error before their end.
pub fn expected_at_end(source_id: SourceId, tokens: Vec<Spanned<Token>>) -> Option<Vec<Expected>> {
    let mut parser = Parser::new(source_id, tokens);
    parser.completing = true;
    match parser.parse_items() {
        Ok(_) => Some(parser.expectations),
        Err(error) if error.span.start >= parser.source_end => Some(parser.expectations),
        Err(_) => None,
    }
}

fn found(actual: &Option<TokenKind>) -> &'static str {
    actual.map_or("end of file", TokenKind::describe)
}

pub fn parse_source_file(
    source_id: SourceId,
    tokens: Vec<Spanned<Token>>,
) -> ParseResult<SourceFile> {
    Parser::new(source_id, tokens).parse_source_file()
}

/// A top module path: a path, then generic arguments in `::<...>` if any,
/// then the end of `tokens`.
pub fn parse_top_path(
    source_id: SourceId,
    tokens: Vec<Spanned<Token>>,
) -> ParseResult<(Path, Vec<GenericArg>)> {
    let mut parser = Parser::new(source_id, tokens);
    let path = parser.parse_path()?;
    let arguments = match parser.eat(TokenKind::DoubleColon) {
        Some(_) => parser.parse_generic_args()?,
        None => Vec::new(),
    };
    if !parser.at_eof() {
        return Err(parser.expected(TokenKind::Eof));
    }
    Ok((path, arguments))
}

/// Binding power of `as`: above every binary operator, below unary and postfix.
const CAST_POWER: u8 = 11;

#[derive(Debug, Clone, Copy)]
struct Restrictions {
    /// `if c {`, `match x {`, `for i in xs {`: `c {` is not a struct literal.
    no_struct_literal: bool,
    /// Inside `<...>`: arithmetic only, so `>` closes the list. A struct
    /// literal is allowed, since `{` cannot follow a const argument.
    const_argument: bool,
}

impl Restrictions {
    const NONE: Self = Self {
        no_struct_literal: false,
        const_argument: false,
    };
    const CONDITION: Self = Self {
        no_struct_literal: true,
        const_argument: false,
    };
    const CONST_ARGUMENT: Self = Self {
        no_struct_literal: false,
        const_argument: true,
    };
}

struct Parser {
    /// The tokens not consumed yet, without doc comments.
    tokens: VecDeque<Spanned<Token>>,
    /// The doc comments not taken yet, each with the index of the token it precedes.
    docs: VecDeque<(usize, Spanned<Box<str>>)>,
    /// The number of tokens consumed.
    consumed: usize,
    /// The first doc comment that preceded a token consumed without taking it.
    misplaced: Option<Span>,
    source_id: SourceId,
    source_end: u32,
    /// Span of the most recently consumed token.
    previous: Span,
    /// Whether to record what is expected at the end of the tokens.
    completing: bool,
    expectations: Vec<Expected>,
    /// The kind of the block the next statements are in.
    block: BlockKind,
    /// Whether the tail of the block the next statements are in may be its
    /// value.
    valued: bool,
    /// The value the next atom is assigned to or compared with.
    value: Option<Vec<Symbol>>,
    /// Whose patterns are being parsed.
    patterns: Patterns,
    /// What the ports being parsed belong to.
    ports: AttributePlace,
    /// The directions the ports being parsed can have.
    directions: &'static [&'static str],
    /// The prefix of the `use` list being parsed.
    use_prefix: Option<Vec<Symbol>>,
}

impl Parser {
    fn new(source_id: SourceId, all: Vec<Spanned<Token>>) -> Self {
        let source_end = all.last().map_or(0, |token| token.span.end);
        let mut tokens = VecDeque::with_capacity(all.len());
        let mut docs = VecDeque::new();
        for token in all {
            match token.value {
                Token::DocComment(text) => docs.push_back((
                    tokens.len(),
                    Spanned {
                        value: text,
                        span: token.span,
                    },
                )),
                _ => tokens.push_back(token),
            }
        }
        Self {
            tokens,
            docs,
            consumed: 0,
            misplaced: None,
            source_id,
            source_end,
            previous: Span::new(source_id, 0, 0),
            completing: false,
            expectations: Vec::new(),
            block: BlockKind::Other,
            valued: false,
            value: None,
            patterns: Patterns::Let,
            ports: AttributePlace::Port,
            directions: &["inout"],
            use_prefix: None,
        }
    }

    /// The items, or the first error: a doc comment that precedes no
    /// declaration counts where it is written.
    fn parse_source_file(mut self) -> ParseResult<SourceFile> {
        let parsed = self.parse_items();
        let misplaced = |span| ParseError {
            kind: ParseErrorKind::MisplacedDocComment,
            span,
        };
        match (parsed, self.misplaced) {
            (Err(error), Some(span)) if span.start < error.span.start => Err(misplaced(span)),
            (Err(error), _) => Err(error),
            (Ok(_), Some(span)) => Err(misplaced(span)),
            (Ok(items), None) => match self.docs.front() {
                Some((_, doc)) => Err(misplaced(doc.span)),
                None => Ok(SourceFile {
                    items,
                    span: Span::new(self.source_id, 0, self.source_end),
                }),
            },
        }
    }

    fn parse_items(&mut self) -> ParseResult<Vec<Item>> {
        let mut items = Vec::new();
        while !self.at_eof() {
            items.push(self.parse_item()?);
        }
        self.expect_here(Expected::Item { public: false });
        Ok(items)
    }

    /// The doc comments right before the current token, joined.
    fn take_docs(&mut self) -> Option<Spanned<Box<str>>> {
        let mut taken: Option<Spanned<String>> = None;
        while let Some((index, _)) = self.docs.front()
            && *index == self.consumed
        {
            let (_, doc) = self.docs.pop_front().unwrap();
            match &mut taken {
                Some(text) => {
                    text.value.push('\n');
                    text.value.push_str(&doc.value);
                    text.span = text.span.join(&doc.span);
                }
                None => {
                    taken = Some(Spanned {
                        value: doc.value.into(),
                        span: doc.span,
                    })
                }
            }
        }
        taken.map(|text| Spanned {
            value: text.value.into(),
            span: text.span,
        })
    }

    fn parse_item(&mut self) -> ParseResult<Item> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let attributes = self.parse_attributes(AttributePlace::Item)?;
        let visibility = match self.eat(TokenKind::Pub) {
            Some(token) => Visibility::Public(token.span),
            None => Visibility::Private,
        };
        self.expect_here(Expected::Item {
            public: matches!(visibility, Visibility::Public(_)),
        });

        let kind = match self.kind() {
            Some(TokenKind::Use) => ItemKind::Use(self.parse_use()?),
            Some(TokenKind::Const) => ItemKind::Const(self.parse_const_item()?),
            Some(TokenKind::Type) => ItemKind::TypeAlias(self.parse_type_alias()?),
            Some(TokenKind::Domain) => ItemKind::Domain(self.parse_domain()?),
            Some(TokenKind::Struct) => ItemKind::Struct(self.parse_struct()?),
            Some(TokenKind::Enum) => ItemKind::Enum(self.parse_enum()?),
            Some(TokenKind::Interface) => ItemKind::Interface(self.parse_interface()?),
            Some(TokenKind::Module) => ItemKind::Module(self.parse_module()?),
            Some(TokenKind::Extern) => {
                self.advance();
                let signature = self.parse_module_signature()?;
                self.expect(TokenKind::Semicolon)?;
                ItemKind::ExternModule(signature)
            }
            Some(TokenKind::Pipeline) => ItemKind::Pipeline(self.parse_pipeline()?),
            Some(TokenKind::Fn) => ItemKind::Function(self.parse_function()?),
            actual => return Err(self.error(ParseErrorKind::ExpectedItem { actual })),
        };

        Ok(Item {
            docs,
            attributes,
            visibility,
            kind,
            span: self.span_from(start),
        })
    }

    fn parse_attributes(&mut self, place: AttributePlace) -> ParseResult<Vec<Attribute>> {
        let mut attributes = Vec::new();

        while self.eat(TokenKind::Hash).is_some() {
            let group =
                self.parse_delimited(TokenKind::LeftBracket, TokenKind::RightBracket, |parser| {
                    parser.parse_attribute(place)
                })?;
            attributes.extend(group);
        }

        Ok(attributes)
    }

    fn parse_attribute(&mut self, place: AttributePlace) -> ParseResult<Attribute> {
        self.expect_here(Expected::Attribute(place));
        let start = self.span();
        let path = self.parse_path()?;
        let arguments = if self.at(TokenKind::LeftParen) {
            let name = path.segments.last().unwrap().value.clone();
            Some(self.parse_attribute_arguments(name)?)
        } else {
            None
        };

        Ok(Attribute {
            path,
            arguments,
            span: self.span_from(start),
        })
    }

    fn parse_attribute_arguments(&mut self, name: Symbol) -> ParseResult<Vec<AttributeArgument>> {
        let open = self.span().start;
        self.parse_delimited(TokenKind::LeftParen, TokenKind::RightParen, |parser| {
            parser.expect_here(Expected::AttributeArgument {
                name: name.clone(),
                open,
            });
            parser.parse_attribute_argument()
        })
    }

    /// `(name =)? value`, where a value is an expression.
    fn parse_attribute_argument(&mut self) -> ParseResult<AttributeArgument> {
        let start = self.span();

        let name = if self.at(TokenKind::Ident) && self.nth_kind(1) == Some(TokenKind::Equal) {
            let name = self.expect_ident()?;
            self.advance();
            Some(name)
        } else {
            None
        };

        let value = self.parse_expr()?;

        Ok(AttributeArgument {
            name,
            value,
            span: self.span_from(start),
        })
    }

    fn parse_use(&mut self) -> ParseResult<UseTree> {
        self.expect(TokenKind::Use)?;
        let tree = self.parse_use_tree()?;
        self.expect(TokenKind::Semicolon)?;
        Ok(tree)
    }

    fn parse_use_tree(&mut self) -> ParseResult<UseTree> {
        self.expect_here(match &self.use_prefix {
            Some(prefix) => Expected::UseMember(prefix.clone()),
            None => Expected::UsePath,
        });
        let start = self.span();
        let mut segments = vec![self.expect_ident()?];

        loop {
            if self.eat(TokenKind::DoubleColon).is_none() {
                let alias = if self.eat(TokenKind::As).is_some() {
                    Some(self.expect_ident()?)
                } else {
                    None
                };

                return Ok(UseTree {
                    kind: UseTreeKind::Path {
                        path: make_path(segments),
                        alias,
                    },
                    span: self.span_from(start),
                });
            }

            let mut path = self.use_prefix.clone().unwrap_or_default();
            path.extend(segments.iter().map(|segment| segment.value.clone()));
            self.expect_here(Expected::UseMember(path.clone()));
            match self.kind() {
                Some(TokenKind::Star) => {
                    self.advance();
                    return Ok(UseTree {
                        kind: UseTreeKind::Glob {
                            prefix: make_path(segments),
                        },
                        span: self.span_from(start),
                    });
                }
                Some(TokenKind::LeftBrace) => {
                    let outer = self.use_prefix.replace(path);
                    let items = self.parse_delimited(
                        TokenKind::LeftBrace,
                        TokenKind::RightBrace,
                        Self::parse_use_tree,
                    )?;
                    self.use_prefix = outer;
                    return Ok(UseTree {
                        kind: UseTreeKind::List {
                            prefix: make_path(segments),
                            items,
                        },
                        span: self.span_from(start),
                    });
                }
                _ => segments.push(self.expect_ident()?),
            }
        }
    }

    fn parse_const_item(&mut self) -> ParseResult<ConstItem> {
        self.expect(TokenKind::Const)?;
        let name = self.expect_ident()?;
        let ty = if self.eat(TokenKind::Colon).is_some() {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(TokenKind::Equal)?;
        let value = self.parse_expr()?;
        self.expect(TokenKind::Semicolon)?;

        Ok(ConstItem { name, ty, value })
    }

    fn parse_type_alias(&mut self) -> ParseResult<TypeAlias> {
        self.expect(TokenKind::Type)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        self.expect(TokenKind::Equal)?;
        let ty = self.parse_type()?;
        self.expect(TokenKind::Semicolon)?;

        Ok(TypeAlias { name, generics, ty })
    }

    fn parse_domain(&mut self) -> ParseResult<DomainItem> {
        self.expect(TokenKind::Domain)?;
        let name = self.expect_ident()?;
        let fields = self.parse_delimited(
            TokenKind::LeftBrace,
            TokenKind::RightBrace,
            Self::parse_domain_field,
        )?;

        Ok(DomainItem { name, fields })
    }

    fn parse_domain_field(&mut self) -> ParseResult<DomainField> {
        let start = self.span();
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;

        let kind = if name.value.as_str() == "clock" {
            DomainFieldKind::Clock {
                signal: self.expect_ident()?,
            }
        } else if name.value.as_str() == "reset" {
            self.parse_reset_field()?
        } else {
            DomainFieldKind::Property {
                name,
                value: self.parse_expr()?,
            }
        };

        Ok(DomainField {
            kind,
            span: self.span_from(start),
        })
    }

    fn parse_reset_field(&mut self) -> ParseResult<DomainFieldKind> {
        let signal = self.expect_ident()?;
        let mut kind = None;
        let mut polarity = None;

        while self.at(TokenKind::Ident) {
            let setting = self.expect_ident()?;
            let span = setting.span;

            match setting.value.as_str() {
                "sync" if kind.is_none() => {
                    kind = Some(Spanned {
                        value: ResetKind::Sync,
                        span,
                    });
                }
                "async" if kind.is_none() => {
                    kind = Some(Spanned {
                        value: ResetKind::Async,
                        span,
                    });
                }
                "high" if polarity.is_none() => {
                    polarity = Some(Spanned {
                        value: ResetPolarity::High,
                        span,
                    });
                }
                "low" if polarity.is_none() => {
                    polarity = Some(Spanned {
                        value: ResetPolarity::Low,
                        span,
                    });
                }
                _ => {
                    return Err(self.error_at(
                        ParseErrorKind::InvalidResetSetting {
                            setting: setting.value.clone(),
                        },
                        span,
                    ));
                }
            }
        }

        Ok(DomainFieldKind::Reset {
            signal,
            kind,
            polarity,
        })
    }

    fn parse_struct(&mut self) -> ParseResult<StructItem> {
        self.expect(TokenKind::Struct)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        let fields = self.parse_field_decls()?;

        Ok(StructItem {
            name,
            generics,
            fields,
        })
    }

    fn parse_field_decls(&mut self) -> ParseResult<Vec<FieldDecl>> {
        self.parse_delimited(
            TokenKind::LeftBrace,
            TokenKind::RightBrace,
            Self::parse_field_decl,
        )
    }

    fn parse_field_decl(&mut self) -> ParseResult<FieldDecl> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let attributes = self.parse_attributes(AttributePlace::Field)?;
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;

        Ok(FieldDecl {
            docs,
            attributes,
            name,
            ty,
            span: self.span_from(start),
        })
    }

    fn parse_enum(&mut self) -> ParseResult<EnumItem> {
        self.expect(TokenKind::Enum)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        let repr = if self.eat(TokenKind::Colon).is_some() {
            Some(self.parse_type()?)
        } else {
            None
        };
        let variants = self.parse_delimited(
            TokenKind::LeftBrace,
            TokenKind::RightBrace,
            Self::parse_variant,
        )?;

        Ok(EnumItem {
            name,
            generics,
            repr,
            variants,
        })
    }

    fn parse_variant(&mut self) -> ParseResult<Variant> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let attributes = self.parse_attributes(AttributePlace::Variant)?;
        let name = self.expect_ident()?;
        let fields = match self.kind() {
            Some(TokenKind::LeftParen) => VariantFields::Tuple(self.parse_delimited(
                TokenKind::LeftParen,
                TokenKind::RightParen,
                Self::parse_type,
            )?),
            Some(TokenKind::LeftBrace) => VariantFields::Struct(self.parse_field_decls()?),
            _ => VariantFields::Unit,
        };
        let discriminant = if self.eat(TokenKind::Equal).is_some() {
            Some(self.parse_expr()?)
        } else {
            None
        };

        Ok(Variant {
            docs,
            attributes,
            name,
            fields,
            discriminant,
            span: self.span_from(start),
        })
    }

    fn parse_interface(&mut self) -> ParseResult<InterfaceItem> {
        self.expect(TokenKind::Interface)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        self.ports = AttributePlace::InterfacePort;
        self.directions = &["in", "out"];
        let ports = self.parse_delimited(
            TokenKind::LeftBrace,
            TokenKind::RightBrace,
            Self::parse_port,
        );
        self.ports = AttributePlace::Port;
        self.directions = &["inout"];
        let ports = ports?;

        Ok(InterfaceItem {
            name,
            generics,
            ports,
        })
    }

    fn parse_module(&mut self) -> ParseResult<ModuleItem> {
        let signature = self.parse_module_signature()?;
        self.block = BlockKind::Module;
        self.valued = false;
        let body = self.parse_block()?;
        Ok(ModuleItem { signature, body })
    }

    fn parse_module_signature(&mut self) -> ParseResult<ModuleSignature> {
        self.expect_here(Expected::Keyword("module"));
        self.expect(TokenKind::Module)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        let inputs = self.parse_delimited(
            TokenKind::LeftParen,
            TokenKind::RightParen,
            Self::parse_port,
        )?;
        let outputs = if self.eat(TokenKind::Arrow).is_some() {
            self.directions = &[];
            let outputs = self.parse_delimited(
                TokenKind::LeftParen,
                TokenKind::RightParen,
                Self::parse_port,
            );
            self.directions = &["inout"];
            outputs?
        } else {
            Vec::new()
        };
        let domain = self.parse_domain_annotation()?;

        Ok(ModuleSignature {
            name,
            generics,
            inputs,
            outputs,
            domain,
        })
    }

    fn parse_port(&mut self) -> ParseResult<Port> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let attributes = self.parse_attributes(self.ports)?;
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let direction = self.parse_direction();
        let ty = self.parse_type()?;

        Ok(Port {
            docs,
            attributes,
            name,
            direction,
            ty,
            span: self.span_from(start),
        })
    }

    /// `in`/`out`/`inout` are directions only when a type follows them.
    /// Any of them is parsed, whichever the port can have.
    fn parse_direction(&mut self) -> Option<Spanned<Direction>> {
        for keyword in self.directions {
            self.expect_here(Expected::Keyword(keyword));
        }
        let direction = match self.current_ident()? {
            "in" => Direction::In,
            "out" => Direction::Out,
            "inout" => Direction::Inout,
            _ => return None,
        };

        if !matches!(
            self.nth_kind(1),
            Some(
                TokenKind::Ident
                    | TokenKind::LeftParen
                    | TokenKind::LeftBracket
                    | TokenKind::Flip
                    | TokenKind::Fn
            )
        ) && !self.open_end(1)
        {
            return None;
        }

        let span = self.advance()?.span;
        Some(Spanned {
            value: direction,
            span,
        })
    }

    fn parse_domain_annotation(&mut self) -> ParseResult<Option<Ident>> {
        if self.eat(TokenKind::At).is_some() {
            self.expect_here(Expected::Domain);
            Ok(Some(self.expect_ident()?))
        } else {
            Ok(None)
        }
    }

    fn parse_pipeline(&mut self) -> ParseResult<PipelineItem> {
        self.expect(TokenKind::Pipeline)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        let parameters = self.parse_delimited(
            TokenKind::LeftParen,
            TokenKind::RightParen,
            Self::parse_pipeline_param,
        )?;
        self.expect(TokenKind::Arrow)?;
        let return_type = self.parse_type()?;
        self.expect_here(Expected::Keyword("latency"));
        self.expect(TokenKind::Latency)?;
        let latency = self.parse_expr_with(Restrictions::CONDITION)?;
        let domain = self.parse_domain_annotation()?;
        self.block = BlockKind::Pipeline;
        self.valued = true;
        let body = self.parse_block()?;

        Ok(PipelineItem {
            name,
            generics,
            parameters,
            return_type,
            latency,
            domain,
            body,
        })
    }

    fn parse_function(&mut self) -> ParseResult<FunctionItem> {
        self.expect(TokenKind::Fn)?;
        let name = self.expect_ident()?;
        let generics = self.parse_generic_params()?;
        let parameters = self.parse_delimited(
            TokenKind::LeftParen,
            TokenKind::RightParen,
            Self::parse_param,
        )?;
        let return_type = if self.eat(TokenKind::Arrow).is_some() {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.block = BlockKind::Function;
        self.valued = return_type.is_some();
        let body = self.parse_block()?;

        Ok(FunctionItem {
            name,
            generics,
            parameters,
            return_type,
            body,
        })
    }

    fn parse_param(&mut self) -> ParseResult<Param> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let is_const = self.eat(TokenKind::Const).is_some();
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;

        Ok(Param {
            docs,
            is_const,
            name,
            ty,
            span: self.span_from(start),
        })
    }

    /// A pipeline parameter, which is never `const`.
    fn parse_pipeline_param(&mut self) -> ParseResult<Param> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;

        Ok(Param {
            docs,
            is_const: false,
            name,
            ty,
            span: self.span_from(start),
        })
    }

    fn parse_generic_params(&mut self) -> ParseResult<Vec<GenericParam>> {
        if !self.at(TokenKind::Less) {
            return Ok(Vec::new());
        }

        self.parse_delimited(
            TokenKind::Less,
            TokenKind::Greater,
            Self::parse_generic_param,
        )
    }

    fn parse_generic_param(&mut self) -> ParseResult<GenericParam> {
        let docs = self.take_docs().map(|docs| docs.value);
        let start = self.span();
        let kind = match self.kind() {
            Some(TokenKind::Const) => {
                self.advance();
                let name = self.expect_ident()?;
                self.expect(TokenKind::Colon)?;
                let ty = self.parse_type()?;
                let default = if self.eat(TokenKind::Equal).is_some() {
                    Some(self.parse_expr_with(Restrictions::CONST_ARGUMENT)?)
                } else {
                    None
                };
                GenericParamKind::Const { name, ty, default }
            }
            Some(TokenKind::Domain) => {
                self.advance();
                GenericParamKind::Domain {
                    name: self.expect_ident()?,
                }
            }
            _ => {
                let name = self.expect_ident()?;
                let default = if self.eat(TokenKind::Equal).is_some() {
                    Some(self.parse_type()?)
                } else {
                    None
                };
                GenericParamKind::Type { name, default }
            }
        };

        Ok(GenericParam {
            docs,
            kind,
            span: self.span_from(start),
        })
    }

    fn parse_type(&mut self) -> ParseResult<Type> {
        let start = self.span();
        let mut ty = self.parse_type_atom()?;

        if self.eat(TokenKind::At).is_some() {
            self.expect_here(Expected::Domain);
            let domain = self.expect_ident()?;
            ty = Type {
                kind: TypeKind::Domain {
                    ty: Box::new(ty),
                    domain,
                },
                span: self.span_from(start),
            };
        }

        Ok(ty)
    }

    fn parse_type_atom(&mut self) -> ParseResult<Type> {
        self.expect_here(Expected::Type);
        let start = self.span();
        let kind = match self.kind() {
            Some(TokenKind::Ident) => {
                let path = self.parse_path()?;
                let arguments = if self.at(TokenKind::Less) {
                    self.parse_generic_args()?
                } else {
                    Vec::new()
                };
                TypeKind::Path { path, arguments }
            }
            Some(TokenKind::LeftBracket) => {
                self.advance();
                let element = self.parse_type()?;
                self.expect(TokenKind::Semicolon)?;
                let length = self.parse_expr()?;
                self.expect(TokenKind::RightBracket)?;
                TypeKind::Array {
                    element: Box::new(element),
                    length: Box::new(length),
                }
            }
            Some(TokenKind::LeftParen) => {
                let (mut elements, trailing_comma) = self.parse_delimited_trailing(
                    TokenKind::LeftParen,
                    TokenKind::RightParen,
                    Self::parse_type,
                )?;
                if elements.len() == 1 && !trailing_comma {
                    return Ok(elements.pop().unwrap());
                }
                TypeKind::Tuple(elements)
            }
            Some(TokenKind::Flip) => {
                self.advance();
                TypeKind::Flip(Box::new(self.parse_type_atom()?))
            }
            // Parameter kinds, not types: elaboration rejects them.
            Some(kind @ (TokenKind::Type | TokenKind::Domain)) => {
                let token = self.advance().unwrap();
                let name = if kind == TokenKind::Type {
                    "type"
                } else {
                    "domain"
                };
                let ident = Spanned {
                    value: Symbol::from(name),
                    span: token.span,
                };
                TypeKind::Path {
                    path: make_path(vec![ident]),
                    arguments: Vec::new(),
                }
            }
            Some(TokenKind::Fn) => {
                self.advance();
                let params = self.parse_delimited(
                    TokenKind::LeftParen,
                    TokenKind::RightParen,
                    Self::parse_type,
                )?;
                let returns = match self.eat(TokenKind::Arrow) {
                    Some(_) => Some(Box::new(self.parse_type()?)),
                    None => None,
                };
                TypeKind::Function { params, returns }
            }
            actual => return Err(self.error(ParseErrorKind::ExpectedType { actual })),
        };

        Ok(Type {
            kind,
            span: self.span_from(start),
        })
    }

    fn parse_generic_args(&mut self) -> ParseResult<Vec<GenericArg>> {
        self.parse_delimited(TokenKind::Less, TokenKind::Greater, Self::parse_generic_arg)
    }

    fn parse_generic_arg(&mut self) -> ParseResult<GenericArg> {
        self.expect_here(Expected::GenericArgument);
        if self.at(TokenKind::Underscore)
            && matches!(
                self.nth_kind(1),
                Some(TokenKind::Comma | TokenKind::Greater)
            )
        {
            let underscore = self.advance().unwrap();
            return Ok(GenericArg::Infer(underscore.span));
        }

        let is_type = match self.kind() {
            Some(TokenKind::Ident) => matches!(
                self.nth_kind(self.path_length()),
                Some(TokenKind::Comma | TokenKind::Greater | TokenKind::Less | TokenKind::At)
            ),
            Some(TokenKind::LeftParen) => self.parenthesized_type_ahead(),
            Some(TokenKind::LeftBracket | TokenKind::Flip | TokenKind::Fn) => true,
            _ => false,
        };

        if is_type {
            Ok(GenericArg::Type(self.parse_type()?))
        } else {
            Ok(GenericArg::Const(
                self.parse_expr_with(Restrictions::CONST_ARGUMENT)?,
            ))
        }
    }

    /// Number of tokens in the path starting at the current identifier.
    fn path_length(&self) -> usize {
        let mut length = 1;
        while self.nth_kind(length) == Some(TokenKind::DoubleColon)
            && self.nth_kind(length + 1) == Some(TokenKind::Ident)
        {
            length += 2;
        }
        length
    }

    /// `()` or a top-level comma inside the parentheses: `(u<8>, bool)`.
    fn parenthesized_type_ahead(&self) -> bool {
        let mut depth = 0_usize;

        for (offset, token) in self.tokens.iter().enumerate() {
            match token.value.discriminant() {
                TokenKind::LeftParen | TokenKind::LeftBracket | TokenKind::LeftBrace => depth += 1,
                TokenKind::RightParen | TokenKind::RightBracket | TokenKind::RightBrace => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return offset == 1;
                    }
                }
                TokenKind::Comma if depth == 1 => return true,
                TokenKind::Eof => return false,
                _ => {}
            }
        }

        false
    }

    fn parse_block(&mut self) -> ParseResult<Block> {
        let block = self.block;
        let valued = self.valued;
        let start = self.expect(TokenKind::LeftBrace)?.span;
        let mut statements = Vec::new();
        let mut tail = None;

        while !self.at(TokenKind::RightBrace) {
            self.expect_here(Expected::Statement { block, valued });
            if self.at_eof() {
                return Err(self.expected(TokenKind::RightBrace));
            }

            let docs = self.take_docs();
            let attributes = self.parse_attributes(AttributePlace::Statement)?;
            self.expect_here(Expected::Statement { block, valued });
            if self.completing && self.at_eof() {
                return Err(self.expected(TokenKind::RightBrace));
            }
            // The blocks of a generate construct in a module or function
            // body are of the same kind.
            self.block = match block {
                BlockKind::Module | BlockKind::Function => block,
                BlockKind::Pipeline | BlockKind::Other => BlockKind::Other,
            };
            self.valued = valued;
            let statement_start = self.span();
            let declaration = matches!(
                self.kind(),
                Some(TokenKind::Let | TokenKind::Reg | TokenKind::Mem | TokenKind::Const)
            );
            if let Some(docs) = &docs
                && !declaration
            {
                return Err(self.error_at(ParseErrorKind::MisplacedDocComment, docs.span));
            }

            let kind = match self.kind() {
                Some(TokenKind::Semicolon) => {
                    self.advance();
                    StmtKind::Empty
                }
                Some(TokenKind::Let) => self.parse_let()?,
                Some(TokenKind::Reg) => self.parse_reg()?,
                Some(TokenKind::Mem) => self.parse_mem()?,
                Some(TokenKind::Const) => StmtKind::Const(self.parse_const_item()?),
                Some(TokenKind::For) => self.parse_for()?,
                Some(TokenKind::Stage) => {
                    self.advance();
                    self.expect(TokenKind::Semicolon)?;
                    StmtKind::Stage
                }
                Some(TokenKind::Assert | TokenKind::Assume | TokenKind::Cover) => {
                    self.parse_assertion()?
                }
                Some(TokenKind::Return) => {
                    self.advance();
                    let value = if self.at(TokenKind::Semicolon) {
                        None
                    } else {
                        Some(self.parse_expr()?)
                    };
                    self.expect(TokenKind::Semicolon)?;
                    StmtKind::Return(value)
                }
                _ => {
                    let expression = if self.at_block_like() {
                        self.parse_block_like()?
                    } else {
                        self.parse_expr()?
                    };

                    match self.kind() {
                        Some(TokenKind::Equal) => {
                            self.advance();
                            self.check_assignment_target(&expression)?;
                            self.value = value_path(&expression);
                            let value = self.parse_expr()?;
                            self.expect(TokenKind::Semicolon)?;
                            StmtKind::Assign {
                                target: expression,
                                value,
                            }
                        }
                        Some(TokenKind::Connect) => {
                            self.advance();
                            let right = self.parse_expr()?;
                            self.expect(TokenKind::Semicolon)?;
                            StmtKind::Connect {
                                left: expression,
                                right,
                            }
                        }
                        Some(TokenKind::Semicolon) => {
                            self.advance();
                            StmtKind::Expr(expression)
                        }
                        Some(TokenKind::RightBrace) if attributes.is_empty() => {
                            tail = Some(Box::new(expression));
                            break;
                        }
                        _ if expression.is_block_like() => StmtKind::Expr(expression),
                        _ => return Err(self.expected(TokenKind::Semicolon)),
                    }
                }
            };

            statements.push(Stmt {
                docs: docs.map(|docs| docs.value),
                attributes,
                kind,
                span: self.span_from(statement_start),
            });
        }

        self.expect(TokenKind::RightBrace)?;

        Ok(Block {
            statements,
            tail,
            span: self.span_from(start),
        })
    }

    /// A path, or fields, indexes and slices of an assignment target. `.next`
    /// is a field here.
    fn check_assignment_target(&self, target: &Expr) -> ParseResult<()> {
        match &target.kind {
            ExprKind::Path(_) => Ok(()),
            ExprKind::Field { value, .. }
            | ExprKind::Index { value, .. }
            | ExprKind::Slice { value, .. } => self.check_assignment_target(value),
            _ => Err(self.error_at(ParseErrorKind::InvalidAssignmentTarget, target.span)),
        }
    }

    fn parse_let(&mut self) -> ParseResult<StmtKind> {
        self.expect(TokenKind::Let)?;
        let pattern = self.parse_pattern()?;
        let ty = if self.eat(TokenKind::Colon).is_some() {
            Some(self.parse_type()?)
        } else {
            None
        };
        let single = matches!(&pattern.kind, PatternKind::Path(path) if path.as_single().is_some());
        // A destructuring `let`, and one without a type, needs a value.
        let value = if !single || ty.is_none() {
            self.expect(TokenKind::Equal)?;
            Some(self.parse_expr()?)
        } else if self.eat(TokenKind::Equal).is_some() {
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Semicolon)?;

        Ok(StmtKind::Let { pattern, ty, value })
    }

    fn parse_reg(&mut self) -> ParseResult<StmtKind> {
        self.expect(TokenKind::Reg)?;
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        let init = if self.eat(TokenKind::Equal).is_some() {
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Semicolon)?;

        Ok(StmtKind::Reg { name, ty, init })
    }

    fn parse_mem(&mut self) -> ParseResult<StmtKind> {
        self.expect(TokenKind::Mem)?;
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let ty = self.parse_type()?;
        let init = if self.eat(TokenKind::Equal).is_some() {
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Semicolon)?;

        Ok(StmtKind::Mem { name, ty, init })
    }

    fn parse_for(&mut self) -> ParseResult<StmtKind> {
        let block = self.block;
        self.expect(TokenKind::For)?;
        let variable = match self.eat(TokenKind::Underscore) {
            Some(_) => None,
            None => Some(self.expect_ident()?),
        };
        self.expect_keyword("in")?;
        let start = self.parse_expr_with(Restrictions::CONDITION)?;
        let inclusive = self.eat(TokenKind::DotDotEqual).is_some();
        if !inclusive {
            self.expect(TokenKind::DotDot)?;
        }
        let end = self.parse_expr_with(Restrictions::CONDITION)?;
        self.block = block;
        self.valued = false;
        let body = self.parse_block()?;

        Ok(StmtKind::For {
            variable,
            range: LoopRange {
                start,
                end,
                inclusive,
            },
            body,
        })
    }

    fn parse_assertion(&mut self) -> ParseResult<StmtKind> {
        let kind = match self.kind() {
            Some(TokenKind::Assert) => AssertionKind::Assert,
            Some(TokenKind::Assume) => AssertionKind::Assume,
            _ => AssertionKind::Cover,
        };
        self.advance();

        let condition = self.parse_expr()?;
        let message = if self.eat(TokenKind::Comma).is_some() {
            Some(self.expect_string()?)
        } else {
            None
        };
        self.expect(TokenKind::Semicolon)?;

        Ok(StmtKind::Assertion {
            kind,
            condition,
            message,
        })
    }

    fn parse_expr(&mut self) -> ParseResult<Expr> {
        self.parse_expr_with(Restrictions::NONE)
    }

    fn parse_expr_with(&mut self, restrictions: Restrictions) -> ParseResult<Expr> {
        self.parse_binary(0, restrictions)
    }

    fn parse_binary(&mut self, minimum: u8, restrictions: Restrictions) -> ParseResult<Expr> {
        let mut left = self.parse_unary(restrictions)?;

        loop {
            if self.at(TokenKind::As) {
                if CAST_POWER < minimum {
                    break;
                }

                self.advance();
                let ty = self.parse_type()?;
                let span = left.span.join(&ty.span);
                left = Expr::new(
                    ExprKind::Cast {
                        value: Box::new(left),
                        ty,
                    },
                    span,
                );
                continue;
            }

            let Some((operator, power, token_count)) = self.binary_operator() else {
                break;
            };

            if power < minimum || (restrictions.const_argument && !operator.is_arithmetic()) {
                break;
            }

            for _ in 0..token_count {
                self.advance();
            }

            if matches!(operator, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                self.value = value_path(&left);
            }
            let right = self.parse_binary(power + 1, restrictions)?;
            let span = left.span.join(&right.span);
            let chained =
                matches!(&left.kind, ExprKind::Binary { operator, .. } if operator.is_comparison());
            if operator.is_comparison() && chained {
                return Err(self.error_at(ParseErrorKind::ChainedComparison, span));
            }
            left = Expr::new(
                ExprKind::Binary {
                    left: Box::new(left),
                    operator,
                    right: Box::new(right),
                },
                span,
            );
        }

        Ok(left)
    }

    /// Operator, binding power and number of tokens it spans. `>>` and `>=`
    /// are two `>`/`=` tokens with nothing between them.
    fn binary_operator(&self) -> Option<(BinaryOperator, u8, usize)> {
        let operator = match self.kind()? {
            TokenKind::PipePipe => (BinaryOperator::Or, 1, 1),
            TokenKind::AmpersandAmpersand => (BinaryOperator::And, 2, 1),
            TokenKind::EqualEqual => (BinaryOperator::Equal, 3, 1),
            TokenKind::BangEqual => (BinaryOperator::NotEqual, 3, 1),
            TokenKind::Less => (BinaryOperator::Less, 3, 1),
            TokenKind::LessEqual => (BinaryOperator::LessEqual, 3, 1),
            TokenKind::Greater if self.glued_with_next(TokenKind::Greater) => {
                (BinaryOperator::ShiftRight, 7, 2)
            }
            TokenKind::Greater if self.glued_with_next(TokenKind::Equal) => {
                (BinaryOperator::GreaterEqual, 3, 2)
            }
            TokenKind::Greater => (BinaryOperator::Greater, 3, 1),
            TokenKind::Pipe => (BinaryOperator::BitOr, 4, 1),
            TokenKind::Caret => (BinaryOperator::BitXor, 5, 1),
            TokenKind::Ampersand => (BinaryOperator::BitAnd, 6, 1),
            TokenKind::ShiftLeft => (BinaryOperator::ShiftLeft, 7, 1),
            TokenKind::PlusPlus => (BinaryOperator::Concat, 8, 1),
            TokenKind::Plus => (BinaryOperator::Add, 9, 1),
            TokenKind::Minus => (BinaryOperator::Subtract, 9, 1),
            TokenKind::PlusPercent => (BinaryOperator::WrappingAdd, 9, 1),
            TokenKind::MinusPercent => (BinaryOperator::WrappingSubtract, 9, 1),
            TokenKind::Star => (BinaryOperator::Multiply, 10, 1),
            TokenKind::StarPercent => (BinaryOperator::WrappingMultiply, 10, 1),
            TokenKind::Slash => (BinaryOperator::Divide, 10, 1),
            TokenKind::Percent => (BinaryOperator::Remainder, 10, 1),
            _ => return None,
        };

        Some(operator)
    }

    fn parse_unary(&mut self, restrictions: Restrictions) -> ParseResult<Expr> {
        let operator = match self.kind() {
            Some(TokenKind::Bang) => UnaryOperator::Not,
            Some(TokenKind::Minus) => UnaryOperator::Negate,
            _ => return self.parse_postfix(restrictions),
        };

        let start = self.advance().unwrap().span;
        let operand = self.parse_unary(restrictions)?;
        let span = start.join(&operand.span);

        Ok(Expr::new(
            ExprKind::Unary {
                operator,
                operand: Box::new(operand),
            },
            span,
        ))
    }

    fn parse_postfix(&mut self, restrictions: Restrictions) -> ParseResult<Expr> {
        let mut expression = self.parse_atom(restrictions)?;

        loop {
            let start = expression.span;
            expression = match self.kind() {
                Some(TokenKind::Dot) => {
                    self.advance();
                    let field = self.parse_field_name()?;
                    Expr::new(
                        ExprKind::Field {
                            value: Box::new(expression),
                            field,
                        },
                        self.span_from(start),
                    )
                }
                Some(TokenKind::LeftBracket) => {
                    self.advance();
                    let index = self.parse_expr()?;
                    let kind = if self.eat(TokenKind::Colon).is_some() {
                        let low = self.parse_expr()?;
                        ExprKind::Slice {
                            value: Box::new(expression),
                            high: Box::new(index),
                            low: Box::new(low),
                        }
                    } else {
                        ExprKind::Index {
                            value: Box::new(expression),
                            index: Box::new(index),
                        }
                    };
                    self.expect(TokenKind::RightBracket)?;
                    Expr::new(kind, self.span_from(start))
                }
                Some(TokenKind::LeftParen) => {
                    let arguments = self.parse_arguments(callee_path(&expression))?;
                    Expr::new(
                        ExprKind::Call {
                            callee: Box::new(expression),
                            arguments,
                        },
                        self.span_from(start),
                    )
                }
                Some(TokenKind::DoubleColon) if self.nth_kind(1) == Some(TokenKind::Less) => {
                    self.advance();
                    let arguments = self.parse_generic_args()?;
                    Expr::new(
                        ExprKind::Generic {
                            target: Box::new(expression),
                            arguments,
                        },
                        self.span_from(start),
                    )
                }
                _ => break,
            };
        }

        Ok(expression)
    }

    fn parse_field_name(&mut self) -> ParseResult<Spanned<FieldName>> {
        match self.advance() {
            Some(Spanned {
                value: Token::Ident(name),
                span,
            }) => Ok(Spanned {
                value: FieldName::Named(name),
                span,
            }),
            Some(Spanned {
                value: Token::Int(literal),
                span,
            }) => {
                let index = match literal.value.to_u32_digits().as_slice() {
                    [] => 0,
                    [digit] => *digit,
                    _ => return Err(self.error_at(ParseErrorKind::InvalidTupleIndex, span)),
                };
                Ok(Spanned {
                    value: FieldName::Index(index),
                    span,
                })
            }
            Some(Spanned { value, span }) => Err(self.error_at(
                ParseErrorKind::ExpectedField {
                    actual: Some(value.discriminant()),
                },
                span,
            )),
            None => Err(self.error_at(
                ParseErrorKind::ExpectedField { actual: None },
                self.eof_span(),
            )),
        }
    }

    /// The arguments of a call of `callee`, if it is a path.
    fn parse_arguments(&mut self, callee: Option<Vec<Symbol>>) -> ParseResult<Vec<Argument>> {
        let open = self.span().start;
        self.parse_delimited(TokenKind::LeftParen, TokenKind::RightParen, |parser| {
            if let Some(callee) = &callee {
                parser.expect_here(Expected::Argument {
                    callee: callee.clone(),
                    open,
                });
            }
            parser.parse_argument()
        })
    }

    fn parse_argument(&mut self) -> ParseResult<Argument> {
        let start = self.span();
        let name = if self.at(TokenKind::Ident) && self.nth_kind(1) == Some(TokenKind::Colon) {
            let name = self.expect_ident()?;
            self.advance();
            Some(name)
        } else {
            None
        };
        let value = self.parse_expr()?;

        Ok(Argument {
            name,
            value,
            span: self.span_from(start),
        })
    }

    fn parse_atom(&mut self, restrictions: Restrictions) -> ParseResult<Expr> {
        let value = self.value.take();
        self.expect_here(Expected::Expression { value });
        match self.kind() {
            Some(TokenKind::Ident) => return self.parse_path_expr(restrictions),
            Some(TokenKind::LeftParen) => return self.parse_paren_expr(),
            Some(TokenKind::LeftBracket) => return self.parse_array_expr(),
            Some(TokenKind::LeftBrace | TokenKind::Comb | TokenKind::If | TokenKind::Match) => {
                self.block = BlockKind::Other;
                self.valued = true;
                return self.parse_block_like();
            }
            _ => {}
        }

        let Some(token) = self.advance() else {
            return Err(self.error(ParseErrorKind::ExpectedExpression { actual: None }));
        };

        let kind = match token.value {
            Token::Int(value) => ExprKind::Int(value),
            Token::True => ExprKind::Bool(true),
            Token::False => ExprKind::Bool(false),
            Token::String(value) => ExprKind::String(value),
            Token::Dontcare => ExprKind::Dontcare,
            other => {
                return Err(self.error_at(
                    ParseErrorKind::ExpectedExpression {
                        actual: Some(other.discriminant()),
                    },
                    token.span,
                ));
            }
        };

        Ok(Expr::new(kind, token.span))
    }

    fn parse_path_expr(&mut self, restrictions: Restrictions) -> ParseResult<Expr> {
        let path = self.parse_path()?;

        if !restrictions.no_struct_literal
            && self.at(TokenKind::LeftBrace)
            && self.struct_literal_ahead()
        {
            let start = path.span;
            let open = self.span().start;
            let literal: Vec<Symbol> = path
                .segments
                .iter()
                .map(|segment| segment.value.clone())
                .collect();
            let fields =
                self.parse_delimited(TokenKind::LeftBrace, TokenKind::RightBrace, |parser| {
                    parser.expect_here(Expected::LiteralField {
                        path: literal.clone(),
                        open,
                    });
                    parser.parse_field_init()
                })?;
            return Ok(Expr::new(
                ExprKind::Struct { path, fields },
                self.span_from(start),
            ));
        }

        let span = path.span;
        Ok(Expr::new(ExprKind::Path(path), span))
    }

    /// `Path {}` or `Path { ident:`, or `Path {` where the tokens of a
    /// completing parser end.
    fn struct_literal_ahead(&self) -> bool {
        if self.open_end(1) {
            return true;
        }
        match self.nth_kind(1) {
            Some(TokenKind::RightBrace) => true,
            Some(TokenKind::Ident) => self.nth_kind(2) == Some(TokenKind::Colon),
            _ => false,
        }
    }

    fn parse_field_init(&mut self) -> ParseResult<FieldInit> {
        let start = self.span();
        let name = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let value = self.parse_expr()?;

        Ok(FieldInit {
            name,
            value,
            span: self.span_from(start),
        })
    }

    fn parse_paren_expr(&mut self) -> ParseResult<Expr> {
        let start = self.span();
        let (mut elements, trailing_comma) = self.parse_delimited_trailing(
            TokenKind::LeftParen,
            TokenKind::RightParen,
            Self::parse_expr,
        )?;

        let kind = if elements.len() == 1 && !trailing_comma {
            ExprKind::Parenthesized(Box::new(elements.pop().unwrap()))
        } else {
            ExprKind::Tuple(elements)
        };
        Ok(Expr::new(kind, self.span_from(start)))
    }

    fn parse_array_expr(&mut self) -> ParseResult<Expr> {
        let start = self.expect(TokenKind::LeftBracket)?.span;

        if self.eat(TokenKind::RightBracket).is_some() {
            return Ok(Expr::new(
                ExprKind::Array(Vec::new()),
                self.span_from(start),
            ));
        }

        let first = self.parse_expr()?;

        if self.eat(TokenKind::Semicolon).is_some() {
            let length = self.parse_expr()?;
            self.expect(TokenKind::RightBracket)?;
            return Ok(Expr::new(
                ExprKind::ArrayRepeat {
                    value: Box::new(first),
                    length: Box::new(length),
                },
                self.span_from(start),
            ));
        }

        let mut elements = vec![first];
        while self.eat(TokenKind::Comma).is_some() && !self.at(TokenKind::RightBracket) {
            elements.push(self.parse_expr()?);
        }
        self.expect(TokenKind::RightBracket)?;

        Ok(Expr::new(ExprKind::Array(elements), self.span_from(start)))
    }

    fn at_block_like(&self) -> bool {
        matches!(
            self.kind(),
            Some(TokenKind::LeftBrace | TokenKind::Comb | TokenKind::If | TokenKind::Match)
        )
    }

    fn parse_block_like(&mut self) -> ParseResult<Expr> {
        let start = self.span();
        let kind = match self.kind() {
            Some(TokenKind::LeftBrace) => ExprKind::Block(self.parse_block()?),
            Some(TokenKind::Comb) => {
                self.advance();
                self.block = BlockKind::Other;
                self.valued = false;
                ExprKind::Comb(self.parse_block()?)
            }
            Some(TokenKind::If) => return self.parse_if(),
            Some(TokenKind::Match) => return self.parse_match(),
            actual => return Err(self.error(ParseErrorKind::ExpectedExpression { actual })),
        };

        Ok(Expr::new(kind, self.span_from(start)))
    }

    fn parse_if(&mut self) -> ParseResult<Expr> {
        let (block, valued) = (self.block, self.valued);
        let start = self.expect(TokenKind::If)?.span;
        let condition = self.parse_expr_with(Restrictions::CONDITION)?;
        (self.block, self.valued) = (block, valued);
        let then_branch = self.parse_block()?;

        self.expect_here(Expected::Keyword("else"));
        let else_branch = if self.eat(TokenKind::Else).is_some() {
            (self.block, self.valued) = (block, valued);
            let branch = if self.at(TokenKind::If) {
                self.parse_if()?
            } else {
                let block = self.parse_block()?;
                let span = block.span;
                Expr::new(ExprKind::Block(block), span)
            };
            Some(Box::new(branch))
        } else {
            None
        };

        Ok(Expr::new(
            ExprKind::If {
                condition: Box::new(condition),
                then_branch,
                else_branch,
            },
            self.span_from(start),
        ))
    }

    fn parse_match(&mut self) -> ParseResult<Expr> {
        let (block, valued) = (self.block, self.valued);
        let start = self.expect(TokenKind::Match)?.span;
        let scrutinee = self.parse_expr_with(Restrictions::CONDITION)?;
        let value = value_path(&scrutinee);
        self.expect(TokenKind::LeftBrace)?;

        let mut arms = Vec::new();
        while !self.at(TokenKind::RightBrace) {
            (self.block, self.valued) = (block, valued);
            self.value.clone_from(&value);
            let arm = self.parse_match_arm()?;
            let needs_comma = !arm.body.is_block_like();
            arms.push(arm);

            if self.eat(TokenKind::Comma).is_none() && needs_comma {
                break;
            }
        }
        self.expect(TokenKind::RightBrace)?;

        Ok(Expr::new(
            ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            self.span_from(start),
        ))
    }

    fn parse_match_arm(&mut self) -> ParseResult<MatchArm> {
        let (block, valued) = (self.block, self.valued);
        let start = self.span();
        self.patterns = Patterns::Arm;
        let pattern = self.parse_pattern()?;
        self.patterns = Patterns::Let;
        let guard = if self.eat(TokenKind::If).is_some() {
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::FatArrow)?;
        (self.block, self.valued) = (block, valued);

        // A block-bodied arm ends at its `}`, so the next arm may start with `(`.
        let body = if self.at_block_like() {
            self.parse_block_like()?
        } else {
            self.parse_expr()?
        };

        Ok(MatchArm {
            pattern,
            guard,
            body,
            span: self.span_from(start),
        })
    }

    fn parse_pattern(&mut self) -> ParseResult<Pattern> {
        let start = self.span();
        let first = self.parse_range_pattern()?;

        if !self.at(TokenKind::Pipe) {
            return Ok(first);
        }

        let mut alternatives = vec![first];
        while self.eat(TokenKind::Pipe).is_some() {
            alternatives.push(self.parse_range_pattern()?);
        }

        Ok(Pattern {
            kind: PatternKind::Or(alternatives),
            span: self.span_from(start),
        })
    }

    fn parse_range_pattern(&mut self) -> ParseResult<Pattern> {
        let start = self.parse_pattern_atom()?;
        let inclusive = match self.kind() {
            Some(TokenKind::DotDotEqual) => true,
            Some(TokenKind::DotDot) => false,
            _ => return Ok(start),
        };
        self.advance();
        let end = self.parse_pattern_atom()?;

        for bound in [&start, &end] {
            if !matches!(bound.kind, PatternKind::Int { .. }) {
                return Err(self.error_at(ParseErrorKind::InvalidRangePattern, bound.span));
            }
        }

        let span = start.span.join(&end.span);
        Ok(Pattern {
            kind: PatternKind::Range {
                start: Box::new(start),
                end: Box::new(end),
                inclusive,
            },
            span,
        })
    }

    fn parse_pattern_atom(&mut self) -> ParseResult<Pattern> {
        let value = self.value.take();
        self.expect_here(match self.patterns {
            Patterns::Arm => Expected::Pattern { value },
            Patterns::Let => Expected::LetPattern,
        });
        let start = self.span();

        let kind = match self.kind() {
            Some(TokenKind::Ident) => {
                let path = self.parse_path()?;
                match self.kind() {
                    Some(TokenKind::LeftParen) => PatternKind::TupleStruct {
                        path,
                        elements: self.parse_delimited(
                            TokenKind::LeftParen,
                            TokenKind::RightParen,
                            Self::parse_pattern,
                        )?,
                    },
                    Some(TokenKind::LeftBrace) => self.parse_struct_pattern(path)?,
                    _ => PatternKind::Path(path),
                }
            }
            Some(TokenKind::LeftParen) => {
                let (mut elements, trailing_comma) = self.parse_delimited_trailing(
                    TokenKind::LeftParen,
                    TokenKind::RightParen,
                    Self::parse_pattern,
                )?;
                if elements.len() == 1 && !trailing_comma {
                    return Ok(elements.pop().unwrap());
                }
                PatternKind::Tuple(elements)
            }
            Some(TokenKind::Minus) => {
                self.advance();
                let Some(Spanned {
                    value: Token::Int(value),
                    ..
                }) = self.eat(TokenKind::Int)
                else {
                    return Err(self.expected(TokenKind::Int));
                };
                PatternKind::Int {
                    value,
                    negative: true,
                }
            }
            _ => {
                let Some(token) = self.advance() else {
                    return Err(self.error(ParseErrorKind::ExpectedPattern { actual: None }));
                };

                match token.value {
                    Token::Underscore => PatternKind::Wildcard,
                    Token::Int(value) => PatternKind::Int {
                        value,
                        negative: false,
                    },
                    Token::BitPattern(pattern) => PatternKind::BitPattern(pattern),
                    Token::True => PatternKind::Bool(true),
                    Token::False => PatternKind::Bool(false),
                    Token::String(value) => PatternKind::String(value),
                    other => {
                        return Err(self.error_at(
                            ParseErrorKind::ExpectedPattern {
                                actual: Some(other.discriminant()),
                            },
                            token.span,
                        ));
                    }
                }
            }
        };

        Ok(Pattern {
            kind,
            span: self.span_from(start),
        })
    }

    fn parse_struct_pattern(&mut self, path: Path) -> ParseResult<PatternKind> {
        self.expect(TokenKind::LeftBrace)?;
        let mut fields = Vec::new();
        let mut has_rest = false;

        while !self.at(TokenKind::RightBrace) {
            if let Some(rest) = self.eat(TokenKind::DotDot) {
                has_rest = true;
                self.eat(TokenKind::Comma);
                if !self.at(TokenKind::RightBrace) {
                    return Err(self.error_at(ParseErrorKind::FieldAfterRest, rest.span));
                }
                break;
            }

            let start = self.span();
            let name = self.expect_ident()?;
            let pattern = if self.eat(TokenKind::Colon).is_some() {
                Some(self.parse_pattern()?)
            } else {
                None
            };
            fields.push(FieldPattern {
                name,
                pattern,
                span: self.span_from(start),
            });

            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect(TokenKind::RightBrace)?;

        Ok(PatternKind::Struct {
            path,
            fields,
            has_rest,
        })
    }

    fn parse_path(&mut self) -> ParseResult<Path> {
        let mut segments = vec![self.expect_ident()?];

        // Stops before `::<`, which is a turbofish.
        while self.at(TokenKind::DoubleColon)
            && (self.nth_kind(1) == Some(TokenKind::Ident) || self.open_end(1))
        {
            self.advance();
            segments.push(self.expect_ident()?);
        }

        Ok(make_path(segments))
    }

    /// `open item, item, ... close`, trailing comma allowed.
    fn parse_delimited<T>(
        &mut self,
        open: TokenKind,
        close: TokenKind,
        parse: impl FnMut(&mut Self) -> ParseResult<T>,
    ) -> ParseResult<Vec<T>> {
        Ok(self.parse_delimited_trailing(open, close, parse)?.0)
    }

    /// Like [`Self::parse_delimited`], also returning whether the last item
    /// had a trailing comma, which tells `(x)` from `(x,)`.
    fn parse_delimited_trailing<T>(
        &mut self,
        open: TokenKind,
        close: TokenKind,
        mut parse: impl FnMut(&mut Self) -> ParseResult<T>,
    ) -> ParseResult<(Vec<T>, bool)> {
        self.expect(open)?;
        let mut items = Vec::new();
        let mut trailing_comma = false;

        while !self.at(close) {
            items.push(parse(self)?);
            trailing_comma = self.eat(TokenKind::Comma).is_some();
            if !trailing_comma {
                break;
            }
        }

        self.expect(close)?;
        Ok((items, trailing_comma))
    }

    fn current(&self) -> Option<&Spanned<Token>> {
        self.tokens.front()
    }

    fn current_ident(&self) -> Option<&str> {
        match &self.current()?.value {
            Token::Ident(name) => Some(name.as_str()),
            _ => None,
        }
    }

    fn kind(&self) -> Option<TokenKind> {
        self.current().map(|token| token.value.discriminant())
    }

    fn nth_kind(&self, offset: usize) -> Option<TokenKind> {
        self.tokens
            .get(offset)
            .map(|token| token.value.discriminant())
    }

    fn glued_with_next(&self, kind: TokenKind) -> bool {
        match (self.tokens.front(), self.tokens.get(1)) {
            (Some(first), Some(second)) => {
                second.value.discriminant() == kind && glued(first, second)
            }
            _ => false,
        }
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.kind() == Some(kind)
    }

    fn at_eof(&self) -> bool {
        self.current().is_none() || self.at(TokenKind::Eof)
    }

    /// Records that `expected` can start here, if this is the end of the
    /// tokens and the parser is completing.
    fn expect_here(&mut self, expected: Expected) {
        if self.completing && self.at_eof() && !self.expectations.contains(&expected) {
            self.expectations.push(expected);
        }
    }

    /// Whether token `offset` ahead is the end of the tokens of a parser
    /// that is completing, where whatever is typed next may follow.
    fn open_end(&self, offset: usize) -> bool {
        self.completing && matches!(self.nth_kind(offset), None | Some(TokenKind::Eof))
    }

    /// Consumes the current token. A doc comment before it that no
    /// declaration took is misplaced.
    fn advance(&mut self) -> Option<Spanned<Token>> {
        let token = self.tokens.pop_front()?;
        while let Some((index, doc)) = self.docs.front()
            && *index == self.consumed
        {
            self.misplaced.get_or_insert(doc.span);
            self.docs.pop_front();
        }
        self.consumed += 1;
        self.previous = token.span;
        Some(token)
    }

    fn eat(&mut self, kind: TokenKind) -> Option<Spanned<Token>> {
        self.at(kind).then(|| self.advance().unwrap())
    }

    fn expect(&mut self, kind: TokenKind) -> ParseResult<Spanned<Token>> {
        if self.at(kind) {
            Ok(self.advance().unwrap())
        } else {
            Err(self.expected(kind))
        }
    }

    fn expect_ident(&mut self) -> ParseResult<Ident> {
        match self.eat(TokenKind::Ident) {
            Some(Spanned {
                value: Token::Ident(value),
                span,
            }) => Ok(Spanned { value, span }),
            _ => Err(self.expected(TokenKind::Ident)),
        }
    }

    fn expect_string(&mut self) -> ParseResult<Spanned<Box<str>>> {
        match self.eat(TokenKind::String) {
            Some(Spanned {
                value: Token::String(value),
                span,
            }) => Ok(Spanned { value, span }),
            _ => Err(self.expected(TokenKind::String)),
        }
    }

    /// A contextual keyword, lexed as an identifier.
    fn expect_keyword(&mut self, keyword: &'static str) -> ParseResult<Span> {
        if self.current_ident() == Some(keyword) {
            return Ok(self.advance().unwrap().span);
        }

        Err(self.error(ParseErrorKind::ExpectedKeyword {
            expected: keyword,
            actual: self.kind(),
        }))
    }

    fn expected(&self, expected: TokenKind) -> ParseError {
        self.error(ParseErrorKind::ExpectedToken {
            expected,
            actual: self.kind(),
        })
    }

    fn span(&self) -> Span {
        self.current()
            .map(|token| token.span)
            .unwrap_or_else(|| self.eof_span())
    }

    /// From the start of `start` to the end of the last consumed token.
    fn span_from(&self, start: Span) -> Span {
        Span::new(
            self.source_id,
            start.start,
            self.previous.end.max(start.start),
        )
    }

    fn error(&self, kind: ParseErrorKind) -> ParseError {
        self.error_at(kind, self.span())
    }

    fn error_at(&self, kind: ParseErrorKind, span: Span) -> ParseError {
        ParseError { kind, span }
    }

    fn eof_span(&self) -> Span {
        Span::new(self.source_id, self.source_end, self.source_end)
    }
}

/// The names of `expression` if it is a name, or a field read through
/// names: `x`, `s.state`, `r.next`.
fn value_path(expression: &Expr) -> Option<Vec<Symbol>> {
    match &expression.kind {
        ExprKind::Path(path) if path.segments.len() == 1 => {
            Some(vec![path.segments[0].value.clone()])
        }
        ExprKind::Field { value, field } => match &field.value {
            FieldName::Named(name) => {
                let mut names = value_path(value)?;
                names.push(name.clone());
                Some(names)
            }
            FieldName::Index(_) => None,
        },
        _ => None,
    }
}

/// The path a call's callee names, with or without generic arguments.
fn callee_path(callee: &Expr) -> Option<Vec<Symbol>> {
    match &callee.kind {
        ExprKind::Path(path) => Some(
            path.segments
                .iter()
                .map(|segment| segment.value.clone())
                .collect(),
        ),
        ExprKind::Generic { target, .. } => callee_path(target),
        _ => None,
    }
}

fn make_path(segments: Vec<Ident>) -> Path {
    let span = segments
        .first()
        .unwrap()
        .span
        .join(&segments.last().unwrap().span);
    Path { segments, span }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    const SOURCE_ID: SourceId = SourceId::new(11);
    const DEMO: &str = include_str!("../examples/demo.wire");

    fn parse(source: &str) -> SourceFile {
        let tokens = lex(SOURCE_ID, source).expect("source should lex");
        let file = parse_source_file(SOURCE_ID, tokens).expect("source should parse");
        crate::grammar::record(source);
        file
    }

    fn parse_error(source: &str) -> ParseError {
        let tokens = lex(SOURCE_ID, source).expect("source should lex");
        parse_source_file(SOURCE_ID, tokens).expect_err("source should fail to parse")
    }

    fn const_value(file: &SourceFile, index: usize) -> &Expr {
        match &file.items[index].kind {
            ItemKind::Const(item) => &item.value,
            other => panic!("expected const, got {other:?}"),
        }
    }

    fn alias_type(file: &SourceFile, index: usize) -> &Type {
        match &file.items[index].kind {
            ItemKind::TypeAlias(alias) => &alias.ty,
            other => panic!("expected type alias, got {other:?}"),
        }
    }

    fn function_body(file: &SourceFile, index: usize) -> &Block {
        match &file.items[index].kind {
            ItemKind::Function(function) => &function.body,
            ItemKind::Module(module) => &module.body,
            other => panic!("expected function or module, got {other:?}"),
        }
    }

    fn type_arguments(ty: &Type) -> &[GenericArg] {
        match &ty.kind {
            TypeKind::Path { arguments, .. } => arguments,
            other => panic!("expected path type, got {other:?}"),
        }
    }

    fn binary(expression: &Expr) -> (&Expr, BinaryOperator, &Expr) {
        match &expression.kind {
            ExprKind::Binary {
                left,
                operator,
                right,
            } => (left, *operator, right),
            other => panic!("expected binary expression, got {other:?}"),
        }
    }

    fn match_arms(expression: &Expr) -> &[MatchArm] {
        match &expression.kind {
            ExprKind::Match { arms, .. } => arms,
            other => panic!("expected match, got {other:?}"),
        }
    }

    #[test]
    fn parses_the_demo() {
        let file = parse(DEMO);
        assert_eq!(file.items.len(), 24);

        let ItemKind::Module(fifo) = &file.items[18].kind else {
            panic!("expected Fifo module")
        };
        assert_eq!(fifo.signature.name.value.as_str(), "Fifo");
        assert_eq!(fifo.signature.generics.len(), 3);
        assert_eq!(fifo.body.statements[0].attributes.len(), 2);
        assert!(matches!(
            fifo.signature.inputs[0].ty.kind,
            TypeKind::Domain { .. }
        ));
    }

    #[test]
    fn respects_operator_precedence() {
        let file = parse("const X = a + b * c << 1 == d && e || f;");

        let (and, operator, _) = binary(const_value(&file, 0));
        assert_eq!(operator, BinaryOperator::Or);
        let (equal, operator, _) = binary(and);
        assert_eq!(operator, BinaryOperator::And);
        let (shift, operator, _) = binary(equal);
        assert_eq!(operator, BinaryOperator::Equal);
        let (add, operator, _) = binary(shift);
        assert_eq!(operator, BinaryOperator::ShiftLeft);
        let (_, operator, multiply) = binary(add);
        assert_eq!(operator, BinaryOperator::Add);
        assert_eq!(binary(multiply).1, BinaryOperator::Multiply);
    }

    #[test]
    fn glues_touching_greater_than_in_expressions() {
        let file = parse("const X = a >> b >= c; const Y = a > b;");

        let (shift, operator, _) = binary(const_value(&file, 0));
        assert_eq!(operator, BinaryOperator::GreaterEqual);
        assert_eq!(binary(shift).1, BinaryOperator::ShiftRight);
        assert_eq!(binary(const_value(&file, 1)).1, BinaryOperator::Greater);
    }

    #[test]
    fn closes_nested_generic_lists() {
        let file = parse("type T = Fifo<Stream<u<8>>, 4>;");
        let arguments = type_arguments(alias_type(&file, 0));

        let GenericArg::Type(stream) = &arguments[0] else {
            panic!("expected type argument")
        };
        let GenericArg::Type(byte) = &type_arguments(stream)[0] else {
            panic!("expected type argument")
        };
        assert!(matches!(
            type_arguments(byte)[0],
            GenericArg::Const(Expr {
                kind: ExprKind::Int(_),
                ..
            })
        ));
        assert!(matches!(arguments[1], GenericArg::Const(_)));
    }

    #[test]
    fn distinguishes_type_and_const_generic_arguments() {
        let file = parse(
            "type A = u<W + 1>; type B = u<clog2(N)>; type C = u<{N << 1}>; \
             type D = u<W>; type E = Foo<(u<8>, bool), (W)>;",
        );

        assert!(matches!(
            type_arguments(alias_type(&file, 0))[0],
            GenericArg::Const(Expr {
                kind: ExprKind::Binary { .. },
                ..
            })
        ));
        assert!(matches!(
            type_arguments(alias_type(&file, 1))[0],
            GenericArg::Const(Expr {
                kind: ExprKind::Call { .. },
                ..
            })
        ));
        assert!(matches!(
            type_arguments(alias_type(&file, 2))[0],
            GenericArg::Const(Expr {
                kind: ExprKind::Block(_),
                ..
            })
        ));
        assert!(matches!(
            type_arguments(alias_type(&file, 3))[0],
            GenericArg::Type(_)
        ));

        let arguments = type_arguments(alias_type(&file, 4));
        assert!(matches!(
            arguments[0],
            GenericArg::Type(Type {
                kind: TypeKind::Tuple(_),
                ..
            })
        ));
        assert!(matches!(
            arguments[1],
            GenericArg::Const(Expr {
                kind: ExprKind::Parenthesized(_),
                ..
            })
        ));
    }

    #[test]
    fn parses_function_types() {
        let file = parse(
            "type A = fn(u<8>, bool) -> (u<8>, bool); type B = fn(); type C = M<fn(T) -> T>; \
             module M(f: inout fn(uint) -> uint) {}",
        );

        let TypeKind::Function { params, returns } = &alias_type(&file, 0).kind else {
            panic!("expected a function type");
        };
        assert_eq!(params.len(), 2);
        assert!(matches!(
            returns.as_deref(),
            Some(Type {
                kind: TypeKind::Tuple(_),
                ..
            })
        ));

        let TypeKind::Function { params, returns } = &alias_type(&file, 1).kind else {
            panic!("expected a function type");
        };
        assert!(params.is_empty() && returns.is_none());

        assert!(matches!(
            type_arguments(alias_type(&file, 2))[0],
            GenericArg::Type(Type {
                kind: TypeKind::Function { .. },
                ..
            })
        ));

        let ItemKind::Module(module) = &file.items[3].kind else {
            panic!("expected a module");
        };
        let port = &module.signature.inputs[0];
        assert!(port.direction.is_some());
        assert!(matches!(port.ty.kind, TypeKind::Function { .. }));
    }

    #[test]
    fn underscores_are_inferred_generic_arguments() {
        let file = parse("const X = M::<_, 8>(x); const Y = M::<_>(x);");

        let generic_arguments = |index| {
            let ExprKind::Call { callee, .. } = &const_value(&file, index).kind else {
                panic!("expected call")
            };
            let ExprKind::Generic { arguments, .. } = &callee.kind else {
                panic!("expected generic arguments")
            };
            arguments.clone()
        };

        let both = generic_arguments(0);
        assert!(matches!(both[0], GenericArg::Infer(_)));
        assert!(matches!(both[1], GenericArg::Const(_)));
        assert!(matches!(generic_arguments(1)[..], [GenericArg::Infer(_)]));
    }

    #[test]
    fn const_arguments_may_be_struct_literals() {
        let file = parse(
            "const X = Hold::<P { a: 3, b: true }, 2>(x);
            module M<const C: P = P { a: 1 }>() {}",
        );
        let ExprKind::Call { callee, .. } = &const_value(&file, 0).kind else {
            panic!("expected call")
        };
        let ExprKind::Generic { arguments, .. } = &callee.kind else {
            panic!("expected generic arguments")
        };
        assert!(matches!(
            &arguments[..],
            [
                GenericArg::Const(Expr {
                    kind: ExprKind::Struct { .. },
                    ..
                }),
                GenericArg::Const(_)
            ]
        ));

        let ItemKind::Module(module) = &file.items[1].kind else {
            panic!("expected a module");
        };
        let GenericParamKind::Const {
            default: Some(default),
            ..
        } = &module.signature.generics[0].kind
        else {
            panic!("expected a const parameter with a default")
        };
        assert!(matches!(default.kind, ExprKind::Struct { .. }));

        // The condition of an `if` still ends before `{`, inside `<...>` too.
        let condition = parse("fn f() -> u<8> { if x == u::<W> { a } else { b } }");
        let tail = function_body(&condition, 0).tail.as_deref().unwrap();
        assert!(matches!(tail.kind, ExprKind::If { .. }));
    }

    #[test]
    fn conditions_do_not_start_struct_literals() {
        let file = parse("fn f() -> u<8> { if en { c } else { Pixel { r: 1 } } }");
        let tail = function_body(&file, 0).tail.as_deref().unwrap();

        let ExprKind::If {
            condition,
            else_branch,
            ..
        } = &tail.kind
        else {
            panic!("expected if")
        };
        assert!(matches!(condition.kind, ExprKind::Path(_)));

        let ExprKind::Block(block) = &else_branch.as_deref().unwrap().kind else {
            panic!("expected else block")
        };
        assert!(matches!(
            block.tail.as_deref().unwrap().kind,
            ExprKind::Struct { .. }
        ));
    }

    #[test]
    fn block_bodied_arms_need_no_comma() {
        let file = parse("fn f() { match x { A => { y = 1; } (a, b) => 2, _ => 3 } }");
        let arms = match_arms(function_body(&file, 0).tail.as_deref().unwrap());

        assert_eq!(arms.len(), 3);
        assert!(matches!(arms[1].pattern.kind, PatternKind::Tuple(_)));
    }

    #[test]
    fn attribute_arguments_are_named_with_equals() {
        let file = parse("#[test(cycles = 300), read(sync)] module M() {}");
        let attributes = &file.items[0].attributes;

        let cycles = &attributes[0].arguments.as_ref().unwrap()[0];
        assert_eq!(cycles.name.as_ref().unwrap().value.as_str(), "cycles");

        let sync = &attributes[1].arguments.as_ref().unwrap()[0];
        assert!(sync.name.is_none());
    }

    #[test]
    fn attribute_arguments_are_expressions() {
        let file = parse(
            "#[params(WIDTH = clog2(DEPTH), MODE = \"fast\"), sim(Model::<8>)]
            extern module M() -> ();",
        );
        let attributes = &file.items[0].attributes;
        let params = attributes[0].arguments.as_ref().unwrap();
        assert_eq!(params[0].name.as_ref().unwrap().value.as_str(), "WIDTH");
        assert!(matches!(params[0].value.kind, ExprKind::Call { .. }));
        assert_eq!(params[1].name.as_ref().unwrap().value.as_str(), "MODE");
        let sim = attributes[1].arguments.as_ref().unwrap();
        assert!(sim[0].name.is_none());
        assert!(matches!(sim[0].value.kind, ExprKind::Generic { .. }));
    }

    #[test]
    fn parses_statement_forms() {
        let file = parse(
            "module M(a: bool) -> (y: bool) @Sys {
                #[read(sync)]
                mem m: [u<8>; 4] = [1, 2, 3, 4];
                reg r: u<4> = 0;
                let t: u<4>;
                y = a;
                p <> q;
                for i in 0..4 { m[i] = 0; }
                assert a, \"msg\";
                comb { t = r; }
                if a { r.next = t; }
            }",
        );
        let body = function_body(&file, 0);
        let kinds: Vec<&StmtKind> = body.statements.iter().map(|stmt| &stmt.kind).collect();

        assert_eq!(body.statements[0].attributes.len(), 1);
        assert!(matches!(kinds[0], StmtKind::Mem { init: Some(_), .. }));
        assert!(matches!(kinds[1], StmtKind::Reg { init: Some(_), .. }));
        assert!(matches!(kinds[2], StmtKind::Let { value: None, .. }));
        assert!(matches!(kinds[3], StmtKind::Assign { .. }));
        assert!(matches!(kinds[4], StmtKind::Connect { .. }));
        assert!(matches!(kinds[5], StmtKind::For { .. }));
        assert!(matches!(
            kinds[6],
            StmtKind::Assertion {
                kind: AssertionKind::Assert,
                message: Some(_),
                ..
            }
        ));
        assert!(matches!(
            kinds[7],
            StmtKind::Expr(Expr {
                kind: ExprKind::Comb(_),
                ..
            })
        ));
        assert_eq!(kinds.len(), 8);
        assert!(matches!(
            body.tail.as_deref().unwrap().kind,
            ExprKind::If { .. }
        ));
    }

    #[test]
    fn parses_patterns() {
        let file = parse(
            "fn f() { match v {
                -128..=-1 => 0,
                1..=127 | 0x7f => 1,
                0b1?0 => 2,
                Instr::Alu { rd, .. } => 3,
                Instr::Imm(_, x) => 4,
            } }",
        );
        let arms = match_arms(function_body(&file, 0).tail.as_deref().unwrap());

        let PatternKind::Range {
            start, inclusive, ..
        } = &arms[0].pattern.kind
        else {
            panic!("expected range")
        };
        assert!(*inclusive);
        assert!(matches!(
            start.kind,
            PatternKind::Int { negative: true, .. }
        ));

        let PatternKind::Or(alternatives) = &arms[1].pattern.kind else {
            panic!("expected or-pattern")
        };
        assert!(matches!(alternatives[0].kind, PatternKind::Range { .. }));
        assert!(matches!(alternatives[1].kind, PatternKind::Int { .. }));

        assert!(matches!(arms[2].pattern.kind, PatternKind::BitPattern(_)));
        assert!(matches!(
            &arms[3].pattern.kind,
            PatternKind::Struct { fields, has_rest: true, .. } if fields.len() == 1
        ));

        let PatternKind::TupleStruct { elements, .. } = &arms[4].pattern.kind else {
            panic!("expected tuple-struct pattern")
        };
        assert!(matches!(elements[0].kind, PatternKind::Wildcard));
    }

    #[test]
    fn ports_take_attributes() {
        let file = parse(r#"extern module P(#[name("A")] a: bool) -> (#[x] #[y(1)] b: bool);"#);
        let ItemKind::ExternModule(signature) = &file.items[0].kind else {
            panic!("expected extern module")
        };
        let names = |port: &Port| -> Vec<String> {
            let attributes = port.attributes.iter();
            attributes
                .map(|attribute| attribute.path.segments[0].value.to_string())
                .collect()
        };
        assert_eq!(names(&signature.inputs[0]), ["name"]);
        assert_eq!(names(&signature.outputs[0]), ["x", "y"]);
        assert_eq!(signature.inputs[0].name.value.as_str(), "a");
    }

    #[test]
    fn contextual_keywords_work_as_names() {
        let file = parse(
            "extern module P(reset: reset, in: inout in) -> (out: out); \
             interface I { in: in in, out: out out }",
        );
        let ItemKind::ExternModule(signature) = &file.items[0].kind else {
            panic!("expected extern module")
        };

        let port = &signature.inputs[1];
        assert_eq!(port.name.value.as_str(), "in");
        assert_eq!(port.direction.as_ref().unwrap().value, Direction::Inout);
        let TypeKind::Path { path, .. } = &port.ty.kind else {
            panic!("expected path type")
        };
        assert_eq!(path.segments[0].value.as_str(), "in");
        let output = &signature.outputs[0];
        assert_eq!(output.name.value.as_str(), "out");
        assert!(output.direction.is_none());

        let ItemKind::Interface(interface) = &file.items[1].kind else {
            panic!("expected interface")
        };
        let directions = interface
            .ports
            .iter()
            .map(|port| port.direction.as_ref().unwrap().value);
        assert!(directions.eq([Direction::In, Direction::Out]));
    }

    #[test]
    fn error_messages_name_tokens() {
        let message = |source| parse_error(source).to_string();

        assert_eq!(message("fn f() { a b }"), "expected `;`, found identifier");
        assert_eq!(
            message("fn f() { a = ; }"),
            "expected an expression, found `;`"
        );
        assert_eq!(message("fn f() {"), "expected `}`, found end of file");
        assert_eq!(
            message("module M() {\n    #[name(\"x\")]\n"),
            "expected an expression, found end of file"
        );
    }

    #[test]
    fn reports_errors() {
        let target = parse_error("fn f() { f() = 1; }");
        assert_eq!(target.kind, ParseErrorKind::InvalidAssignmentTarget);
        assert_eq!(target.span, Span::new(SOURCE_ID, 9, 12));

        assert_eq!(
            parse_error("fn f() { a > > b; }").kind,
            ParseErrorKind::ExpectedExpression {
                actual: Some(TokenKind::Greater)
            }
        );
        assert_eq!(
            parse_error("fn f() { a b }").kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::Semicolon,
                actual: Some(TokenKind::Ident)
            }
        );
        assert_eq!(
            parse_error("domain D { reset: rst fast }").kind,
            ParseErrorKind::InvalidResetSetting {
                setting: Symbol::from("fast")
            }
        );
        assert_eq!(
            parse_error("fn f() { match s { A { .., b } => 0 } }").kind,
            ParseErrorKind::FieldAfterRest
        );
        assert_eq!(
            parse_error("modul M() {}").kind,
            ParseErrorKind::ExpectedItem {
                actual: Some(TokenKind::Ident)
            }
        );
    }

    #[test]
    fn rejects_chained_comparisons() {
        let source = "fn f() { let y = a == b == c; }";
        let chained = parse_error(source);
        assert_eq!(chained.kind, ParseErrorKind::ChainedComparison);
        assert_eq!(
            &source[chained.span.start as usize..chained.span.end as usize],
            "a == b == c"
        );
        assert_eq!(
            parse_error("fn f() { let y = a < b >= c; }").kind,
            ParseErrorKind::ChainedComparison
        );

        // Parentheses and logical operators separate comparisons.
        parse("fn f() { let y = (a == b) == c; let z = a < b && b < c; }");
    }

    #[test]
    fn checks_nested_assignment_targets() {
        let source = "fn f() { f()[0] = 1; }";
        let target = parse_error(source);
        assert_eq!(target.kind, ParseErrorKind::InvalidAssignmentTarget);
        assert_eq!(
            &source[target.span.start as usize..target.span.end as usize],
            "f()"
        );
        assert_eq!(
            parse_error("fn f() { (a + b).x = 1; }").kind,
            ParseErrorKind::InvalidAssignmentTarget
        );
        parse("fn f() { r.next[2].x[3:0] = 1; }");
    }

    #[test]
    fn a_let_needs_a_type_or_a_value() {
        assert_eq!(
            parse_error("fn f() { let x; }").kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::Equal,
                actual: Some(TokenKind::Semicolon)
            }
        );
        parse("fn f() { let x: u<4>; let y = 1; let z: u<4> = 2; }");
    }

    #[test]
    fn for_takes_a_name_and_a_range() {
        let file = parse("fn f() { for i in 0..=N - 1 {} for _ in A..B {} }");
        let body = function_body(&file, 0);
        let StmtKind::For {
            variable: Some(variable),
            range,
            ..
        } = &body.statements[0].kind
        else {
            panic!("expected a for loop with a variable");
        };
        assert_eq!(variable.value, Symbol::from("i"));
        assert!(range.inclusive);
        assert!(matches!(range.end.kind, ExprKind::Binary { .. }));
        assert!(matches!(
            body.statements[1].kind,
            StmtKind::For { variable: None, .. }
        ));

        assert!(matches!(
            parse_error("fn f() { for (a, b) in 0..2 {} }").kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::Ident,
                ..
            }
        ));
        assert_eq!(
            parse_error("fn f() { for i in 5 {} }").kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::DotDot,
                actual: Some(TokenKind::LeftBrace)
            }
        );
        // A range is not an expression.
        assert_eq!(
            parse_error("const R = 0..3;").kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::Semicolon,
                actual: Some(TokenKind::DotDot)
            }
        );
    }
    #[test]
    fn pipeline_parameters_are_never_const() {
        let error = parse_error("pipeline p(const a: u<4>) -> u<4> latency 0 { a }");
        assert_eq!(
            error.kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::Ident,
                actual: Some(TokenKind::Const)
            }
        );
        assert_eq!(error.span, Span::new(SOURCE_ID, 11, 16));
    }

    #[test]
    fn destructuring_lets_need_a_value() {
        assert_eq!(
            parse_error("fn f() { let (a, b): (u<4>, bool); }").kind,
            ParseErrorKind::ExpectedToken {
                expected: TokenKind::Equal,
                actual: Some(TokenKind::Semicolon)
            }
        );
    }

    #[test]
    fn attaches_doc_comments_to_declarations() {
        let file = parse(
            "/// A counter.\n/// It wraps.\n#[top]\nmodule Count<\n    /// The width.\n    const W: uint,\n>(\n    /// Counts when set.\n    en: bool,\n) -> (y: u<W>) {\n    /// The count.\n    reg count: u<W> = 0;\n    y = count;\n}\nstruct P {\n    /// Red.\n    r: u<8>,\n}\nenum E {\n    /// First.\n    A,\n}\nfn f(\n    /// The value.\n    x: u<4>,\n) -> u<4> { x }\n",
        );
        let ItemKind::Module(module) = &file.items[0].kind else {
            panic!("a module");
        };
        assert_eq!(file.items[0].docs.as_deref(), Some("A counter.\nIt wraps."));
        assert_eq!(
            module.signature.generics[0].docs.as_deref(),
            Some("The width.")
        );
        assert_eq!(
            module.signature.inputs[0].docs.as_deref(),
            Some("Counts when set.")
        );
        assert_eq!(module.signature.outputs[0].docs, None);
        assert_eq!(
            module.body.statements[0].docs.as_deref(),
            Some("The count.")
        );
        assert_eq!(module.body.statements[1].docs, None);
        let ItemKind::Struct(item) = &file.items[1].kind else {
            panic!("a struct");
        };
        assert_eq!(item.fields[0].docs.as_deref(), Some("Red."));
        let ItemKind::Enum(item) = &file.items[2].kind else {
            panic!("an enum");
        };
        assert_eq!(item.variants[0].docs.as_deref(), Some("First."));
        let ItemKind::Function(item) = &file.items[3].kind else {
            panic!("a function");
        };
        assert_eq!(item.parameters[0].docs.as_deref(), Some("The value."));
    }

    #[test]
    fn rejects_misplaced_doc_comments() {
        let cases = [
            ("module M() { /// x\n    a = b; }", "/// x"),
            ("#[top]\n/// after\nmodule M() {}", "/// after"),
            ("module M() {}\n/// trailing", "/// trailing"),
            ("module M() { let a = b; /// end\n}", "/// end"),
            ("struct S { a: bool, /// end\n}", "/// end"),
            ("fn f() -> bool { /// tail\n true }", "/// tail"),
        ];
        for (source, covered) in cases {
            let error = parse_error(source);
            assert_eq!(error.kind, ParseErrorKind::MisplacedDocComment, "{source}");
            let span = error.span.start as usize..error.span.end as usize;
            assert_eq!(&source[span], covered, "{source}");
        }
    }

    #[test]
    fn reports_the_earlier_of_a_misplaced_doc_comment_and_a_syntax_error() {
        let error = parse_error("module M() { a = b; /// x\n c = d; }\nmodule N( {}");
        assert_eq!(error.kind, ParseErrorKind::MisplacedDocComment);
        let error = parse_error("module N( {}\nmodule M() { /// x\n c = d; }");
        assert!(matches!(error.kind, ParseErrorKind::ExpectedToken { .. }));
    }
}
