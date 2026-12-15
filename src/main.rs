mod ast;
mod bits;
mod color;
mod compile;
mod diagnostics;
mod elab;
mod formal;
mod format;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod grammar;
mod ir;
mod lexer;
mod lsp;
mod parser;
mod resolve;
mod schedule;
mod sim;
mod source;
mod spool;
mod stdlib;
mod testbench;
mod testing;
mod verilog;

use std::{
    collections::HashSet,
    error::Error,
    fmt, fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    process::ExitCode,
    str::FromStr,
};

use bpaf::{Args, Bpaf, ShellComp};
use num_bigint::BigInt;

use crate::bits::Bits;
use crate::color::{Palette, When};
use crate::compile::{CompileError, check_sources, compile_spool, source_tests, spool_sources};
use crate::diagnostics::{Diagnostic, error_line, located, sorted, warning};
use crate::ir::{Design, Port};
use crate::lexer::Token;
use crate::sim::{SimError, Value, shown};
use crate::source::{SourceId, SourceMap, Span};
use crate::spool::{Spool, TopName, TopRequest};
use crate::testbench::level;
use crate::testing::{Failure as TestFailure, Held, missing_model, run_test, sim_diagnostic};

/// `print!` that ends the run if standard output is closed.
macro_rules! out {
    ($($arguments:tt)*) => {
        write_to(Stream::Out, format_args!($($arguments)*))
    };
}

/// `println!` that ends the run if standard output is closed.
macro_rules! outln {
    ($($arguments:tt)*) => {
        out!("{}\n", format_args!($($arguments)*))
    };
}

/// `eprint!` that ends the run if standard error is closed.
macro_rules! err {
    ($($arguments:tt)*) => {
        write_to(Stream::Err, format_args!($($arguments)*))
    };
}

/// `eprintln!` that ends the run if standard error is closed.
macro_rules! errln {
    ($($arguments:tt)*) => {
        err!("{}\n", format_args!($($arguments)*))
    };
}

/// Writes `text` to `stream`. A stream whose reader closed it, as `head`
/// does once it has its lines, ends the run with status 0.
fn write_to(stream: Stream, text: fmt::Arguments) {
    // The test harness captures only what the standard macros print.
    if cfg!(test) {
        match stream {
            Stream::Out => print!("{text}"),
            Stream::Err => eprint!("{text}"),
        }
        return;
    }

    let written = match stream {
        Stream::Out => std::io::stdout().write_fmt(text),
        Stream::Err => std::io::stderr().write_fmt(text),
    };
    match written {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::BrokenPipe => std::process::exit(0),
        Err(error) => panic!("cannot print: {error}"),
    }
}

/// Compile and simulate wire designs
#[derive(Debug, Clone, Bpaf)]
#[bpaf(options)]
enum Command {
    /// Create a spool in a new directory
    #[bpaf(command)]
    New {
        /// The spool's name, instead of the directory's
        #[bpaf(long, argument("NAME"))]
        name: Option<String>,

        /// The directory to create
        #[bpaf(
            positional("PATH"),
            complete(complete_directory),
            complete_shell(DIRECTORY)
        )]
        path: PathBuf,
    },

    /// Create a spool in a directory, the current one by default
    #[bpaf(command)]
    Init {
        /// The spool's name, instead of the directory's
        #[bpaf(long, argument("NAME"))]
        name: Option<String>,

        /// The spool's directory
        #[bpaf(
            positional("PATH"),
            complete(complete_some_directory),
            complete_shell(DIRECTORY)
        )]
        path: Option<PathBuf>,
    },

    /// Elaborate the top module and the test modules, and report their errors
    #[bpaf(command)]
    Check {
        #[bpaf(external(sources))]
        sources: Sources,

        #[bpaf(external(color_option))]
        color: When,

        /// The target to check, instead of the spool's default
        #[bpaf(long, argument("NAME"), complete(complete_target))]
        target: Option<String>,

        /// Fail if there are warnings
        #[bpaf(long)]
        deny_warnings: bool,
    },

    /// Rewrite the sources in the canonical layout
    #[bpaf(command)]
    Fmt {
        /// Write nothing: list the files that would change, and fail if there are any
        #[bpaf(long)]
        check: bool,

        #[bpaf(external(sources))]
        sources: Sources,

        #[bpaf(external(color_option))]
        color: When,
    },

    /// Emit Verilog for the top module and everything it instantiates
    #[bpaf(command)]
    Verilog {
        /// Write each module to DIR/Name.v instead of the build directory, or print them with -
        #[bpaf(
            long,
            argument("DIR"),
            complete(complete_some_directory),
            complete_shell(DIRECTORY)
        )]
        out: Option<PathBuf>,

        /// The top module's name in the Verilog, with --file
        #[bpaf(long, argument("NAME"))]
        top_name: Option<String>,

        #[bpaf(external(sources))]
        sources: Sources,

        #[bpaf(external(color_option))]
        color: When,

        /// The target to build, instead of the spool's default
        #[bpaf(long, argument("NAME"), complete(complete_target))]
        target: Option<String>,
    },

    /// Simulate the top module with constant inputs
    #[bpaf(command)]
    Sim {
        /// Clock edges to simulate after the reset
        #[bpaf(short, long, argument("N"), fallback(8), display_fallback)]
        cycles: usize,

        /// Edges to hold each reset for first, or 0 to assert no reset
        #[bpaf(long, argument("K"), fallback(1), display_fallback)]
        reset_cycles: u64,

        /// Drive an input or reset port for the whole run
        #[bpaf(short, long, argument("PORT=VALUE"))]
        set: Vec<Assignment>,

        /// Write a VCD trace to trace.vcd in the build directory, or next to
        /// the file given with --file
        #[bpaf(long)]
        vcd: bool,

        #[bpaf(external(sources))]
        sources: Sources,

        #[bpaf(external(color_option))]
        color: When,

        /// The target to build, instead of the spool's default
        #[bpaf(long, argument("NAME"), complete(complete_target))]
        target: Option<String>,
    },

    /// Check the top module by bounded model checking with Pono
    #[bpaf(command)]
    Formal {
        /// Cycles to check after the reset cycles
        #[bpaf(
            long,
            argument("N"),
            guard(at_least_one, "N must be at least 1"),
            fallback(20),
            display_fallback
        )]
        depth: u64,

        /// Write a counterexample's VCD trace to formal.vcd in the build
        /// directory, or next to the file given with --file
        #[bpaf(long)]
        vcd: bool,

        #[bpaf(external(sources))]
        sources: Sources,

        #[bpaf(external(color_option))]
        color: When,

        /// The target to check, instead of the spool's default
        #[bpaf(long, argument("NAME"), complete(complete_target))]
        target: Option<String>,
    },

    /// Serve the Language Server Protocol on standard input and output
    #[bpaf(command)]
    Lsp,

    /// Run the test modules
    #[bpaf(command)]
    Test {
        /// Also run each test in Verilator on the emitted Verilog
        #[bpaf(long)]
        verilator: bool,

        /// Write each test's VCD trace to build/test.traces, or next to the
        /// file given with --file
        #[bpaf(long)]
        vcd: bool,

        #[bpaf(external(sources))]
        sources: Sources,

        #[bpaf(external(color_option))]
        color: When,

        /// Run only the tests whose names contain FILTER
        #[bpaf(positional("FILTER"))]
        filter: Option<String>,
    },

    /// Print the completion script for a shell
    #[bpaf(command)]
    Completions {
        /// bash, zsh or fish
        #[bpaf(
            positional::<String>("SHELL"),
            complete(complete_shell_name),
            parse(|name| name.parse())
        )]
        shell: Shell,
    },

    /// Print the usage of wire, or of a command
    #[bpaf(command)]
    Help {
        /// The command to describe
        #[bpaf(
            positional::<String>("COMMAND"),
            complete(complete_command_name),
            parse(command_name),
            optional
        )]
        command: Option<String>,
    },

    /// Print the version
    #[bpaf(command)]
    Version,

    /// Print the version
    #[bpaf(short('V'), long("version"), hide)]
    VersionFlag,
}

/// The commands, as `wire help COMMAND` takes them.
const COMMANDS: [&str; 12] = [
    "new",
    "init",
    "check",
    "fmt",
    "verilog",
    "sim",
    "formal",
    "lsp",
    "test",
    "completions",
    "help",
    "version",
];

/// Where the sources come from: the spool found from the current
/// directory, the spool in `--spool`, or the single file `--file`.
#[derive(Debug, Clone, Bpaf)]
struct Sources {
    /// The spool's directory, which contains wire.toml
    #[bpaf(
        long,
        argument("DIR"),
        complete(complete_some_directory),
        complete_shell(DIRECTORY)
    )]
    spool: Option<PathBuf>,

    /// Compile this file alone, without a spool
    #[bpaf(
        long,
        argument("FILE"),
        complete(complete_wire_file),
        complete_shell(ShellComp::File { mask: Some("*.wire") })
    )]
    file: Option<PathBuf>,
}

/// Completes directories in bash and zsh. bpaf's `ShellComp::Dir` would
/// too, but its bash command runs into the next line of the answer.
const DIRECTORY: ShellComp = ShellComp::Raw {
    bash: "local cur prev words cword ; _init_completion || return ; _filedir -d",
    zsh: "_files -/",
    fish: "",
    elvish: "",
};

/// A shell that `wire completions` prints a script for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Zsh,
    Fish,
}

impl FromStr for Shell {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "bash" => Ok(Shell::Bash),
            "zsh" => Ok(Shell::Zsh),
            "fish" => Ok(Shell::Fish),
            _ => Err(format!("`{text}` is not bash, zsh or fish")),
        }
    }
}

/// A `--set PORT=VALUE` argument.
#[derive(Debug, Clone)]
struct Assignment {
    name: String,
    /// The value as written.
    written: String,
    value: BigInt,
    /// Whether it is written `true` or `false`.
    boolean: bool,
}

/// The value `text` writes: an integer literal, one after a `-`, or `true`
/// or `false`, which are 1 and 0. The flag says whether it is one of those.
fn set_value(text: &str) -> Option<(BigInt, bool)> {
    let tokens = lexer::lex(SourceId::COMMAND_LINE, text).ok()?;
    let tokens: Vec<&Token> = tokens.iter().map(|token| &token.value).collect();
    match tokens.as_slice() {
        [Token::Int(literal), Token::Eof] => Some((BigInt::from(literal.value.clone()), false)),
        [Token::Minus, Token::Int(literal), Token::Eof] => {
            Some((-BigInt::from(literal.value.clone()), false))
        }
        [Token::True, Token::Eof] => Some((BigInt::from(1), true)),
        [Token::False, Token::Eof] => Some((BigInt::from(0), true)),
        _ => None,
    }
}

impl FromStr for Assignment {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (name, value) = text
            .split_once('=')
            .ok_or_else(|| format!("`{text}` is not of the form PORT=VALUE"))?;

        let (number, boolean) = set_value(value).ok_or_else(|| {
            format!("`{value}` is not an integer, `true` or `false` (port `{name}`)")
        })?;

