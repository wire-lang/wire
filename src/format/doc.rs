//! Documents that lay themselves out in a width: a group prints on one line
//! when it fits, and breaks each of its lines otherwise.

/// How the lines of a group print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flat,
    Break,
}

#[derive(Debug, Clone)]
pub enum Doc {
    Nil,
    /// Code text, without line breaks.
    Text(String),
    Concat(Vec<Doc>),
    /// Lines that break together. `broken` is set when the group holds a
    /// line that always breaks.
    Group {
        doc: Box<Doc>,
        broken: bool,
    },
    /// Lines inside break one level deeper.
    Indent(Box<Doc>),
    /// A space, or a line break.
    Line,
    /// Nothing, or a line break.
    SoftLine,
    /// A line break in every group around it.
    HardLine,
    /// Printed only where the group around it breaks. Its line breaks do not
    /// break the group.
    IfBreak(Box<Doc>),
    /// A comment that has code after it on its line. It may span lines.
    Comment(String),
    /// A comment on lines of its own, after a line break if the line has text.
    OwnLineComment(String),
    /// A comment at the end of the current line, one space after its text.
    TrailingComment(String),
    /// The first layout flat if it fits, else the second if what precedes
    /// its first line break fits, else the first broken.
    Choice(Box<Doc>, Box<Doc>),
}

pub fn text(text: impl Into<String>) -> Doc {
    Doc::Text(text.into())
}

pub fn concat(docs: Vec<Doc>) -> Doc {
    Doc::Concat(docs)
}

pub fn group(doc: Doc) -> Doc {
    Doc::Group {
        doc: Box::new(doc),
        broken: false,
    }
}

pub fn indent(doc: Doc) -> Doc {
    Doc::Indent(Box::new(doc))
}

pub fn if_break(doc: Doc) -> Doc {
    Doc::IfBreak(Box::new(doc))
}

/// `doc` with its outermost group broken.
pub fn expanded(doc: Doc) -> Doc {
    match doc {
        Doc::Group { doc, .. } => Doc::Group { doc, broken: true },
        Doc::Concat(docs) => {
            let mut found = false;
            let docs = docs
                .into_iter()
                .map(|doc| match (found, &doc) {
                    (false, Doc::Group { .. } | Doc::Concat(_)) => {
                        let doc = expanded(doc);
                        found = doc.has_broken_group();
                        doc
                    }
                    _ => doc,
                })
                .collect();
            Doc::Concat(docs)
        }
        doc => doc,
    }
}

impl Doc {
    fn has_broken_group(&self) -> bool {
        match self {
            Doc::Group { broken, .. } => *broken,
            Doc::Concat(docs) => docs.iter().any(Doc::has_broken_group),
            _ => false,
        }
    }

    /// Marks every group that holds a line that always breaks. Returns
    /// whether `self` holds one.
    fn propagate(&mut self) -> bool {
        match self {
            Doc::Nil | Doc::Text(_) | Doc::Line | Doc::SoftLine => false,
            Doc::Comment(text) => text.contains('\n'),
            Doc::HardLine | Doc::OwnLineComment(_) | Doc::TrailingComment(_) => true,
            Doc::Concat(docs) => propagate_all(docs),
            Doc::Group { doc, broken } => {
                let hard = doc.propagate();
                *broken |= hard;
                hard
            }
            Doc::Indent(doc) => doc.propagate(),
            Doc::IfBreak(doc) => {
                doc.propagate();
                false
            }
            Doc::Choice(first, second) => {
                second.propagate();
                first.propagate()
            }
        }
    }
}

/// What the printer does next: print a doc at an indentation level, in a
/// mode.
#[derive(Clone, Copy)]
struct Command<'d>(usize, Mode, &'d Doc);

