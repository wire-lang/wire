//! Positions in a text, and offsets mapped between two versions of one.

use lsp_types::Position;

/// How the client counts columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
}

/// The line starts of a text.
pub struct Lines<'t> {
    text: &'t str,
    starts: Vec<u32>,
}

impl<'t> Lines<'t> {
    pub fn new(text: &'t str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at as u32 + 1))
            .collect();
        Self { text, starts }
    }

    /// The byte offset of `position`, clamped to its line and to the text.
    pub fn offset(&self, position: Position, encoding: Encoding) -> u32 {
        let Some(&start) = self.starts.get(position.line as usize) else {
            return self.text.len() as u32;
        };
        let end = self
            .starts
            .get(position.line as usize + 1)
            .map_or(self.text.len(), |&next| next as usize - 1);
        let line = &self.text[start as usize..end];
        let mut column = 0;
        for (at, character) in line.char_indices() {
            if column >= position.character {
                return start + at as u32;
            }
            column += match encoding {
                Encoding::Utf8 => character.len_utf8() as u32,
                Encoding::Utf16 => character.len_utf16() as u32,
            };
        }
        start + line.len() as u32
    }

    /// The position of byte offset `offset`.
    pub fn position(&self, offset: u32, encoding: Encoding) -> Position {
        let offset = offset.min(self.text.len() as u32);
        let line = self.starts.partition_point(|&start| start <= offset) - 1;
        let start = self.starts[line] as usize;
        let before = self.text.get(start..offset as usize).unwrap_or_default();
        let character = match encoding {
            Encoding::Utf8 => before.len(),
            Encoding::Utf16 => before.encode_utf16().count(),
        };
        Position::new(line as u32, character as u32)
    }
}

/// How an old version of a text became a new one: the text between a
/// common prefix and a common suffix was replaced.
#[derive(Debug, Clone, Copy)]
pub struct Edit {
    prefix: u32,
    suffix: u32,
    old: u32,
    new: u32,
}

impl Edit {
    pub fn new(old: &str, new: &str) -> Self {
        let prefix = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let room = old.len().min(new.len()) - prefix;
        let suffix = old
            .bytes()
            .rev()
            .zip(new.bytes().rev())
            .take(room)
            .take_while(|(a, b)| a == b)
            .count();
        Self {
            prefix: prefix as u32,
            suffix: suffix as u32,
            old: old.len() as u32,
            new: new.len() as u32,
        }
    }

    /// The offset in the old text of `offset` in the new one. An offset in
    /// the replaced text maps to where the replaced text started.
    pub fn to_old(self, offset: u32) -> u32 {
        if offset <= self.prefix {
            offset
        } else if offset >= self.new - self.suffix {
            offset + self.old - self.new
        } else {
            self.prefix
        }
    }

    /// The offset in the new text of `offset` in the old one, if the edit
    /// kept the text there.
    pub fn to_new(self, offset: u32) -> Option<u32> {
        if offset <= self.prefix {
            Some(offset)
        } else if offset >= self.old - self.suffix {
            Some(offset + self.new - self.old)
        } else {
            None
        }
    }
}

/// Where `new` differs from `old`: the start of the difference, and its end
/// in `old` and in `new`. All three fall on character boundaries.
pub fn difference(old: &str, new: &str) -> (usize, usize, usize) {
    let start = old
        .char_indices()
        .zip(new.chars())
        .find(|((_, a), b)| a != b)
        .map_or(old.len().min(new.len()), |((index, _), _)| index);
    let room = old.len().min(new.len()) - start;
    let suffix: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .scan(0, |total, length| {
            *total += length;
            Some(*total)
        })
        .take_while(|&total| total <= room)
        .last()
        .unwrap_or(0);
    (start, old.len() - suffix, new.len() - suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_columns_in_the_client_encoding() {
        let lines = Lines::new("ab\nä𝄞x\n");
        let at_x = 3 + "ä𝄞".len() as u32;
        assert_eq!(lines.position(at_x, Encoding::Utf16), Position::new(1, 3));
        assert_eq!(lines.position(at_x, Encoding::Utf8), Position::new(1, 6));
        assert_eq!(lines.offset(Position::new(1, 3), Encoding::Utf16), at_x);
        assert_eq!(lines.offset(Position::new(1, 6), Encoding::Utf8), at_x);
        assert_eq!(lines.offset(Position::new(0, 99), Encoding::Utf16), 2);
        assert_eq!(lines.offset(Position::new(9, 0), Encoding::Utf16), 11);
    }

    #[test]
    fn edits_map_offsets_around_the_replaced_text() {
        let edit = Edit::new("let a = x;", "let a = x.;");
        assert_eq!(edit.to_old(10), 9);
        assert_eq!(edit.to_old(4), 4);
        assert_eq!(edit.to_new(4), Some(4));
        assert_eq!(edit.to_new(9), Some(9));
        assert_eq!(edit.to_new(10), Some(11));

        let edit = Edit::new("abcdef", "abXYef");
        assert_eq!(edit.to_new(3), None);
        assert_eq!(edit.to_old(3), 2);
    }
}
