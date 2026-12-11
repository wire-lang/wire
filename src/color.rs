//! Coloring the command line's output with ANSI escape sequences.

use std::ffi::OsStr;
use std::fmt;
use std::io::IsTerminal;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};

/// When to color output: the argument of `--color`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum When {
    #[default]
    Auto,
    Always,
    Never,
}

impl FromStr for When {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "auto" => Ok(When::Auto),
            "always" => Ok(When::Always),
            "never" => Ok(When::Never),
            _ => Err(format!("`{text}` is not auto, always or never")),
        }
    }
}

impl fmt::Display for When {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            When::Auto => "auto",
            When::Always => "always",
            When::Never => "never",
        })
    }
}

/// Text attributes, as the parameters of an SGR escape sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style(&'static str);

pub const BOLD: Style = Style("1");
pub const ERROR: Style = Style("1;31");
pub const NOTE: Style = Style("1;34");
pub const WARNING: Style = Style("1;33");
pub const GUTTER: Style = Style("1;34");
pub const OK: Style = Style("32");
pub const FAILED: Style = Style("31");

/// Whether text written to one stream is colored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Palette {
    pub on: bool,
}

impl Palette {
    /// `text` in `style`, or `text` alone when the palette is off.
    pub fn paint<T: fmt::Display>(self, style: Style, text: T) -> Painted<T> {
        Painted {
            style: self.on.then_some(style),
            text,
        }
    }
}

/// Text that displays in a style, as `Palette::paint` makes it. Width and
/// alignment apply to the text, inside the escape sequences.
pub struct Painted<T> {
    style: Option<Style>,
    text: T,
}

impl<T: fmt::Display> fmt::Display for Painted<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Some(Style(parameters)) = self.style else {
            return self.text.fmt(f);
        };
        write!(f, "\x1b[{parameters}m")?;
        self.text.fmt(f)?;
        f.write_str("\x1b[0m")
    }
}

static STDOUT: AtomicBool = AtomicBool::new(false);
static STDERR: AtomicBool = AtomicBool::new(false);

/// Decides, once for the run, whether standard output and standard error
/// are colored.
pub fn init(when: When) {
    let no_color = std::env::var_os("NO_COLOR");
    let term = std::env::var_os("TERM");
    let colored = |terminal| colored(when, no_color.as_deref(), term.as_deref(), terminal);
    STDOUT.store(colored(std::io::stdout().is_terminal()), Ordering::Relaxed);
    STDERR.store(colored(std::io::stderr().is_terminal()), Ordering::Relaxed);
}

/// Whether to color a stream, given `--color`, the environment variables
/// `NO_COLOR` and `TERM`, and whether the stream is a terminal.
fn colored(when: When, no_color: Option<&OsStr>, term: Option<&OsStr>, terminal: bool) -> bool {
    match when {
        When::Always => true,
        When::Never => false,
        When::Auto => {
            let no_color = no_color.is_some_and(|value| !value.is_empty());
            let dumb = term.is_some_and(|term| term == "dumb");
            terminal && !no_color && !dumb
        }
    }
}

/// The palette for standard output.
pub fn stdout() -> Palette {
    Palette {
        on: STDOUT.load(Ordering::Relaxed),
    }
}

/// The palette for standard error.
pub fn stderr() -> Palette {
    Palette {
        on: STDERR.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paints_only_when_on() {
        let on = Palette { on: true };
        assert_eq!(
            on.paint(ERROR, "error").to_string(),
            "\x1b[1;31merror\x1b[0m"
        );
        assert_eq!(
            Palette::default().paint(ERROR, "error").to_string(),
            "error"
        );
        assert_eq!(
            format!("{:<4}|", on.paint(OK, "ok")),
            "\x1b[32mok  \x1b[0m|"
        );
        assert_eq!(
            format!("{:<4}|", Palette::default().paint(OK, "ok")),
            "ok  |"
        );
    }

    #[test]
    fn auto_colors_terminals_unless_the_environment_says_not_to() {
        let set = |value: &'static str| Some(OsStr::new(value));
        assert!(colored(When::Auto, None, set("xterm-256color"), true));
        assert!(!colored(When::Auto, None, set("xterm-256color"), false));
        assert!(!colored(When::Auto, set("1"), None, true));
        assert!(colored(When::Auto, set(""), None, true));
        assert!(!colored(When::Auto, None, set("dumb"), true));

        assert!(colored(When::Always, set("1"), set("dumb"), false));
        assert!(!colored(When::Never, None, None, true));
    }

    #[test]
    fn parses_when() {
        assert_eq!("always".parse(), Ok(When::Always));
        assert_eq!(
            "sometimes".parse::<When>(),
            Err("`sometimes` is not auto, always or never".to_string())
        );
    }
}
