#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceId(u32);

impl SourceId {
    /// The command line, for errors in its arguments, which have no location.
    pub const COMMAND_LINE: SourceId = SourceId(u32::MAX);

    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// The `index`th file of the standard library.
    pub const fn std_file(index: u32) -> Self {
        Self(u32::MAX - 1 - index)
    }

    /// The index of the standard library file this id names, if it names one.
    pub fn std_index(self) -> Option<usize> {
        let index = (u32::MAX - 1).checked_sub(self.0)? as usize;
        (index < crate::stdlib::FILE_COUNT).then_some(index)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(source: SourceId, start: u32, end: u32) -> Self {
        Self { source, start, end }
    }

    /// A span on the command line, which has no location.
    pub fn command_line() -> Span {
        Self::new(SourceId::COMMAND_LINE, 0, 0)
    }

    pub fn join(&self, other: &Span) -> Span {
        Self::new(
            self.source,
            self.start.min(other.start),
            self.end.max(other.end),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spanned<T> {
    pub value: T,
    pub span: Span,
}

#[derive(Debug)]
pub struct SourceFile {
    pub name: String,
    pub text: String,
    line_starts: Vec<u32>,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, text: String) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index as u32 + 1))
            .collect();
        Self {
            name: name.into(),
            text,
            line_starts,
        }
    }

    /// The 0-based index of the line containing `offset`.
    pub fn line_index(&self, offset: u32) -> usize {
        self.line_starts.partition_point(|&start| start <= offset) - 1
    }

    pub fn line_start(&self, line: usize) -> u32 {
        self.line_starts[line]
    }

    /// The text of a line, without its line ending.
    pub fn line_text(&self, line: usize) -> &str {
        let start = self.line_starts[line] as usize;
        let end = self
            .line_starts
            .get(line + 1)
            .map_or(self.text.len(), |&next| next as usize - 1);
        self.text[start..end].trim_end_matches('\r')
    }

    /// 1-based line and column. The column counts characters.
    pub fn location(&self, offset: u32) -> (usize, usize) {
        let line = self.line_index(offset);
        let start = self.line_starts[line] as usize;
        let column = self.text[start..offset as usize].chars().count();
        (line + 1, column + 1)
    }
}

#[derive(Debug, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn add(&mut self, name: impl Into<String>, text: String) -> SourceId {
        let id = SourceId::new(self.files.len() as u32);
        self.files.push(SourceFile::new(name, text));
        id
    }

    /// The ids of the files added to the map, in order.
    pub fn ids(&self) -> impl Iterator<Item = SourceId> + use<> {
        (0..self.files.len() as u32).map(SourceId::new)
    }

    /// The file `id` names: one added to the map, or a file of the standard library.
    pub fn file(&self, id: SourceId) -> &SourceFile {
        match id.std_index() {
            Some(index) => crate::stdlib::file(index),
            None => &self.files[id.0 as usize],
        }
    }
}