        Ok(Assignment {
            name: name.to_owned(),
            written: value.to_owned(),
            value: number,
            boolean,
        })
    }
}

fn main() -> ExitCode {
    let parsed = match std::env::args_os().len() {
        1 => Command::Help { command: None },
        _ => command().run(),
    };
    color::init(parsed.color());
    match run(parsed) {
        Ok(code) => code,
        Err(error) => {
            match error.downcast_ref::<Rendered>() {
                Some(Rendered(text)) => err!("{text}"),
                None => errln!("{}", error_line(&error.to_string(), color::stderr())),
            }
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<ExitCode, Box<dyn Error>> {
    match command {
        Command::New { name, path } => {
            let name = spool::scaffold::new(&path, name.as_deref())?;
            outln!("Created spool `{name}`");
            Ok(ExitCode::SUCCESS)
        }
        Command::Init { name, path } => {
            let path = path.unwrap_or_else(|| PathBuf::from("."));
            let name = spool::scaffold::init(&path, name.as_deref())?;
            outln!("Created spool `{name}`");
            Ok(ExitCode::SUCCESS)
        }
        Command::Check {
            sources,
            target,
            deny_warnings,
            ..
        } => check(&sources, target.as_deref(), deny_warnings),
        Command::Fmt { check, sources, .. } => fmt(&sources, check),
        Command::Help { command } => Ok(help(command.as_deref())),
        Command::Version | Command::VersionFlag => {
            outln!("wire {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Command::Lsp => {
            lsp::run().map_err(|error| error.to_string())?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Verilog {
            out,
            top_name,
            sources,
            target,
            ..
        } => {
            let loaded = load_named(&sources, target.as_deref(), top_name.as_deref())?;
            emit(&loaded.design, out.as_deref(), loaded.build.as_deref())?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Sim {
            cycles,
            reset_cycles,
            set,
            vcd,
            sources,
            target,
            ..
        } => {
            let loaded = load(&sources, target.as_deref())?;
            let trace = match vcd {
                true => Some(trace_path(&loaded, &sources)?),
                false => None,
            };
            let mut print = |stream, text: String| match stream {
                Stream::Out => outln!("{text}"),
                Stream::Err => errln!("{text}"),
            };
            let run = Run {
                cycles,
                reset_cycles,
                set: &set,
            };
            run_sim(&loaded, run, trace.as_deref(), &mut print)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Formal {
            depth,
            vcd,
            sources,
            target,
            ..
        } => {
            let loaded = load(&sources, target.as_deref())?;
            formal(&loaded, &sources, depth, vcd)
        }
        Command::Test {
            verilator,
            vcd,
            sources,
            filter,
            ..
        } => {
            let settings = TestRun {
                filter: filter.as_deref().unwrap_or(""),
                verilator,
                vcd,
            };
            test(&sources, settings, &mut |text| out!("{text}"))
        }
        Command::Completions { shell } => completions(shell),
    }
}

impl Command {
    /// The `--color` of a command that takes it, and `never` for the others.
    fn color(&self) -> When {
        match self {
            Command::Check { color, .. }
            | Command::Fmt { color, .. }
            | Command::Verilog { color, .. }
            | Command::Sim { color, .. }
            | Command::Formal { color, .. }
            | Command::Test { color, .. } => *color,
            _ => When::Never,
        }
    }
}

/// `--color WHEN`, for the commands that print diagnostics.
fn color_option() -> impl bpaf::Parser<When> {
    use bpaf::Parser;

    bpaf::long("color")
        .help("When to color the output: auto, always or never")
        .argument::<String>("WHEN")
        .complete(complete_color_name)
        .parse(|name| name.parse::<When>())
        .fallback(When::Auto)
        .display_fallback()
}

/// Checks that `name` is one of the commands.
fn command_name(name: String) -> Result<String, String> {
    match COMMANDS.contains(&name.as_str()) {
        true => Ok(name),
        false => Err(format!("`{name}` is not a command")),
    }
}

/// The arguments that make bpaf print the usage of `command`, or of `wire`.
fn help_words(command: Option<&str>) -> Vec<&str> {
    command.into_iter().chain(["--help"]).collect()
}

/// Prints the usage of `command`, or of `wire`, as `--help` does.
fn help(command: Option<&str>) -> ExitCode {
    let words = help_words(command);
    match self::command().run_inner(Args::from(&words[..]).set_name("wire")) {
        Ok(_) => ExitCode::FAILURE,
        Err(failure) => {
            failure.print_message(100);
            ExitCode::from(failure.exit_code() as u8)
        }
    }
}

/// The candidates for the `COMMAND` of `wire help`.
fn complete_command_name<T: AsRef<str>>(typed: &T) -> Vec<(&'static str, Option<&'static str>)> {
    COMMANDS
        .into_iter()
        .filter(|name| name.starts_with(typed.as_ref()))
        .map(|name| (name, None))
        .collect()
}

fn at_least_one(value: &u64) -> bool {
    *value >= 1
}

/// Prints the completion script for `shell`. The script runs `wire` with
/// bpaf's completion flag to get the candidates.
fn completions(shell: Shell) -> Result<ExitCode, Box<dyn Error>> {
    let flag = match shell {
        Shell::Bash => "--bpaf-complete-style-bash",
        Shell::Zsh => "--bpaf-complete-style-zsh",
        Shell::Fish => "--bpaf-complete-style-fish",
    };
    // bpaf prints the script and exits when it reads this flag.
    let _ = command().run_inner(Args::from(&[flag][..]).set_name("wire"));
    Err("cannot print the completion script".into())
}

/// The candidates for `--target`: the targets of the spool the command
/// line names that start with what is typed.
fn complete_target(typed: &Option<String>) -> Vec<(String, Option<String>)> {
    let Ok(current) = std::env::current_dir() else {
        return Vec::new();
    };
    // The last word is the one being completed.
    let mut words: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    words.pop();

    let typed = typed.as_deref().unwrap_or("");
    target_names(&words, &current)
        .into_iter()
        .filter(|name| name.starts_with(typed))
        .map(|name| (name, None))
        .collect()
}

/// The target names of the spool that `--spool` names in `words`, else of
/// the spool found from `current`. Empty with `--file`, without a spool,
/// or when the spool's `wire.toml` is not valid.
fn target_names(words: &[String], current: &Path) -> Vec<String> {
    let mut named = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--" => break,
            "--file" => return Vec::new(),
            "--spool" => named = words.next().map(PathBuf::from),
            word if word.starts_with("--file=") => return Vec::new(),
            word => {
                if let Some(path) = word.strip_prefix("--spool=") {
                    named = Some(PathBuf::from(path));
                }
            }
        }
    }

    let directory = match named {
        Some(path) => current.join(path),
        None => match spool::find(current) {
            Some(up) => current.join(up),
            None => return Vec::new(),
        },
    };
    match spool::read_manifest(&directory) {
        Ok(manifest) => manifest
            .targets
            .into_iter()
            .map(|target| target.name)
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The candidates for the `SHELL` of `wire completions`.
fn complete_shell_name<T: AsRef<str>>(typed: &T) -> Vec<(&'static str, Option<&'static str>)> {
    ["bash", "zsh", "fish"]
        .into_iter()
        .filter(|name| name.starts_with(typed.as_ref()))
        .map(|name| (name, None))
        .collect()
}

/// The candidates for `--color`.
fn complete_color_name<T: AsRef<str>>(typed: &T) -> Vec<(&'static str, Option<&'static str>)> {
    ["auto", "always", "never"]
        .into_iter()
        .filter(|name| name.starts_with(typed.as_ref()))
        .map(|name| (name, None))
        .collect()
}

/// The candidates for a directory, in fish.
fn complete_directory<P: AsRef<Path>>(typed: &P) -> Vec<(String, Option<String>)> {
    fish_paths(typed.as_ref(), |_| false)
}

/// The candidates for an optional directory, in fish.
fn complete_some_directory(typed: &Option<PathBuf>) -> Vec<(String, Option<String>)> {
    typed.as_ref().map_or_else(Vec::new, complete_directory)
}

/// The candidates for `--file`, in fish.
fn complete_wire_file(typed: &Option<PathBuf>) -> Vec<(String, Option<String>)> {
    typed.as_deref().map_or_else(Vec::new, |typed| {
        fish_paths(typed, |path| {
            path.extension()
                .is_some_and(|extension| extension == "wire")
        })
    })
}

/// Path candidates for fish, whose completion script ignores the path hints
/// that the bash and zsh scripts follow. Empty for other shells.
fn fish_paths(typed: &Path, keep: fn(&Path) -> bool) -> Vec<(String, Option<String>)> {
    if !std::env::args_os().any(|word| word == "--bpaf-complete-rev=9") {
        return Vec::new();
    }
    let Ok(current) = std::env::current_dir() else {
        return Vec::new();
    };
    // fish passes the word as typed, with `~` unexpanded.
    let home = std::env::var_os("HOME").map(PathBuf::from);

    let typed = typed.to_string_lossy();
    listed_paths(&typed, &current, home.as_deref(), keep)
        .into_iter()
        .map(|path| (path, None))
        .collect()
}

/// The subdirectories, and the files `keep` accepts, of the directory that
/// `typed` names relative to `current`, whose names start with the rest of
/// `typed`, each written as `typed` continues to it. A leading `~/` is
/// `home`. Hidden entries only if the rest of `typed` starts with a dot.
fn listed_paths(
    typed: &str,
    current: &Path,
    home: Option<&Path>,
    keep: fn(&Path) -> bool,
) -> Vec<String> {
    let (directory, prefix) = match typed.rfind('/') {
        Some(end) => typed.split_at(end + 1),
        None => ("", typed),
    };
    let listed = match (directory.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => current.join(directory),
    };
    let Ok(entries) = fs::read_dir(&listed) else {
        return Vec::new();
    };

    let mut candidates: Vec<String> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let hidden = name.starts_with('.') && !prefix.starts_with('.');
            if hidden || !name.starts_with(prefix) {
                return None;
            }
            let path = entry.path();
            match path.is_dir() {
                true => Some(format!("{directory}{name}/")),
                false => keep(&path).then(|| format!("{directory}{name}")),
            }
        })
        .collect();
    candidates.sort();
    candidates
}

/// Reads the sources `from` names into a source map.
fn read(from: &Sources) -> Result<(Spool, SourceMap), Box<dyn Error>> {
    let mut sources = SourceMap::default();
    let spool = match spool_directory(from)? {
        None => spool::load_file(from.file.as_deref().unwrap_or(Path::new("")), &mut sources),
        Some(directory) => spool::load(&directory, &mut sources),
    };
    let spool = spool.map_err(|error| rendered([CompileError::from(error)], &sources))?;
    Ok((spool, sources))
}

/// The directory of the spool `from` names, or `None` for `--file`.
fn spool_directory(from: &Sources) -> Result<Option<PathBuf>, Box<dyn Error>> {
    match (&from.spool, &from.file) {
        (Some(_), Some(_)) => Err("`--spool` and `--file` cannot be combined".into()),
        (None, Some(_)) => Ok(None),
        (Some(directory), None) => {
            if !directory.join(spool::MANIFEST).is_file() {
                let shown = directory.display();
                return Err(format!("`{shown}` has no `{}`", spool::MANIFEST).into());
            }
            Ok(Some(path_prefix(directory)))
        }
        (None, None) => {
            let current = std::env::current_dir()
                .map_err(|error| format!("cannot read the current directory: {error}"))?;
            match spool::find(&current) {
                Some(directory) => Ok(Some(directory)),
                None => Err(format!(
                    "no `{}` in the current directory or above it; use `--spool DIR` or `--file FILE`",
                    spool::MANIFEST
                )
                .into()),
            }
        }
    }
}

/// `directory` as the paths of the files under it start: empty for the
/// current directory, so that `.` adds no `./` to them.
fn path_prefix(directory: &Path) -> PathBuf {
    match directory.components().all(|part| part == Component::CurDir) {
        true => PathBuf::new(),
        false => directory.to_path_buf(),
    }
}

/// Formats the sources `from` names, or with `check` prints the paths of
/// those that would change. Fails if a source cannot be read, written or
/// parsed, or with `check` if one would change.
fn fmt(from: &Sources, check: bool) -> Result<ExitCode, Box<dyn Error>> {
    let paths = match spool_directory(from)? {
        None => from.file.iter().cloned().collect(),
        Some(directory) => spool::source_paths(&directory)?,
    };

    let mut sources = SourceMap::default();
    let mut failed = false;
    for path in paths {
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                let text = format!("cannot read `{}`: {error}", path.display());
                errln!("{}", error_line(&text, color::stderr()));
                failed = true;
                continue;
            }
        };
        let id = sources.add(path.display().to_string(), text);
        let text = &sources.file(id).text;
        match format::format_source(id, text) {
            Err(error) => {
                let diagnostic = Diagnostic::from(error);
                err!("{}", diagnostic.render(&sources, color::stderr()));
                failed = true;
            }
            Ok(formatted) if formatted == *text => {}
            Ok(_) if check => {
                outln!("{}", path.display());
                failed = true;
            }
            Ok(formatted) => {
                if let Err(error) = fs::write(&path, formatted) {
                    let text = format!("cannot write `{}`: {error}", path.display());
                    errln!("{}", error_line(&text, color::stderr()));
                    failed = true;
                }
            }
        }
    }
    match failed {
        true => Ok(ExitCode::FAILURE),
        false => Ok(ExitCode::SUCCESS),
    }
}

/// A compiled design, with its sources.
#[derive(Debug)]
struct Loaded {
    design: Design,
    sources: SourceMap,
    /// The build directory, or `None` for a single file.
    build: Option<PathBuf>,
}

/// What a target selects in a spool.
struct Selection<'s> {
    /// The target's top module, if the spool has targets.
    top: Option<&'s TopRequest>,
    /// The top module's name, from the target's `name` or `--top-name`.
    name: Option<TopName>,
    /// The build directory, if the spool has one.
    build: Option<PathBuf>,
}

/// What the target `target` names selects, else the spool's default
/// target. `top_name` is the `--top-name` given with `--file`.
fn select<'s>(
    spool: &'s Spool,
    target: Option<&str>,
    top_name: Option<&str>,
) -> Result<Selection<'s>, Box<dyn Error>> {
    if target.is_some() && spool.manifest.is_none() {
        return Err("`--target` cannot be combined with `--file`, which has no targets".into());
    }
    if top_name.is_some() && spool.manifest.is_some() {
        let message = "`--top-name` needs `--file`: in a spool, give the top module's name with \
                       the key `name` of its target in `wire.toml`";
        return Err(message.into());
    }
    let given = top_name
        .map(|text| TopName::new(text, Span::command_line()))
        .transpose()
        .map_err(|message| format!("`--top-name`: {message}"))?;

    let (target, build) = match (&spool.manifest, &spool.directory) {
        (Some(manifest), Some(directory)) => {
            let target = manifest.target(target)?;
            let name = target.map_or(manifest.name.as_str(), |target| target.name.as_str());
            (target, Some(directory.join("build").join(name)))
        }
        _ => (None, None),
    };
    Ok(Selection {
        top: target.map(|target| &target.top),
        name: given.or_else(|| target.and_then(|target| target.top_name.clone())),
        build,
    })
}

