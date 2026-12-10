use std::collections::HashSet;
use std::fmt::Write;

use crate::compile::CompileError;
use crate::elab::ElabError;
use crate::lexer::LexError;
use crate::parser::ParseError;
use crate::source::{SourceId, SourceMap, Span};
use crate::spool::SpoolError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The error kind, or empty for an error that has none.
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub labels: Vec<(Span, String)>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            labels: Vec::new(),
        }
    }

    /// An error without a kind or a location, such as a problem with a file.
    pub fn plain(message: impl Into<String>) -> Self {
        Self::new("", message, Span::command_line())
    }

    pub fn render(&self, sources: &SourceMap) -> String {
        let mut out = String::new();
        let header = match self.code {
            "" => format!("error: {}", self.message),
            code => format!("error[{code}]: {}", self.message),
        };
        write_snippet(&mut out, sources, self.span, &header);
        for (span, label) in &self.labels {
            write_snippet(&mut out, sources, *span, &format!("note: {label}"));
        }
        out
    }
}

/// The diagnostics of `errors`, each with the same primary location and
/// message once, with the labels of the first found. Those without a source
/// location come first, then the others by the path of their file and the
/// position of their primary span.
pub fn sorted(
    errors: impl IntoIterator<Item = CompileError>,
    sources: &SourceMap,
) -> Vec<Diagnostic> {
    let mut seen = HashSet::new();
    let mut diagnostics: Vec<Diagnostic> = errors
        .into_iter()
        .map(Diagnostic::from)
        .filter(|diagnostic| seen.insert((diagnostic.span, diagnostic.message.clone())))
        .collect();
    diagnostics.sort_by_cached_key(|diagnostic| {
        let span = diagnostic.span;
        match span.source == SourceId::COMMAND_LINE {
            true => (false, String::new(), 0),
            false => (true, sources.file(span.source).name.clone(), span.start),
        }
    });
    diagnostics
}

/// `file:line:column: text`, at the start of `span`, or `text` alone for a
/// span on the command line.
pub fn located(sources: &SourceMap, span: Span, text: &str) -> String {
    if span.source == SourceId::COMMAND_LINE {
        return text.to_string();
    }
    let file = sources.file(span.source);
    let (line, column) = file.location(span.start);
    format!("{}:{line}:{column}: {text}", file.name)
}

/// `file:line:column: header`, then the source line with the span underlined.
/// A span that runs past its first line is underlined to the end of that line.
/// A span on the command line is the header alone.
fn write_snippet(out: &mut String, sources: &SourceMap, span: Span, header: &str) {
    if span.source == SourceId::COMMAND_LINE {
        writeln!(out, "{header}").unwrap();
        return;
    }
    let file = sources.file(span.source);
    let (line, column) = file.location(span.start);
    let text = file.line_text(line - 1);
    let line_start = file.line_start(line - 1);

    let start = (span.start - line_start) as usize;
    let end = ((span.end - line_start) as usize).clamp(start, text.len());
    let indent = display_width(&text[..start]);
    let carets = display_width(&text[start..end]).max(1);

    let number = line.to_string();
    let gutter = " ".repeat(number.len());

    writeln!(out, "{}:{line}:{column}: {header}", file.name).unwrap();
    writeln!(out, "{gutter} |").unwrap();
    writeln!(out, "{number} | {}", text.replace('\t', "    ")).unwrap();
    writeln!(
        out,
        "{gutter} | {}{}",
        " ".repeat(indent),
        "^".repeat(carets)
    )
    .unwrap();
}

fn display_width(text: &str) -> usize {
    text.chars()
        .map(|character| if character == '\t' { 4 } else { 1 })
        .sum()
}

impl From<LexError> for Diagnostic {
    fn from(error: LexError) -> Self {
        Self::new((&error.kind).into(), error.to_string(), error.span)
    }
}

impl From<ParseError> for Diagnostic {
    fn from(error: ParseError) -> Self {
        Self::new((&error.kind).into(), error.to_string(), error.span)
    }
}

