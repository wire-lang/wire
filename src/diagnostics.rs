use std::collections::HashSet;
use std::fmt::Write;

use crate::color::{self, Palette, Style};
use crate::compile::CompileError;
use crate::elab::{ElabError, Warning};
use crate::lexer::LexError;
use crate::parser::ParseError;
use crate::source::{SourceId, SourceMap, Span};
use crate::spool::SpoolError;

/// Whether a diagnostic is an error or a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Severity {
    #[default]
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// The error or warning kind, or empty for an error that has none.
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub labels: Vec<(Span, String)>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            labels: Vec::new(),
        }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// An error without a kind or a location, such as a problem with a file.
    pub fn plain(message: impl Into<String>) -> Self {
        Self::new("", message, Span::command_line())
    }

    /// The diagnostic as it prints, with its source lines, colored with
    /// `palette`.
    pub fn render(&self, sources: &SourceMap, palette: Palette) -> String {
        let mut out = String::new();
        let (word, style) = match self.severity {
            Severity::Error => ("error", color::ERROR),
            Severity::Warning => ("warning", color::WARNING),
        };
        let level = match self.code {
            "" => word.to_string(),
            code => format!("{word}[{code}]"),
        };
        let header = format!(
            "{}{}",
            palette.paint(style, level),
            palette.paint(color::BOLD, format!(": {}", self.message))
        );
        write_snippet(&mut out, sources, self.span, &header, palette, style);
        for (span, label) in &self.labels {
            let header = format!("{}: {label}", palette.paint(color::NOTE, "note"));
            write_snippet(&mut out, sources, *span, &header, palette, color::NOTE);
        }
        out
    }
}

/// `error: text`, colored with `palette`, as a diagnostic without a kind or
/// a location prints.
pub fn error_line(text: &str, palette: Palette) -> String {
    let rendered = Diagnostic::plain(text).render(&SourceMap::default(), palette);
    match rendered.strip_suffix('\n') {
        Some(line) => line.to_string(),
        None => rendered,
    }
}

/// `warning: text`, colored with `palette`.
pub fn warning(text: &str, palette: Palette) -> String {
    format!(
        "{}{}",
        palette.paint(color::WARNING, "warning"),
        palette.paint(color::BOLD, format!(": {text}"))
    )
}

/// The diagnostics of `errors`, each with the same primary location and
/// message once, with the labels of the first found. Those without a source
/// location come first, then the others by the path of their file and the
/// position of their primary span.
pub fn sorted(
    errors: impl IntoIterator<Item = impl Into<Diagnostic>>,
    sources: &SourceMap,
) -> Vec<Diagnostic> {
    let mut seen = HashSet::new();
    let mut diagnostics: Vec<Diagnostic> = errors
        .into_iter()
        .map(Into::into)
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

/// `file:line:column: header`, then the source line with the span underlined
/// in `underline`. A span that runs past its first line is underlined to the
/// end of that line. A span on the command line is the header alone.
fn write_snippet(
    out: &mut String,
    sources: &SourceMap,
    span: Span,
    header: &str,
    palette: Palette,
    underline: Style,
) {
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
    let bar = palette.paint(color::GUTTER, "|");

    let location = format!("{}:{line}:{column}:", file.name);
    writeln!(out, "{} {header}", palette.paint(color::BOLD, location)).unwrap();
    writeln!(out, "{gutter} {bar}").unwrap();
    writeln!(
        out,
        "{} {bar} {}",
        palette.paint(color::GUTTER, number),
        text.replace('\t', "    ")
    )
    .unwrap();
    writeln!(
        out,
        "{gutter} {bar} {}{}",
        " ".repeat(indent),
        palette.paint(underline, "^".repeat(carets))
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
            severity: Severity::Error,
            code: (&error.kind).into(),
            message: error.to_string(),
            span: error.span,
            labels: error.labels,
        }
    }
}