/// Reads and compiles the design `from` names, whose top module is the
/// top of the target `target` names, else of the spool's default target.
fn load(from: &Sources, target: Option<&str>) -> Result<Loaded, Box<dyn Error>> {
    load_named(from, target, None)
}

/// `load`, with the top module named `top_name`, the `--top-name` given
/// with `--file`.
fn load_named(
    from: &Sources,
    target: Option<&str>,
    top_name: Option<&str>,
) -> Result<Loaded, Box<dyn Error>> {
    let (spool, sources) = read(from)?;
    let Selection { top, name, build } = select(&spool, target, top_name)?;

    let compiled = compile_spool(&spool, &sources, top, name.as_ref());
    let warnings = compiled.warnings.into_iter().map(Diagnostic::from);
    let design = match compiled.result {
        Ok(design) => {
            print_warnings(warnings, &sources);
            design
        }
        Err(errors) => {
            let errors = errors.into_iter().map(Diagnostic::from);
            return Err(rendered(errors.chain(warnings), &sources));
        }
    };
    Ok(Loaded {
        design,
        sources,
        build,
    })
}

/// The diagnostics of `errors`, sorted and rendered with their source locations.
fn rendered(
    errors: impl IntoIterator<Item = impl Into<Diagnostic>>,
    sources: &SourceMap,
) -> Box<dyn Error> {
    let diagnostics = sorted(errors, sources);
    let text = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.render(sources, color::stderr()));
    Box::new(Rendered(text.collect()))
}

/// Prints `warnings` to standard error, sorted and each once.
fn print_warnings(warnings: impl IntoIterator<Item = Diagnostic>, sources: &SourceMap) {
    for warning in sorted(warnings, sources) {
        err!("{}", warning.render(sources, color::stderr()));
    }
}

/// Elaborates the top module of `from` that `target` selects and every
/// test module. Prints the errors and warnings found, and fails if there
/// is an error, or with `deny_warnings` a warning.
fn check(
    from: &Sources,
    target: Option<&str>,
    deny_warnings: bool,
) -> Result<ExitCode, Box<dyn Error>> {
    let diagnostics = check_diagnostics(from, target)?;
    for (_, text) in &diagnostics {
        err!("{text}");
    }
    match diagnostics.iter().any(|&(error, _)| error || deny_warnings) {
        true => Ok(ExitCode::FAILURE),
        false => Ok(ExitCode::SUCCESS),
    }
}

/// Each distinct rendered diagnostic of `check`, sorted by file and
/// position, with whether it is an error.
fn check_diagnostics(
    from: &Sources,
    target: Option<&str>,
) -> Result<Vec<(bool, String)>, Box<dyn Error>> {
    let (spool, sources) = read(from)?;
    let Selection { top, name, .. } = select(&spool, target, None)?;

    let checked = check_sources(&spool_sources(&spool, &sources), top, name.as_ref());
    let errors = checked.errors.into_iter().map(Diagnostic::from);
    let warnings = checked.warnings.into_iter().map(Diagnostic::from);
    let diagnostics = sorted(errors.chain(warnings), &sources);
    Ok(diagnostics
        .iter()
        .map(|diagnostic| {
            let text = diagnostic.render(&sources, color::stderr());
            (diagnostic.is_error(), text)
        })
        .collect())
}

/// What `wire test` runs: the tests whose names contain `filter`, also in
/// Verilator if `verilator`, writing their traces if `vcd`.
#[derive(Clone, Copy)]
struct TestRun<'a> {
    filter: &'a str,
    verilator: bool,
    vcd: bool,
}

/// `wire test`: runs the tests `run` selects and prints each result and the
/// summary with `print`. Warnings go to standard error. Fails if a test fails.
fn test(
    from: &Sources,
    run: TestRun,
    print: &mut dyn FnMut(String),
) -> Result<ExitCode, Box<dyn Error>> {
    let (spool, sources) = read(from)?;
    let tests = source_tests(&spool_sources(&spool, &sources), run.filter)
        .map_err(|errors| rendered(errors, &sources))?;
    print_warnings(tests.warnings.into_iter().map(Diagnostic::from), &sources);

    let traces = match run.vcd {
        true => Some(Traces::prepare(&spool, from)?),
        false => None,
    };

    let mut passed = 0;
    let mut failed = 0;
    let mut written = 0;
    for test in tests.tests {
        let trace = traces
            .as_ref()
            .map(|traces| traces.path(test.name.as_str()));
        let (failures, traced) = match test.result {
            Ok((design, settings)) => {
                let tested = run_test(&design, settings, run.verilator, trace.as_deref()).map_err(
                    |error| {
                        let path = trace.as_deref().unwrap_or(Path::new(""));
                        format!("cannot write `{}`: {error}", path.display())
                    },
                )?;
                (tested.failures, tested.traced)
            }
            Err(errors) => {
                let diagnostics = sorted(errors, &sources).into_iter();
                (diagnostics.map(TestFailure::Diagnostic).collect(), false)
            }
        };
        if traced {
            written += 1;
        }

        let palette = color::stdout();
        if failures.is_empty() {
            print(format!(
                "test {} ... {}\n",
                test.name,
                palette.paint(color::OK, "ok")
            ));
            passed += 1;
            continue;
        }
        let failed_word = palette.paint(color::FAILED, "FAILED");
        print(format!("test {} ... {failed_word}\n", test.name));
        for failure in failures {
            match failure {
                TestFailure::Diagnostic(diagnostic) => print(diagnostic.render(&sources, palette)),
                TestFailure::Verilator(output) => print(format!("{}\n", output.trim_end())),
            }
        }
        if let Some(trace) = trace.filter(|_| traced) {
            print(format!("trace: {}\n", trace.display()));
        }
        failed += 1;
    }

    if let Some(traces) = &traces {
        let noun = match written {
            1 => "trace",
            _ => "traces",
        };
        print(format!("Wrote {written} {noun} to {}\n", traces.shown()));
    }
    let palette = color::stdout();
    let (result, code) = match failed {
        0 => (palette.paint(color::OK, "ok"), ExitCode::SUCCESS),
        _ => (palette.paint(color::FAILED, "FAILED"), ExitCode::FAILURE),
    };
    print(format!(
        "test result: {result}. {passed} passed; {failed} failed\n"
    ));
    Ok(code)
}

/// Where `wire test --vcd` writes its traces.
struct Traces {
    /// The directory that holds them.
    directory: PathBuf,
    /// The `--file` source the traces are named after, or `None` for a spool.
    file: Option<PathBuf>,
}