/// `doc` laid out in `width` columns, ending with one line break unless it
/// is empty.
pub fn print(mut doc: Doc, width: usize) -> String {
    doc.propagate();
    let mut printer = Printer::default();
    let mut stack = vec![Command(0, Mode::Break, &doc)];

    while let Some(command) = stack.pop() {
        let Command(level, mode, doc) = command;
        let remaining = |printer: &Printer| {
            let column = match printer.pending {
                true => level,
                false => printer.column,
            };
            width as isize - column as isize
        };
        match doc {
            Doc::Nil => {}
            Doc::Text(text) => printer.write(level, text),
            Doc::Concat(docs) => {
                stack.extend(docs.iter().rev().map(|doc| Command(level, mode, doc)))
            }
            Doc::Group { doc, broken } => {
                let mode = match (mode, broken) {
                    (Mode::Flat, _) => Mode::Flat,
                    (Mode::Break, true) => Mode::Break,
                    (Mode::Break, false) => {
                        let next = Command(level, Mode::Flat, doc);
                        match fits(next, &stack, remaining(&printer)) {
                            true => Mode::Flat,
                            false => Mode::Break,
                        }
                    }
                };
                stack.push(Command(level, mode, doc));
            }
            Doc::Choice(first, second) => {
                let chosen = match mode {
                    Mode::Flat => Command(level, Mode::Flat, first),
                    Mode::Break => {
                        let flat = Command(level, Mode::Flat, first);
                        let hugged = Command(level, Mode::Break, second);
                        if fits(flat, &stack, remaining(&printer)) {
                            flat
                        } else if fits(hugged, &stack, remaining(&printer)) {
                            hugged
                        } else {
                            Command(level, Mode::Break, first)
                        }
                    }
                };
                stack.push(chosen);
            }
            Doc::Indent(doc) => stack.push(Command(level + 4, mode, doc)),
            Doc::Line => match (mode, printer.pending) {
                (Mode::Flat, false) => printer.write(level, " "),
                _ => printer.newline(level),
            },
            Doc::SoftLine => match (mode, printer.pending) {
                (Mode::Flat, false) => {}
                _ => printer.newline(level),
            },
            Doc::HardLine => printer.newline(level),
            Doc::IfBreak(doc) => {
                if mode == Mode::Break {
                    stack.push(Command(level, mode, doc));
                }
            }
            Doc::Comment(text) => printer.write(level, text),
            Doc::OwnLineComment(text) => {
                if printer.content {
                    printer.newline(level);
                }
                printer.write(level, text);
                printer.pending = true;
            }
            Doc::TrailingComment(text) => {
                if printer.content {
                    printer.trim();
                    printer.out.push(' ');
                    printer.column += 1;
                    printer.pending = false;
                }
                printer.write(level, text);
                printer.pending = true;
            }
        }
    }

    printer.trim();
    let mut out = printer.out.trim_start_matches('\n').to_owned();
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Whether `next`, laid out as its mode says, and what follows it up to
/// the next line break fit in `remaining` columns.
fn fits(next: Command, rest: &[Command], mut remaining: isize) -> bool {
    let mut stack = vec![next];
    let mut rest_index = rest.len();

    loop {
        let Some(command) = stack.pop() else {
            if rest_index == 0 {
                return true;
            }
            rest_index -= 1;
            stack.push(rest[rest_index]);
            continue;
        };
        let Command(level, mode, doc) = command;
        match doc {
            Doc::Nil => {}
            Doc::Text(text) => remaining -= text.chars().count() as isize,
            // Comments never decide where lines break, so the layout does
            // not change when a comment moves to the end of its line.
            Doc::Comment(text) if text.contains('\n') => return true,
            Doc::Comment(_) => {}
            Doc::Concat(docs) => {
                stack.extend(docs.iter().rev().map(|doc| Command(level, mode, doc)))
            }
            Doc::Group { doc, broken } => {
                let mode = if *broken { Mode::Break } else { mode };
                stack.push(Command(level, mode, doc));
            }
            Doc::Choice(first, second) => {
                let doc = match mode {
                    Mode::Flat => first,
                    Mode::Break => second,
                };
                stack.push(Command(level, mode, doc));
            }
            Doc::Indent(doc) => stack.push(Command(level + 4, mode, doc)),
            Doc::Line => match mode {
                Mode::Flat => remaining -= 1,
                Mode::Break => return true,
            },
            Doc::SoftLine => {
                if mode == Mode::Break {
                    return true;
                }
            }
            Doc::HardLine | Doc::OwnLineComment(_) | Doc::TrailingComment(_) => return true,
            Doc::IfBreak(doc) => {
                if mode == Mode::Break {
                    stack.push(Command(level, mode, doc));
                }
            }
        }
        if remaining < 0 {
            return false;
        }
    }
}

#[derive(Default)]
struct Printer {
    out: String,
    column: usize,
    /// The current line holds text, not only indentation.
    content: bool,
    /// A comment ended the current line: the next text goes on a new one.
    pending: bool,
}

impl Printer {
    /// Writes `text`, whose lines after the first are written as they are.
    /// Text that starts a line because a comment ended the last one loses
    /// its leading spaces.
    fn write(&mut self, level: usize, text: &str) {
        let text = match self.pending {
            true => {
                self.newline(level);
                text.trim_start_matches(' ')
            }
            false => text,
        };
        let mut lines = text.split('\n');
        if let Some(first) = lines.next() {
            self.out.push_str(first);
            self.column += first.chars().count();
        }
        for line in lines {
            self.trim();
            self.out.push('\n');
            self.out.push_str(line);
            self.column = line.chars().count();
        }
        self.content |= !text.is_empty();
    }

    fn newline(&mut self, level: usize) {
        self.trim();
        self.out.push('\n');
        self.out.extend(std::iter::repeat_n(' ', level));
        self.column = level;
        self.content = false;
        self.pending = false;
    }

    /// Removes the spaces at the end of the output.
    fn trim(&mut self) {
        let kept = self.out.trim_end_matches([' ', '\t']).len();
        self.column -= self.out[kept..].chars().count().min(self.column);
        self.out.truncate(kept);
    }
}

/// Propagates through each of `docs`, all of them. Returns whether any
/// holds a line that always breaks.
fn propagate_all(docs: &mut [Doc]) -> bool {
    let mut hard = false;
    for doc in docs {
        hard |= doc.propagate();
    }
    hard
}