impl From<Warning> for Diagnostic {
    fn from(warning: Warning) -> Self {
        Self {
            severity: Severity::Warning,
            code: warning.kind.into(),
            message: warning.message,
            span: warning.span,
            labels: warning.labels,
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
        Diagnostic::from(crate::compile::first_error(errors)).render(&sources, Palette::default())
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
            plain.render(&sources, Palette::default()),
            "error: no module can be the top module\n"
        );

        let mut top = Diagnostic::new("UnknownName", "unknown name `Nope`", Span::command_line());
        top.labels
            .push((Span::command_line(), "a label".to_owned()));
        assert_eq!(
            top.render(&sources, Palette::default()),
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
    fn colors_only_around_parts_of_the_plain_text() {
        let mut sources = SourceMap::default();
        let source = "module M(a: in bool) -> (y: out bool) {\n    y = a;\n    y = !a;\n}\n";
        let id = sources.add("test.wire", source.to_string());
        let errors = compile(id, &sources.file(id).text).expect_err("source should fail");
        let diagnostic = Diagnostic::from(crate::compile::first_error(errors));
        let colored = diagnostic.render(&sources, Palette { on: true });
        assert_eq!(
            colored,
            "\
\x1b[1mtest.wire:3:5:\x1b[0m \x1b[1;31merror[MultipleDrivers]\x1b[0m\x1b[1m: `y` is assigned more than once\x1b[0m
  \x1b[1;34m|\x1b[0m
\x1b[1;34m3\x1b[0m \x1b[1;34m|\x1b[0m     y = !a;
  \x1b[1;34m|\x1b[0m     \x1b[1;31m^\x1b[0m
\x1b[1mtest.wire:2:5:\x1b[0m \x1b[1;34mnote\x1b[0m: first driven here
  \x1b[1;34m|\x1b[0m
\x1b[1;34m2\x1b[0m \x1b[1;34m|\x1b[0m     y = a;
  \x1b[1;34m|\x1b[0m     \x1b[1;34m^\x1b[0m
"
        );
        assert_eq!(
            strip_escapes(&colored),
            diagnostic.render(&sources, Palette::default())
        );
    }

    #[test]
    fn renders_warnings_in_yellow() {
        let mut sources = SourceMap::default();
        let id = sources.add("test.wire", "let t = a;\n".to_string());
        let mut warning = Diagnostic::new("UnusedSignal", "`t` is never read", Span::new(id, 4, 5));
        warning.severity = Severity::Warning;
        assert_eq!(
            warning.render(&sources, Palette::default()),
            "\
test.wire:1:5: warning[UnusedSignal]: `t` is never read
  |
1 | let t = a;
  |     ^
"
        );
        let colored = warning.render(&sources, Palette { on: true });
        assert!(
            colored.contains("\x1b[1;33mwarning[UnusedSignal]\x1b[0m"),
            "{colored}"
        );
        assert!(colored.contains("\x1b[1;33m^\x1b[0m"), "{colored}");
    }

    #[test]
    fn colors_errors_without_a_location() {
        assert_eq!(
            error_line("cannot read `a.wire`", Palette { on: true }),
            "\x1b[1;31merror\x1b[0m\x1b[1m: cannot read `a.wire`\x1b[0m"
        );
        assert_eq!(
            error_line("cannot read `a.wire`", Palette::default()),
            "error: cannot read `a.wire`"
        );
        assert_eq!(error_line("two\n", Palette::default()), "error: two\n");
    }

    #[test]
    fn colors_warnings() {
        assert_eq!(
            warning("output `y` holds poison", Palette { on: true }),
            "\x1b[1;33mwarning\x1b[0m\x1b[1m: output `y` holds poison\x1b[0m"
        );
        assert_eq!(
            warning("output `y` holds poison", Palette::default()),
            "warning: output `y` holds poison"
        );
    }

    /// `text` without its SGR escape sequences.
    fn strip_escapes(text: &str) -> String {
        let mut plain = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("\x1b[") {
            plain.push_str(&rest[..start]);
            let end = rest[start..]
                .find('m')
                .expect("an SGR sequence ends in `m`");
            rest = &rest[start + end + 1..];
        }
        plain.push_str(rest);
        plain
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