impl Traces {
    /// The traces of the spool `spool`, in its `build/test.traces`, which
    /// this creates and empties of `.vcd` files. With `--file`, those next
    /// to the file, where nothing is deleted.
    fn prepare(spool: &Spool, from: &Sources) -> Result<Self, Box<dyn Error>> {
        let Some(root) = &spool.directory else {
            let file = from.file.clone().unwrap_or_default();
            let directory = file.parent().unwrap_or(Path::new("")).to_path_buf();
            return Ok(Self {
                directory,
                file: Some(file),
            });
        };
        let directory = root.join("build").join("test.traces");
        fs::create_dir_all(&directory)
            .map_err(|error| format!("cannot create `{}`: {error}", directory.display()))?;
        remove_files(&directory, &["vcd"], &HashSet::new())?;
        Ok(Self {
            directory,
            file: None,
        })
    }

    /// The trace of the test `name`: the name with each `::` replaced by
    /// `.`, with the extension `.vcd`, or `.test.<name>.vcd` after the
    /// `--file` source's name.
    fn path(&self, name: &str) -> PathBuf {
        let name = name.replace("::", ".");
        match &self.file {
            Some(file) => file.with_extension(format!("test.{name}.vcd")),
            None => self.directory.join(format!("{name}.vcd")),
        }
    }

    /// The directory as `wire test` prints it: `.` for the current one.
    fn shown(&self) -> String {
        match self.directory.as_os_str().is_empty() {
            true => ".".to_string(),
            false => self.directory.display().to_string(),
        }
    }
}

/// Writes each module to `out/Name.v` and each memory file beside it, or
/// prints the modules if `out` is `-`. Without `out`, writes them to `build`
/// and then deletes every other `.v` and `.mem` file there, or prints the
/// modules if there is no build directory.
fn emit(design: &Design, out: Option<&Path>, build: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let directory = match (out, build) {
        (Some(out), _) if out == Path::new("-") => None,
        (Some(out), _) => Some(out),
        (None, build) => build,
    };
    let Some(directory) = directory else {
        for (_, text) in &verilog::emit_verilog(design) {
            out!("{text}");
        }
        return Ok(());
    };

    let files = verilog::emit_files(design);
    fs::create_dir_all(directory)
        .map_err(|error| format!("cannot create `{}`: {error}", directory.display()))?;
    let mut written = HashSet::new();
    for (name, text) in &files {
        let path = directory.join(name);
        fs::write(&path, text)
            .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
        written.insert(path);
    }
    if out.is_none() {
        remove_files(directory, &["v", "mem"], &written)?;
    }

    let modules = files
        .iter()
        .filter(|(name, _)| name.ends_with(".v"))
        .count();
    let noun = match modules {
        1 => "module",
        _ => "modules",
    };
    outln!("Wrote {modules} {noun} to {}", directory.display());
    Ok(())
}

/// Deletes the files in `directory` with one of `extensions` other than
/// those in `kept`.
fn remove_files(
    directory: &Path,
    extensions: &[&str],
    kept: &HashSet<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let cannot = |error: std::io::Error| format!("cannot clean `{}`: {error}", directory.display());
    for entry in fs::read_dir(directory).map_err(cannot)? {
        let path = entry.map_err(cannot)?.path();
        let output = path
            .extension()
            .is_some_and(|extension| extensions.iter().any(|wanted| extension == *wanted));
        if output && path.is_file() && !kept.contains(&path) {
            fs::remove_file(&path)
                .map_err(|error| format!("cannot delete `{}`: {error}", path.display()))?;
        }
    }
    Ok(())
}

/// Where `wire sim --vcd` writes its trace: `trace.vcd` in the build
/// directory, which it creates, or the `--file` source with the extension
/// `.vcd`.
fn trace_path(loaded: &Loaded, from: &Sources) -> Result<PathBuf, Box<dyn Error>> {
    if let Some(build) = &loaded.build {
        fs::create_dir_all(build)
            .map_err(|error| format!("cannot create `{}`: {error}", build.display()))?;
        return Ok(build.join("trace.vcd"));
    }
    match &from.file {
        Some(file) => Ok(file.with_extension("vcd")),
        None => Err("the design has no build directory to write the trace to".into()),
    }
}

/// `wire formal` on a loaded design: checks it `depth` cycles past its
/// reset, prints the report, and fails if the report does.
fn formal(
    loaded: &Loaded,
    from: &Sources,
    depth: u64,
    vcd: bool,
) -> Result<ExitCode, Box<dyn Error>> {
    let sources = &loaded.sources;
    let (btor2, trace) = formal_paths(loaded, from)?;
    let settings = formal::Settings {
        depth,
        btor2: &btor2,
        vcd: vcd.then_some(trace.as_path()),
    };
    let report = formal::check(&loaded.design, &settings)
        .map_err(|diagnostic| Rendered(diagnostic.render(sources, color::stderr())))?;
    let palette = color::stdout();
    for line in &report.lines {
        match line {
            formal::Line::Text(text) => outln!("{text}"),
            formal::Line::Diagnostic(diagnostic) => {
                out!("{}", diagnostic.render(sources, palette))
            }
            formal::Line::At(span, text) => outln!("{}", located(sources, *span, text)),
            formal::Line::Result { passed, summary } => {
                outln!("{}", formal_result(*passed, summary, palette))
            }
        }
    }
    match report.passed {
        true => Ok(ExitCode::SUCCESS),
        false => Ok(ExitCode::FAILURE),
    }
}

/// `formal result: ok. <summary>` or `formal result: FAILED. <summary>`,
/// with the verdict colored.
fn formal_result(passed: bool, summary: &str, palette: Palette) -> String {
    let verdict = match passed {
        true => palette.paint(color::OK, "ok"),
        false => palette.paint(color::FAILED, "FAILED"),
    };
    format!("formal result: {verdict}. {summary}")
}

/// Where `wire formal` writes its model and its trace: `formal.btor2` and
/// `formal.vcd` in the build directory, which it creates, or the `--file`
/// source with the extensions `.btor2` and `.formal.vcd`.
fn formal_paths(loaded: &Loaded, from: &Sources) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    if let Some(build) = &loaded.build {
        fs::create_dir_all(build)
            .map_err(|error| format!("cannot create `{}`: {error}", build.display()))?;
        return Ok((build.join("formal.btor2"), build.join("formal.vcd")));
    }
    match &from.file {
        Some(file) => Ok((
            file.with_extension("btor2"),
            file.with_extension("formal.vcd"),
        )),
        None => Err("the design has no build directory to write the model to".into()),
    }
}

/// Standard output or standard error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    Out,
    Err,
}

/// `wire sim` on a loaded design: simulates it, printing each line with
/// `print`, and renders the errors that point into the sources.
fn run_sim(
    loaded: &Loaded,
    run: Run,
    vcd: Option<&Path>,
    print: &mut dyn FnMut(Stream, String),
) -> Result<(), Box<dyn Error>> {
    let sources = &loaded.sources;
    let design = loaded
        .design
        .simulation()
        .map_err(|missing| Rendered(missing_model(&missing).render(sources, color::stderr())))?;
    simulate(&design, run, vcd, print).map_err(|error| match error {
        Failure::Sim(
            error @ (SimError::PoisonObserved { .. }
            | SimError::PoisonedAssertion { .. }
            | SimError::AssertionFailed { .. }),
        ) => {
            let rendered = sim_diagnostic(&error).render(sources, color::stderr());
            Box::new(Rendered(rendered)) as Box<dyn Error>
        }
        error => error.into(),
    })
}

/// Why `simulate` stopped early: an error of the simulator, which may need
/// the sources to render, or any other.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Sim(#[from] SimError),
    #[error("{0}")]
    Other(String),
}

/// What `wire sim` runs: `cycles` edge times after the resets it holds for
/// `reset_cycles` edges each, with the ports that `set` drives.
#[derive(Clone, Copy)]
struct Run<'a> {
    cycles: usize,
    reset_cycles: u64,
    set: &'a [Assignment],
}

/// Simulates `design` as `run` says, printing the outputs before each edge
/// time with `print`. With `vcd`, writes a trace there up to the first edge
/// not simulated.
fn simulate(
    design: &Design,
    run: Run,
    vcd: Option<&Path>,
    print: &mut dyn FnMut(Stream, String),
) -> Result<(), Failure> {
    let module = design.top();
    let mut simulator = sim::Simulator::new(design);

    for assignment in run.set {
        let Assignment {
            name,
            written,
            value,
            boolean,
        } = assignment;
        if simulator.is_reset_port(name) {
            let level = match (u8::try_from(value), boolean) {
                (Ok(0), false) => false,
                (Ok(1), false) => true,
                _ => {
                    return Err(Failure::Other(format!(
                        "`{written}` is not a level for `{name}`; use 0 or 1"
                    )));
                }
            };
            simulator.set(name, Bits::from_bool(level))?;
            continue;
        }

        let port = module
            .inputs
            .iter()
            .find(|port| port.name.as_str() == name)
            .ok_or_else(|| Failure::Other(format!("no input named `{name}`")))?;

        if *boolean && port.width != 1 {
            return Err(Failure::Other(format!(
                "`{written}` sets only an input of one bit, and `{name}` has {}",
                port.width
            )));
        }

        let (bits, fits) = input_bits(port, value);

        if !fits {
            let shown = shown(&Value::defined(bits.clone()), port.signed);
            let text = format!(
                "`{name}={written}` does not fit in {}, using {shown}",
                port_bits(port),
            );
            print(Stream::Err, warning(&text, color::stderr()));
        }
        simulator.set(name, bits)?;
    }

    let held = Held::assert(design, &mut simulator, run.reset_cycles, |reset| {
        run.set.iter().any(|assignment| assignment.name == reset)
    });

    let cannot_write =
        |path: &Path, error| Failure::Other(format!("cannot write `{}`: {error}", path.display()));
    if let Some(path) = vcd {
        simulator
            .vcd(design, path)
            .map_err(|error| cannot_write(path, error))?;
    }

    let ran = run_cycles(&mut simulator, design, held, run, vcd.is_some(), print);
    let closed = match vcd {
        Some(path) => simulator
            .close_vcd()
            .map_err(|error| cannot_write(path, error)),
        None => Ok(()),
    };
    // A failed run returns its own failure, so a write error is printed.
    if let (Err(_), Err(failure)) = (&ran, &closed) {
        print(
            Stream::Err,
            error_line(&failure.to_string(), color::stderr()),
        );
    }
    ran.and(closed)
}