impl From<ElabError> for Diagnostic {
    fn from(error: ElabError) -> Self {
        Self {
            code: (&error.kind).into(),
            message: error.to_string(),
            span: error.span,
            labels: error.labels,
        }
    }
}

impl From<CompileError> for Diagnostic {
    fn from(error: CompileError) -> Self {
        match error {
            CompileError::Lex(error) => error.into(),
            CompileError::Parse(error) => error.into(),
            CompileError::Elab(error) => error.into(),
            CompileError::Spool(SpoolError::Command(message)) => Self::plain(message),
            CompileError::Spool(SpoolError::Invalid { message, span }) => {
                Self::new("InvalidSpool", message, span)
            }
            CompileError::NoModule => Self::plain(CompileError::NoModule.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile;

    fn render(source: &str) -> String {
        let mut sources = SourceMap::default();
        let id = sources.add("test.wire", source.to_string());
        let errors = compile(id, &sources.file(id).text).expect_err("source should fail");
        Diagnostic::from(crate::compile::first_error(errors)).render(&sources)
    }

    #[test]
    fn locates_offsets_by_line_and_character() {
        let mut sources = SourceMap::default();
        let text = "ab\r\n\tü x\n";
        let id = sources.add("t.wire", text.to_string());
        let file = sources.file(id);

        assert_eq!(file.location(0), (1, 1));
        assert_eq!(file.location(4), (2, 1));
        assert_eq!(file.location(text.find('x').unwrap() as u32), (2, 4));
        assert_eq!(file.line_text(0), "ab");
    }

    #[test]
    fn renders_errors_without_a_location() {
        let sources = SourceMap::default();
        let plain = Diagnostic::plain("no module can be the top module");
        assert_eq!(
            plain.render(&sources),
            "error: no module can be the top module\n"
        );

        let mut top = Diagnostic::new("UnknownName", "unknown name `Nope`", Span::command_line());
        top.labels
            .push((Span::command_line(), "a label".to_owned()));
        assert_eq!(
            top.render(&sources),
            "error[UnknownName]: unknown name `Nope`\nnote: a label\n"
        );
    }

    #[test]
    fn renders_secondary_spans() {
        assert_eq!(
            render("module M(a: in bool) -> (y: out bool) {\n    y = a;\n    y = !a;\n}\n"),
            "\
test.wire:3:5: error[MultipleDrivers]: `y` is assigned more than once
  |
3 |     y = !a;
  |     ^
test.wire:2:5: note: first driven here
  |
2 |     y = a;
  |     ^
"
        );
    }

    #[test]
    fn aligns_underlines_under_tabs() {
        assert_eq!(
            render("module M() -> () {\n\t$\n}\n"),
            "\
test.wire:2:2: error[UnexpectedCharacter]: unexpected character
  |
2 |     $
  |     ^
"
        );
    }

    #[test]
    fn names_tokens_in_parse_errors() {
        assert_eq!(
            render("module M() { a b }"),
            "\
test.wire:1:16: error[ExpectedToken]: expected `;`, found identifier
  |
1 | module M() { a b }
  |                ^
"
        );
    }

    #[test]
    fn labels_every_step_of_a_loop() {
        let rendered = render(
            "module L(a: in bool) -> (x: out bool, y: out bool) {\n    x = y ^ a;\n    y = !x;\n}\n",
        );
        assert!(rendered.starts_with("test.wire:"));
        assert!(rendered.contains("error[CombinationalLoop]: combinational loop through 4 nodes"));
        assert_eq!(rendered.matches(": note: step ").count(), 3);
    }

    #[test]
    fn points_at_the_first_definition() {
        let rendered = render("module M(a: in bool) -> (a: out bool) { a = a; }");
        assert!(rendered.contains("1:26: error[DuplicateName]"));
        assert!(rendered.contains("1:10: note: first defined here"));
    }
}