/// Prints the outputs of `design`'s top module before each edge time and
/// commits the edges: those up to the release of the last reset of `held`,
/// then `run.cycles` more. Each line gives the levels of the resets of its
/// domains first. With `trace`, then runs up to the first edge not
/// simulated, where the trace ends.
fn run_cycles(
    simulator: &mut sim::Simulator,
    design: &Design,
    mut held: Held,
    run: Run,
    trace: bool,
    print: &mut dyn FnMut(Stream, String),
) -> Result<(), Failure> {
    let module = design.top();
    let mut warned = vec![false; module.outputs.len()];

    let resets = module.reset_domains();

    let mut left = run.cycles;
    while !held.is_empty() || left > 0 {
        let mut values = Vec::new();

        for (index, output) in module.outputs.iter().enumerate() {
            let value = simulator.peek(output.name.as_str())?;
            if !value.is_defined() && !warned[index] {
                let text = format!("output `{}` holds poison", output.name);
                print(Stream::Err, warning(&text, color::stderr()));
                warned[index] = true;
            }
            values.push(format!("{}={}", output.name, shown(&value, output.signed)));
        }

        let Some((time, domains)) = simulator.next_edge() else {
            print(Stream::Out, values.join(" "));
            break;
        };

        let mut levels = Vec::new();
        for &id in domains.iter().filter(|id| resets.contains(id)) {
            let Some(reset) = &design.domain(id).reset else {
                continue;
            };
            let set = run.set.iter().find(|set| set.name == reset.name.as_str());
            let high = match set {
                Some(set) => set.value == BigInt::from(1),
                None => level(reset, held.holds(id)),
            };
            levels.push(format!("{}={}", reset.name, u8::from(high)));
        }
        levels.extend(values);
        let values = levels.join(" ");

        let ticking: Vec<&str> = domains
            .iter()
            .map(|&id| design.domain(id).name.as_str())
            .collect();
        print(
            Stream::Out,
            format!("{time:>9} ps [{}]: {values}", ticking.join(", ")),
        );
        simulator.step(domains[0])?;

        if held.is_empty() {
            left -= 1;
        }
        held.committed(design, simulator, &domains);
    }

    if trace && let Some((time, _)) = simulator.next_edge() {
        simulator.run_for(time - simulator.time())?;
    }
    Ok(())
}

/// The low bits of `value` for `port`, and whether `value` fits in it.
fn input_bits(port: &Port, value: &BigInt) -> (Bits, bool) {
    (
        Bits::from_bigint(value, port.width),
        crate::bits::fits(value, port.width, port.signed),
    )
}

/// The bits of `port`, counted: `1 bit`, `8 bits`, `8 signed bits`.
fn port_bits(port: &Port) -> String {
    match (port.width, port.signed) {
        (1, false) => "1 bit".to_owned(),
        (width, false) => format!("{width} bits"),
        (width, true) => format!("{width} signed bits"),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
/// A compile error, already rendered with its source location.
struct Rendered(String);

#[cfg(test)]
mod tests {
    use crate::ir::DomainId;

    use super::*;

    fn port(width: u32, signed: bool) -> Port {
        Port {
            attributes: Vec::new(),
            name: "a".into(),
            width,
            signed,
            domain: DomainId(0),
            limits: Vec::new(),
            layout: None,
        }
    }

    #[test]
    fn inputs_wrap_and_report_whether_they_fit() {
        let input = |port: &Port, value: i128| {
            let (bits, fits) = input_bits(port, &BigInt::from(value));
            (u64::try_from(bits.to_biguint()).unwrap(), fits)
        };

        let unsigned = port(4, false);
        assert_eq!(input(&unsigned, 15), (15, true));
        assert_eq!(input(&unsigned, 16), (0, false));
        assert_eq!(input(&unsigned, -1), (15, false));

        let signed = port(4, true);
        assert_eq!(input(&signed, -8), (0b1000, true));
        assert_eq!(input(&signed, 7), (7, true));
        assert_eq!(input(&signed, 8), (0b1000, false));

        let wide = port(64, true);
        assert_eq!(input(&wide, i128::from(i64::MIN)), (1 << 63, true));
        assert_eq!(input(&wide, 1 << 63), (1 << 63, false));

        let huge = port(100, false);
        let (bits, fits) = input_bits(&huge, &(BigInt::from(1) << 99));
        assert!(fits);
        assert_eq!(bits.to_bigint(false), BigInt::from(1) << 99);
        let (bits, fits) = input_bits(&huge, &(BigInt::from(1) << 100));
        assert!(!fits);
        assert_eq!(bits, Bits::zero(100));
    }

    /// A new, empty directory for test `name`.
    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("wire-main-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn the_current_directory_adds_nothing_to_paths() {
        for current in [".", "./", "./."] {
            assert_eq!(path_prefix(Path::new(current)), PathBuf::new(), "{current}");
        }
        for other in ["sp", "./sp", "..", "/tmp/sp"] {
            assert_eq!(
                path_prefix(Path::new(other)),
                PathBuf::from(other),
                "{other}"
            );
        }
    }

    #[test]
    fn traces_go_to_the_build_directory_or_next_to_the_file() {
        let root = scratch("trace_path");
        let manifest = "[spool]
name = \"chip\"

[target.fast]
top = \"Top\"
";
        let source = "#[top]
module Top(x: bool) -> (y: bool) { y = x; }
";
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(spool::MANIFEST), manifest).unwrap();
        fs::write(root.join("src/root.wire"), source).unwrap();
        let spool = Sources {
            spool: Some(root.clone()),
            file: None,
        };
        let loaded = load(&spool, None).unwrap();
        let path = trace_path(&loaded, &spool).unwrap();
        assert_eq!(path, root.join("build/fast/trace.vcd"));
        assert!(root.join("build/fast").is_dir());

        let file = root.join("src/root.wire");
        let single = Sources {
            spool: None,
            file: Some(file.clone()),
        };
        let loaded = load(&single, None).unwrap();
        assert_eq!(
            trace_path(&loaded, &single).unwrap(),
            root.join("src/root.vcd")
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// What `wire test` prints to standard output for `from` and `run`.
    /// Checks that it exits with status 0 exactly when its result is ok.
    fn test_output(from: &Sources, run: TestRun) -> String {
        let mut text = String::new();
        let code = test(from, run, &mut |line| text.push_str(&line)).unwrap();
        let passed = text.contains("test result: ok.");
        assert_eq!(code == ExitCode::SUCCESS, passed, "{text}");
        text
    }

    /// The names of the files in `directory`, sorted.
    fn file_names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn test_traces_replace_those_of_the_last_run() {
        let root = scratch("test_traces");
        fs::create_dir_all(root.join("src/a")).unwrap();
        fs::write(root.join(spool::MANIFEST), "[spool]\nname = \"chip\"\n").unwrap();
        let tests = "#[test(cycles = 2)]
module passes() { reg n: u<4> = 0; n.next = n +% 1; assert n < 9; }
#[test(cycles = 1)]
module broken() { let x: u<4> = true; }
";
        fs::write(root.join("src/root.wire"), tests).unwrap();
        let failing = "#[test(cycles = 9)]
module fails() { reg n: u<4> = 0; n.next = n +% 1; assert n < 3; }
";
        fs::write(root.join("src/a/b.wire"), failing).unwrap();
        let traces = root.join("build/test.traces");
        fs::create_dir_all(&traces).unwrap();
        fs::write(traces.join("old.vcd"), "").unwrap();
        fs::write(traces.join("notes.txt"), "").unwrap();

        let spool = Sources {
            spool: Some(root.clone()),
            file: None,
        };
        let run = TestRun {
            filter: "",
            verilator: false,
            vcd: true,
        };
        let text = test_output(&spool, run);
        assert_eq!(
            file_names(&traces),
            ["a.b.fails.vcd", "notes.txt", "passes.vcd"]
        );
        let fails = traces.join("a.b.fails.vcd");
        assert_eq!(text.matches("trace: ").count(), 1, "{text}");
        assert!(
            text.contains(&format!("^\ntrace: {}\n", fails.display())),
            "{text}"
        );
        let end = format!(
            "Wrote 2 traces to {}\ntest result: FAILED. 1 passed; 2 failed\n",
            traces.display()
        );
        assert!(text.ends_with(&end), "{text}");
        assert!(fs::read_to_string(&fails).unwrap().ends_with("#40000\n"));

        let one = test_output(
            &spool,
            TestRun {
                filter: "passes",
                ..run
            },
        );
        assert_eq!(file_names(&traces), ["notes.txt", "passes.vcd"]);
        let end = format!(
            "Wrote 1 trace to {}\ntest result: ok. 1 passed; 0 failed\n",
            traces.display()
        );
        assert!(one.ends_with(&end), "{one}");

        let none = test_output(
            &spool,
            TestRun {
                filter: "nothing",
                ..run
            },
        );
        assert_eq!(file_names(&traces), ["notes.txt"]);
        assert!(none.starts_with(&format!("Wrote 0 traces to {}\n", traces.display())));

        let untraced = test_output(&spool, TestRun { vcd: false, ..run });
        assert!(!untraced.contains("trace: "), "{untraced}");
        assert!(!untraced.contains("Wrote"), "{untraced}");
        assert_eq!(file_names(&traces), ["notes.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_trace_that_cannot_be_written_stops_the_run() {
        let root = scratch("unwritable_traces");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(spool::MANIFEST), "[spool]\nname = \"chip\"\n").unwrap();
        let source = "#[test(cycles = 2)]
module passes() { reg n: u<4> = 0; n.next = n +% 1; assert n < 9; }
";
        fs::write(root.join("src/root.wire"), source).unwrap();
        let spool = Sources {
            spool: Some(root.clone()),
            file: None,
        };
        let run = TestRun {
            filter: "",
            verilator: false,
            vcd: true,
        };
        let traces = root.join("build/test.traces");
        let error = |run| test(&spool, run, &mut |_| {}).unwrap_err().to_string();

        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(&traces, "").unwrap();
        let message = error(run);
        let expected = format!("cannot create `{}`: ", traces.display());
        assert!(message.starts_with(&expected), "{message}");

        fs::remove_file(&traces).unwrap();
        let blocked = traces.join("passes.vcd");
        fs::create_dir_all(&blocked).unwrap();
        let message = error(run);
        let expected = format!("cannot write `{}`: ", blocked.display());
        assert!(message.starts_with(&expected), "{message}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_traces_of_a_file_go_next_to_it() {
        let root = scratch("file_test_traces");
        let file = root.join("counter.wire");
        let source = "#[test(cycles = 2)]
module counts() { reg n: u<4> = 0; n.next = n +% 1; assert n < 9; }
";
        fs::write(&file, source).unwrap();
        fs::write(root.join("counter.test.gone.vcd"), "").unwrap();
        let single = Sources {
            spool: None,
            file: Some(file),
        };
        let run = TestRun {
            filter: "",
            verilator: false,
            vcd: true,
        };
        let text = test_output(&single, run);
        assert_eq!(
            file_names(&root),
            [
                "counter.test.counts.vcd",
                "counter.test.gone.vcd",
                "counter.wire"
            ]
        );
        assert!(text.contains(&format!("Wrote 1 trace to {}\n", root.display())));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_traces_are_named_after_the_test() {
        let spool = Traces {
            directory: PathBuf::from("build/test.traces"),
            file: None,
        };
        assert_eq!(
            spool.path("a::b::counts"),
            Path::new("build/test.traces/a.b.counts.vcd")
        );
        assert_eq!(spool.shown(), "build/test.traces");

        let file = Traces {
            directory: PathBuf::new(),
            file: Some(PathBuf::from("counter.wire")),
        };
        assert_eq!(file.path("counts"), Path::new("counter.test.counts.vcd"));
        assert_eq!(file.shown(), ".");
    }

    #[test]
    fn targets_pick_the_top_module_and_build_directory() {
        let root = scratch("targets");
        let manifest = "[spool]
name = \"chip\"
default = \"narrow\"

[target.narrow]
top = \"Core::<4>\"

[target.wide]
top = \"Core::<WIDE>\"
";
        let source = "const WIDE: uint = 16;
module Core<const W: uint>(x: u<W>) -> (y: u<W>) { y = x; }
#[top]
module Other(x: bool) -> (y: bool) { y = x; }
";
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(spool::MANIFEST), manifest).unwrap();
        fs::write(root.join("src/root.wire"), source).unwrap();
        let spool = Sources {
            spool: Some(root.clone()),
            file: None,
        };

        let loaded = load(&spool, None).unwrap();
        assert_eq!(loaded.design.top().inputs[0].width, 4);
        assert_eq!(loaded.build, Some(root.join("build/narrow")));

        let loaded = load(&spool, Some("wide")).unwrap();
        assert_eq!(loaded.design.top().inputs[0].width, 16);
        assert_eq!(loaded.build, Some(root.join("build/wide")));

        let error = load(&spool, Some("big")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "no target named `big`: the spool's targets are `narrow`, `wide`"
        );

        // A spool without targets builds `#[top]` into a directory named after it.
        fs::write(root.join(spool::MANIFEST), "[spool]\nname = \"chip\"\n").unwrap();
        let loaded = load(&spool, None).unwrap();
        assert_eq!(loaded.design.top().name.as_str(), "Other");
        assert_eq!(loaded.build, Some(root.join("build/chip")));

        let file = Sources {
            spool: None,
            file: Some(root.join("src/root.wire")),
        };
        let loaded = load(&file, None).unwrap();
        assert_eq!(loaded.design.top().name.as_str(), "Other");
        assert_eq!(loaded.build, None);
        let error = load(&file, Some("wide")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`--target` cannot be combined with `--file`, which has no targets"
        );
        let both = Sources {
            spool: Some(root.clone()),
            file: Some(root.join("src/root.wire")),
        };
        let error = load(&both, Some("wide")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`--spool` and `--file` cannot be combined"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn targets_name_their_top_modules() {
        let root = scratch("top-names");
        let manifest = "[spool]
name = \"chip\"
default = \"narrow\"

[target.narrow]
top = \"Core::<4>\"
name = \"core_narrow\"

[target.wide]
top = \"Core::<16>\"
name = \"core_wide\"

[target.plain]
top = \"Core::<8>\"

[target.clash]
top = \"Core::<8>\"
name = \"Inv\"
";
        let source = "module Inv(x: bool) -> (y: bool) { y = !x; }
module Core<const W: uint>(x: u<W>) -> (y: u<W>, z: bool) {
    y = x;
    z = Inv(x[0]);
}
";
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(spool::MANIFEST), manifest).unwrap();
        fs::write(root.join("src/root.wire"), source).unwrap();
        let spool = Sources {
            spool: Some(root.clone()),
            file: None,
        };

        // Each target's top module, in its own build directory, under its name.
        for (target, name, width) in [
            ("narrow", "core_narrow", 4),
            ("wide", "core_wide", 16),
            ("plain", "Core", 8),
        ] {
            let loaded = load(&spool, Some(target)).unwrap();
            assert_eq!(loaded.design.top().name.as_str(), name);
            assert_eq!(loaded.design.top().inputs[0].width, width);
            emit(&loaded.design, None, loaded.build.as_deref()).unwrap();
            let build = root.join("build").join(target);
            let mut files: Vec<String> = fs::read_dir(&build)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            let mut expected = [format!("{name}.v"), "Inv.v".to_owned()];
            files.sort();
            expected.sort();
            assert_eq!(files, expected);
            let text = fs::read_to_string(build.join(format!("{name}.v"))).unwrap();
            assert!(text.contains(&format!("module {name} (")), "{text}");
        }

        // `wire check` and `wire verilog` both report a name another module takes.
        let error = load(&spool, Some("clash")).unwrap_err().to_string();
        assert!(
            error.contains("error[DuplicateName]: `Inv` is defined more than once"),
            "{error}"
        );
        assert!(error.contains("wire.toml:18:8"), "{error}");
        let diagnostics = check_texts(&spool, Some("clash")).unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert!(
            diagnostics[0].contains("DuplicateName"),
            "{}",
            diagnostics[0]
        );

        // `--top-name` names the top module of a single file only.
        let error = load_named(&spool, None, Some("core")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`--top-name` needs `--file`: in a spool, give the top module's name with the key \
             `name` of its target in `wire.toml`"
        );
        let file = root.join("single.wire");
        let defaulted = source.replace(
            "module Core<const W: uint>",
            "#[top]\nmodule Core<const W: uint = 2>",
        );
        fs::write(&file, defaulted).unwrap();
        let single = Sources {
            spool: None,
            file: Some(file),
        };
        let loaded = load(&single, None).unwrap();
        assert_eq!(loaded.design.top().name.as_str(), "Core");
        let loaded = load_named(&single, None, Some("core_2")).unwrap();
        assert_eq!(loaded.design.top().name.as_str(), "core_2");
        let error = load_named(&single, None, Some("wire")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`--top-name`: `wire` is a Verilog keyword"
        );
        let error = load_named(&single, None, Some("randomize")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`--top-name`: `randomize` is a reserved name"
        );
        let error = load_named(&single, None, Some("a.b")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`--top-name`: `a.b` is not a Verilog identifier"
        );
        let error = load_named(&single, None, Some("Inv"))
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("error[DuplicateName]: `Inv` is defined more than once"),
            "{error}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fmt_rewrites_the_spool_and_check_changes_nothing() {
        let root = scratch("fmt");
        fs::create_dir_all(root.join("src/sub")).unwrap();
        fs::write(root.join("wire.toml"), "[spool]\nname = \"chip\"\n").unwrap();
        let messy = "const  A: uint=1;";
        let tidy = "const A: uint = 1;\n";
        let broken = "const B: uint = ;\n";
        fs::write(root.join("src/root.wire"), messy).unwrap();
        fs::write(root.join("src/sub.wire"), tidy).unwrap();
        fs::write(root.join("src/sub/deep.wire"), messy).unwrap();
        fs::write(root.join("notes.wire"), messy).unwrap();
        let sources = Sources {
            spool: Some(root.clone()),
            file: None,
        };
        let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();

        assert_eq!(fmt(&sources, true).unwrap(), ExitCode::FAILURE);
        assert_eq!(read("src/root.wire"), messy);
        assert_eq!(fmt(&sources, false).unwrap(), ExitCode::SUCCESS);
        assert_eq!(read("src/root.wire"), tidy);
        assert_eq!(read("src/sub/deep.wire"), tidy);
        assert_eq!(read("notes.wire"), messy, "only the spool's sources");
        assert_eq!(fmt(&sources, true).unwrap(), ExitCode::SUCCESS);

        // A file that does not parse stays as it is, and the others are
        // still formatted.
        fs::write(root.join("src/sub.wire"), broken).unwrap();
        fs::write(root.join("src/root.wire"), messy).unwrap();
        assert_eq!(fmt(&sources, false).unwrap(), ExitCode::FAILURE);
        assert_eq!(read("src/sub.wire"), broken);
        assert_eq!(read("src/root.wire"), tidy);

        // So does a file that cannot be read.
        fs::write(root.join("src/sub.wire"), [0xff, 0xfe]).unwrap();
        fs::write(root.join("src/sub/deep.wire"), messy).unwrap();
        assert_eq!(fmt(&sources, false).unwrap(), ExitCode::FAILURE);
        assert_eq!(read("src/sub/deep.wire"), tidy);

        let file = Sources {
            spool: None,
            file: Some(root.join("notes.wire")),
        };
        assert_eq!(fmt(&file, false).unwrap(), ExitCode::SUCCESS);
        assert_eq!(read("notes.wire"), tidy);
        let _ = fs::remove_dir_all(&root);
    }

    /// The text of each diagnostic `wire check` prints.
    fn check_texts(from: &Sources, target: Option<&str>) -> Result<Vec<String>, Box<dyn Error>> {
        let diagnostics = check_diagnostics(from, target)?;
        Ok(diagnostics.into_iter().map(|(_, text)| text).collect())
    }

    #[test]
    fn the_commands_that_elaborate_get_the_warnings() {
        let root = scratch("warnings");
        let file = root.join("warnings.wire");
        let sources = Sources {
            spool: None,
            file: Some(file.clone()),
        };
        let unread = "#[top]
module Top(x: u<4>, z: u<4>) -> (y: u<4>) { y = x; }
#[test(cycles = 1)]
module counts() { let spare: u<4> = 3; }
";
        fs::write(&file, unread).unwrap();
        let (spool, map) = read(&sources).unwrap();
        let compiled = compile_spool(&spool, &map, None, None);
        assert!(compiled.result.is_ok());
        let messages: Vec<String> = compiled.warnings.into_iter().map(|w| w.message).collect();
        assert_eq!(messages, ["input `z` is never read"]);
        let tests = source_tests(&spool_sources(&spool, &map), "").unwrap();
        let messages: Vec<String> = tests.warnings.into_iter().map(|w| w.message).collect();
        assert_eq!(messages, ["`spare` is never read"]);

        // A command that fails prints the warnings of the instances
        // without errors with the errors.
        let broken = "module A(x: u<4>, z: u<4>) -> (y: u<4>) { y = x; }
module B() -> (y: u<4>) { y = 99; }
#[top]
module Top(x: u<4>) -> (y: u<4>, v: u<4>) { y = A(x: x, z: x); v = B(); }
";
        fs::write(&file, broken).unwrap();
        let error = load(&sources, None).unwrap_err().to_string();
        assert!(error.contains("error[ValueOutOfRange]"), "{error}");
        assert!(
            error.contains("warning[UnusedSignal]: input `z`"),
            "{error}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn check_reports_the_top_module_and_the_tests() {
        let root = scratch("check");
        let file = root.join("check.wire");
        let sources = Sources {
            spool: None,
            file: Some(file.clone()),
        };
        let top = "#[top]
module Top(x: u<4>) -> (y: u<4>) { y = x; }
";
        fs::write(&file, top).unwrap();
        assert!(check_texts(&sources, None).unwrap().is_empty());

        // A test that fails to elaborate is reported though the top elaborates.
        let broken_test = "#[test(cycles = 2)]
module bad() { let x: u<4> = 300; }
";
        fs::write(&file, format!("{top}{broken_test}")).unwrap();
        let diagnostics = check_texts(&sources, None).unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert!(
            diagnostics[0].contains("error[ValueOutOfRange]"),
            "{}",
            diagnostics[0]
        );

        // A warning is reported, but is no error.
        let unread = "#[top]
module Top(x: u<4>, z: u<4>) -> (y: u<4>) { y = x; }
";
        fs::write(&file, unread).unwrap();
        let diagnostics = check_diagnostics(&sources, None).unwrap();
        assert_eq!(diagnostics.len(), 1);
        let (error, text) = &diagnostics[0];
        assert!(
            !error && text.contains("warning[UnusedSignal]: input `z`"),
            "{text}"
        );

        // An error both find is reported once.
        let shared = "use nowhere::Thing;
#[top]
module Top() -> (y: u<4>) { y = 1; }
#[test(cycles = 2)]
module counts() {}
";
        fs::write(&file, shared).unwrap();
        let diagnostics = check_texts(&sources, None).unwrap();
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(
            diagnostics[0].contains("error[UnresolvedImport]"),
            "{}",
            diagnostics[0]
        );

        // An error in the top module that a test instantiates is reported
        // once, as the top module's.
        let instantiated = "#[top]
module Top(x: u<4>) -> (y: u<4>) { let z: u<4> = 300; y = x ^ z; }
#[test(cycles = 2)]
module uses_top() { let t = Top(x: 1); }
";
        fs::write(&file, instantiated).unwrap();
        let diagnostics = check_texts(&sources, None).unwrap();
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(
            !diagnostics[0].contains("instantiated here"),
            "{}",
            diagnostics[0]
        );

        // Every error is reported, sorted by position: here a module that
        // nothing instantiates comes before the top module, whose error is
        // found first.
        let several = "module Unused(x: u<4>) -> (y: u<4>) { y = missing; }
#[top]
module Top(x: u<4>) -> (y: u<4>) { let z: u<4> = 300; y = x ^ z; }
#[test(cycles = 2)]
module bad() { let t: u<4> = 400; }
";
        fs::write(&file, several).unwrap();
        let diagnostics = check_texts(&sources, None).unwrap();
        let kinds: Vec<&str> = diagnostics
            .iter()
            .map(|text| {
                let start = text.find("error[").expect("an error kind") + "error[".len();
                &text[start..start + text[start..].find(']').expect("a closed kind")]
            })
            .collect();
        assert_eq!(
            kinds,
            ["UnknownName", "ValueOutOfRange", "ValueOutOfRange"],
            "{diagnostics:?}"
        );
        assert!(
            diagnostics[0].contains("check.wire:1:"),
            "{}",
            diagnostics[0]
        );
        assert!(
            diagnostics[2].contains("check.wire:5:"),
            "{}",
            diagnostics[2]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_build_directory_loses_only_its_verilog() {
        let root = scratch("build");
        let build = root.join("build/t");
        fs::create_dir_all(build.join("sub.v")).unwrap();
        fs::write(build.join("Gone.v"), "").unwrap();
        fs::write(build.join("notes.txt"), "").unwrap();
        let design = crate::compile::compile(
            crate::source::SourceId::new(0),
            "module Top(x: bool) -> (y: bool) { y = x; }",
        )
        .unwrap();

        emit(&design, None, Some(&build)).unwrap();
        let mut names: Vec<String> = fs::read_dir(&build)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["Top.v", "notes.txt", "sub.v"]);

        // `--out DIR` deletes nothing.
        let out = root.join("out");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("Kept.v"), "").unwrap();
        emit(&design, Some(&out), Some(&build)).unwrap();
        assert!(out.join("Kept.v").is_file() && out.join("Top.v").is_file());

        // A memory file is written beside its module, and a stale one goes.
        let words: Vec<String> = (0..512).map(|word| word.to_string()).collect();
        let rom = crate::compile::compile(
            crate::source::SourceId::new(0),
            &format!(
                "module Top(a: u<9>) -> (q: u<9>) {{
                    #[read(async)]
                    mem rom: [u<9>; 512] = [{}];
                    q = rom.read(a);
                }}",
                words.join(", ")
            ),
        )
        .unwrap();
        fs::write(build.join("Top.old.mem"), "").unwrap();
        emit(&rom, None, Some(&build)).unwrap();
        assert!(build.join("Top.rom.mem").is_file());
        assert!(!build.join("Top.old.mem").exists());
        emit(&design, None, Some(&build)).unwrap();
        assert!(!build.join("Top.rom.mem").exists() && build.join("notes.txt").is_file());

        // `--out -` prints and writes nothing.
        fs::remove_file(build.join("Top.v")).unwrap();
        emit(&design, Some(Path::new("-")), Some(&build)).unwrap();
        assert!(!build.join("Top.v").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_run_still_ends_its_trace() {
        let root = scratch("vcd_failure");
        let path = root.join("trace.vcd");
        let design = crate::compile::compile(
            crate::source::SourceId::new(0),
            "domain D { clock: clk, period_ps: 10 }
            module Top() -> (q: u<2>) @D {
                reg r: u<2> = 0;
                r.next = r +% 1;
                assert r != 2;
                q = r;
            }",
        )
        .unwrap();
        let ran = simulate(&design, run(5, 1, &[]), Some(&path), &mut |_, _| {});
        assert!(
            matches!(ran, Err(Failure::Sim(SimError::AssertionFailed { .. }))),
            "{ran:?}"
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with("#20\n"), "{text}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sim_traces_up_to_the_first_edge_it_does_not_simulate() {
        let root = scratch("vcd");
        let path = root.join("trace.vcd");
        let design = crate::compile::compile(
            crate::source::SourceId::new(0),
            "domain D { clock: clk, period_ps: 10 }
            module Top() -> (q: bool) @D { reg r: bool = false; r.next = !r; q = r; }",
        )
        .unwrap();
        simulate(&design, run(2, 1, &[]), Some(&path), &mut |_, _| {}).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with("#10\n1!\n0\"\n0#\n#15\n0!\n#20\n"), "{text}");
        let _ = fs::remove_dir_all(&root);
    }

    fn run(cycles: usize, reset_cycles: u64, set: &[Assignment]) -> Run<'_> {
        Run {
            cycles,
            reset_cycles,
            set,
        }
    }

    /// What `wire sim` prints to standard output for `source` and `run`.
    fn transcript(source: &str, run: Run) -> Vec<String> {
        let design = crate::compile::compile(crate::source::SourceId::new(0), source).unwrap();
        let mut lines = Vec::new();
        let mut print = |stream, line: String| {
            if matches!(stream, Stream::Out) {
                lines.push(line.trim_start().to_string());
            }
        };
        simulate(&design, run, None, &mut print).unwrap();
        lines
    }

    fn set(name: &str, value: u8) -> Assignment {
        Assignment {
            name: name.to_string(),
            written: value.to_string(),
            value: BigInt::from(value),
            boolean: false,
        }
    }

    #[test]
    fn set_takes_integer_literals_and_bools() {
        let value = |text: &str| {
            let assignment: Assignment = text.parse().unwrap();
            (assignment.value, assignment.boolean)
        };
        assert_eq!(value("a=31"), (BigInt::from(31), false));
        assert_eq!(value("a=0x1f"), (BigInt::from(31), false));
        assert_eq!(value("a=0b1_0000"), (BigInt::from(16), false));
        assert_eq!(value("a=0o17"), (BigInt::from(15), false));
        assert_eq!(value("a=-3"), (BigInt::from(-3), false));
        assert_eq!(value("b=true"), (BigInt::from(1), true));
        assert_eq!(value("b=false"), (BigInt::from(0), true));

        for text in ["a=", "a=0x", "a=12abc", "a=1 2", "a=x", "a=--1", "a=0b1?"] {
            let error = text.parse::<Assignment>().unwrap_err();
            assert!(
                error.contains("is not an integer, `true` or `false` (port `a`)"),
                "{error}"
            );
        }
    }

    #[test]
    fn set_fits_a_value_to_its_input() {
        let source = "module Top(a: s<8>, b: bool) -> (y: s<8>) { y = if b { a } else { 0 }; }";
        let design = crate::compile::compile(crate::source::SourceId::new(0), source).unwrap();
        let printed = |set: &[&str]| {
            let set: Vec<Assignment> = set.iter().map(|text| text.parse().unwrap()).collect();
            let mut lines = Vec::new();
            let mut print = |_, line: String| lines.push(line.trim_start().to_string());
            let result = simulate(&design, run(1, 1, &set), None, &mut print);
            (lines, result.map_err(|failure| failure.to_string()))
        };

        let (lines, result) = printed(&["a=-0x10", "b=true"]);
        assert_eq!(lines, ["y=-16"]);
        assert!(result.is_ok());

        let (lines, _) = printed(&["a=200", "b=2"]);
        assert_eq!(
            lines,
            [
                "warning: `a=200` does not fit in 8 signed bits, using -56",
                "warning: `b=2` does not fit in 1 bit, using 0",
                "y=0",
            ]
        );

        let (_, result) = printed(&["a=true"]);
        assert_eq!(
            result.unwrap_err(),
            "`true` sets only an input of one bit, and `a` has 8"
        );
    }

    /// `count` resets. `writes` counts every edge, in reset or not.
    const RESETTABLE: &str = "domain D { clock: clk, reset: rst sync high, period_ps: 10 }
        module Top() -> (count: u<4>, writes: u<4>) @D {
            reg c: u<4> = 0;
            c.next = c +% 1;
            count = c;

            #[read(async)]
            mem m: [u<4>; 2] = [0; 2];
            let now = m.read(0);
            m.write(0, now +% 1);
            writes = now;
        }";

    #[test]
    fn sim_holds_each_reset_before_the_cycles_it_counts() {
        assert_eq!(
            transcript(RESETTABLE, run(2, 1, &[])),
            [
                "0 ps [D]: rst=1 count=0 writes=0",
                "10 ps [D]: rst=0 count=0 writes=1",
                "20 ps [D]: rst=0 count=1 writes=2",
            ]
        );
        assert_eq!(
            transcript(RESETTABLE, run(1, 3, &[])),
            [
                "0 ps [D]: rst=1 count=0 writes=0",
                "10 ps [D]: rst=1 count=0 writes=1",
                "20 ps [D]: rst=1 count=0 writes=2",
                "30 ps [D]: rst=0 count=0 writes=3",
            ]
        );
    }

    #[test]
    fn sim_without_reset_cycles_asserts_no_reset() {
        assert_eq!(
            transcript(RESETTABLE, run(2, 0, &[])),
            [
                "0 ps [D]: rst=0 count=0 writes=0",
                "10 ps [D]: rst=0 count=1 writes=1"
            ]
        );
    }

    #[test]
    fn sim_leaves_a_reset_that_is_set_at_its_level() {
        assert_eq!(
            transcript(RESETTABLE, run(2, 1, &[set("rst", 0)])),
            [
                "0 ps [D]: rst=0 count=0 writes=0",
                "10 ps [D]: rst=0 count=1 writes=1"
            ]
        );
        assert_eq!(
            transcript(RESETTABLE, run(2, 1, &[set("rst", 1)])),
            [
                "0 ps [D]: rst=1 count=0 writes=0",
                "10 ps [D]: rst=1 count=0 writes=1"
            ]
        );
    }

    #[test]
    fn sim_releases_each_reset_after_edges_of_its_own_domain() {
        let source = "domain Fast { clock: fclk, reset: frst sync high, period_ps: 10 }
            domain Slow { clock: sclk, reset: srst sync high, period_ps: 30 }
            module Top() -> (f: u<4> @Fast, s: u<4> @Slow) {
                reg a: u<4> @Fast = 0;
                a.next = a +% 1;
                f = a;
                reg b: u<4> @Slow = 0;
                b.next = b +% 1;
                s = b;
            }";
        assert_eq!(
            transcript(source, run(2, 2, &[])),
            [
                "0 ps [Fast, Slow]: frst=1 srst=1 f=0 s=0",
                "10 ps [Fast]: frst=1 f=0 s=0",
                "20 ps [Fast]: frst=0 f=0 s=0",
                "30 ps [Fast, Slow]: frst=0 srst=1 f=1 s=0",
                "40 ps [Fast]: frst=0 f=2 s=0",
                "50 ps [Fast]: frst=0 f=3 s=0",
            ]
        );
    }

    #[test]
    fn sim_asserts_an_active_low_reset_at_0() {
        let source = "domain D { clock: clk, reset: rst_n async low, init: unknown, period_ps: 10 }
            module Top() -> (count: u<4>) @D {
                reg c: u<4> = 5;
                c.next = c +% 1;
                count = c;
            }";
        assert_eq!(
            transcript(source, run(2, 1, &[])),
            [
                "0 ps [D]: rst_n=0 count=5",
                "10 ps [D]: rst_n=1 count=5",
                "20 ps [D]: rst_n=1 count=6"
            ]
        );
        assert_eq!(
            transcript(source, run(1, 0, &[])),
            ["0 ps [D]: rst_n=1 count=x"]
        );
    }

    #[test]
    fn sim_of_a_design_without_a_clock_prints_its_outputs_once() {
        let source = "module Top(a: u<4>) -> (b: u<4>) { b = a; }";
        assert_eq!(transcript(source, run(3, 1, &[])), ["b=0"]);
    }

    #[test]
    fn sim_resets_for_one_edge_unless_told() {
        let cycles = |words: &[&str]| match command().run_inner(words).unwrap() {
            Command::Sim { reset_cycles, .. } => reset_cycles,
            _ => unreachable!("the command is `sim`"),
        };
        assert_eq!(cycles(&["sim"]), 1);
        assert_eq!(cycles(&["sim", "--reset-cycles", "0"]), 0);
    }

    #[test]
    fn poison_is_shown_as_x() {
        let partly = Value {
            bits: Bits::from_u64(0b1000, 4),
            poison: Bits::from_u64(0b0101, 4),
        };
        assert_eq!(shown(&partly, false), "0b1x0x");
        assert_eq!(shown(&Value::poison(4), false), "x");
        assert_eq!(
            shown(&Value::defined(Bits::from_u64(0b1111, 4)), true),
            "-1"
        );
    }

    #[test]
    fn version_is_a_command_and_a_hidden_flag() {
        let parsed = command().run_inner(&["version"]).unwrap();
        assert!(matches!(parsed, Command::Version));
        let long = command().run_inner(&["--version"]).unwrap();
        assert!(matches!(long, Command::VersionFlag));
        let short = command().run_inner(&["-V"]).unwrap();
        assert!(matches!(short, Command::VersionFlag));
        assert!(command().run_inner(&["sim", "--version"]).is_err());

        let usage = command()
            .run_inner(&["--help"])
            .unwrap_err()
            .unwrap_stdout();
        assert!(!usage.contains("--version"), "{usage}");
        assert!(!candidates(&["-"]).contains("--version"));
    }

    /// What bpaf prints for `words`.
    fn printed(words: &[&str]) -> String {
        command().run_inner(words).unwrap_err().unwrap_stdout()
    }

    #[test]
    fn help_prints_what_help_flags_print() {
        assert_eq!(printed(&help_words(None)), printed(&["--help"]));
        assert_eq!(
            printed(&help_words(Some("sim"))),
            printed(&["sim", "--help"])
        );
        assert!(printed(&["--help"]).contains("help"));

        let parsed = command().run_inner(&["help", "sim"]).unwrap();
        assert!(matches!(parsed, Command::Help { command: Some(name) } if name == "sim"));
        let parsed = command().run_inner(&["help"]).unwrap();
        assert!(matches!(parsed, Command::Help { command: None }));

        let error = command().run_inner(&["help", "simulate"]).unwrap_err();
        assert_eq!(
            error.unwrap_stderr(),
            "couldn't parse `simulate`: `simulate` is not a command"
        );
    }

    #[test]
    fn every_command_can_be_described() {
        for name in COMMANDS {
            let usage = printed(&help_words(Some(name)));
            assert!(usage.contains("Usage:"), "{name}: {usage}");
        }
        let names = candidates(&["help", "ve"]);
        assert!(names.contains("\nverilog\t"), "{names}");
        assert!(names.contains("\nversion\t"), "{names}");
        assert!(!names.contains("\nsim\t"), "{names}");
    }

    #[test]
    fn completions_takes_bash_zsh_or_fish() {
        let parsed = command().run_inner(&["completions", "zsh"]).unwrap();
        assert!(matches!(parsed, Command::Completions { shell: Shell::Zsh }));

        let error = command().run_inner(&["completions", "elvish"]).unwrap_err();
        assert_eq!(
            error.unwrap_stderr(),
            "couldn't parse `elvish`: `elvish` is not bash, zsh or fish"
        );
    }

    #[test]
    fn commands_that_print_diagnostics_take_color() {
        for name in ["check", "fmt", "verilog", "sim", "formal", "test"] {
            let parsed = command().run_inner(Args::from(&[name][..])).unwrap();
            assert_eq!(parsed.color(), When::Auto, "{name}");
            let words = [name, "--color", "never"];
            let parsed = command().run_inner(Args::from(&words[..])).unwrap();
            assert_eq!(parsed.color(), When::Never, "{name}");
        }
        let parsed = command()
            .run_inner(&["check", "--color", "always"])
            .unwrap();
        assert_eq!(parsed.color(), When::Always);
        assert_eq!(command().run_inner(&["lsp"]).unwrap().color(), When::Never);
        assert!(command().run_inner(&["lsp", "--color", "always"]).is_err());

        let error = command()
            .run_inner(&["check", "--color", "sometimes"])
            .unwrap_err();
        assert_eq!(
            error.unwrap_stderr(),
            "couldn't parse `sometimes`: `sometimes` is not auto, always or never"
        );

        let names = candidates(&["check", "--color", "a"]);
        assert!(names.contains("\nauto"), "{names}");
        assert!(names.contains("\nalways"), "{names}");
        assert!(!names.contains("\nnever"), "{names}");
    }

    #[test]
    fn colors_formal_results() {
        let on = Palette { on: true };
        assert_eq!(
            formal_result(true, "nothing to check", on),
            "formal result: \x1b[32mok\x1b[0m. nothing to check"
        );
        assert_eq!(
            formal_result(false, "counterexample in cycle 3", on),
            "formal result: \x1b[31mFAILED\x1b[0m. counterexample in cycle 3"
        );
        assert_eq!(
            formal_result(true, "nothing to check", Palette::default()),
            "formal result: ok. nothing to check"
        );
    }

    /// The candidates for the last of `words`, in bpaf's test format: one
    /// line per candidate, then a blank line, then the shell hints.
    fn candidates(words: &[&str]) -> String {
        match command().run_inner(Args::from(words).set_comp(0)) {
            Err(bpaf::ParseFailure::Completion(text)) => text,
            other => panic!("not a completion: {other:?}"),
        }
    }

    #[test]
    fn commands_options_and_shells_complete() {
        assert_eq!(candidates(&["ch"]), "check");
        assert_eq!(candidates(&["check", "--fi"]), "--file");
        assert_eq!(candidates(&["completions", "z"]), "zsh");

        let shells = candidates(&["completions", ""]);
        for shell in ["bash", "zsh", "fish"] {
            assert!(shells.contains(&format!("\n{shell}\t")), "{shells}");
        }
    }

    #[test]
    fn paths_get_shell_hints() {
        let file = candidates(&["sim", "--file", ""]);
        assert!(
            file.ends_with("File { mask: Some(\"*.wire\") }\n"),
            "{file}"
        );

        for words in [
            &["check", "--spool", ""][..],
            &["verilog", "--out", ""],
            &["new", ""],
            &["init", ""],
        ] {
            let directory = candidates(words);
            assert!(directory.contains("_filedir -d"), "{words:?}: {directory}");
            assert!(
                directory.contains("zsh: \"_files -/\""),
                "{words:?}: {directory}"
            );
        }
    }

    #[test]
    fn fish_paths_list_the_directory_typed() {
        let root = scratch("listed_paths");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        for file in ["a.wire", "b.txt", ".c.wire", "src/d.wire"] {
            fs::write(root.join(file), "").unwrap();
        }
        let wire: fn(&Path) -> bool = |path| path.extension().is_some_and(|e| e == "wire");
        let list = |typed: &str, keep| listed_paths(typed, &root, Some(&root), keep);

        assert_eq!(list("", wire), ["a.wire", "src/"]);
        assert_eq!(list("s", wire), ["src/"]);
        assert_eq!(list("src/", wire), ["src/d.wire"]);
        assert_eq!(list(".", wire), [".c.wire", ".git/"]);
        assert_eq!(list("~/", wire), ["~/a.wire", "~/src/"]);
        assert_eq!(list("", |_| false), ["src/"]);
        assert!(list("missing/", wire).is_empty());

        let absolute = format!("{}/s", root.display());
        let listed = listed_paths(&absolute, Path::new("/"), None, wire);
        assert_eq!(listed, [format!("{}/src/", root.display())]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn targets_come_from_the_spool_the_command_line_names() {
        let root = scratch("target_names");
        let chip = root.join("chip");
        fs::create_dir_all(chip.join("src")).unwrap();
        let manifest = "[spool]\nname = \"chip\"\ndefault = \"small\"\n\n\
            [target.small]\ntop = \"Top\"\n\n[target.big]\ntop = \"Top\"\n";
        fs::write(chip.join("wire.toml"), manifest).unwrap();
        fs::create_dir_all(root.join("broken")).unwrap();
        fs::write(root.join("broken/wire.toml"), "[spool]\n").unwrap();
        let names = |line: &str, current: &Path| {
            let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            target_names(&words, current)
        };

        assert_eq!(names("check", &chip.join("src")), ["big", "small"]);
        assert_eq!(names("sim --spool chip", &root), ["big", "small"]);
        assert_eq!(names("sim --spool=chip", &root), ["big", "small"]);
        assert!(names("check --file a.wire", &chip).is_empty());
        assert!(names("check --file=a.wire", &chip).is_empty());
        assert!(names("check", &root).is_empty());
        assert!(names("check --spool broken", &root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
