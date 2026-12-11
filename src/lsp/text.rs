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

/// How an old version of a text became a new one: the runs of lines a line
/// diff finds replaced, each narrowed to the bytes that differ.
#[derive(Debug, Clone)]
pub struct Edit {
    hunks: Vec<Hunk>,
}

/// Bytes `old_start..old_end` of the old text, replaced by bytes
/// `new_start..new_end` of the new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hunk {
    old_start: u32,
    old_end: u32,
    new_start: u32,
    new_end: u32,
}

/// The most lines a diff inserts and deletes before it treats everything
/// between the common prefix and suffix as one replacement.
const DIFF_LIMIT: usize = 256;

impl Edit {
    pub fn new(old: &str, new: &str) -> Self {
        let whole = narrow(old, new, 0, old.len(), 0, new.len());
        if whole.old_start == whole.old_end && whole.new_start == whole.new_end {
            return Self { hunks: Vec::new() };
        }

        let old_lines = lines(old, whole.old_start as usize, whole.old_end as usize);
        let new_lines = lines(new, whole.new_start as usize, whole.new_end as usize);
        let Some(kept) = matching(old, &old_lines, new, &new_lines) else {
            return Self { hunks: vec![whole] };
        };

        let mut hunks = Vec::new();
        let mut at = (whole.old_start as usize, whole.new_start as usize);
        let ends = kept
            .iter()
            .map(|&(a, b)| (old_lines[a], new_lines[b]))
            .chain([(
                (whole.old_end as usize, whole.old_end as usize),
                (whole.new_end as usize, whole.new_end as usize),
            )]);
        for ((old_start, old_end), (new_start, new_end)) in ends {
            if at != (old_start, new_start) {
                hunks.push(narrow(old, new, at.0, old_start, at.1, new_start));
            }
            at = (old_end, new_end);
        }
        Self { hunks }
    }

    /// The offset in the old text of `offset` in the new one. An offset in
    /// replaced text maps to where the replaced text started.
    pub fn to_old(&self, offset: u32) -> u32 {
        let mut shift = 0_i64;
        for hunk in &self.hunks {
            if offset <= hunk.new_start {
                break;
            }
            if offset < hunk.new_end {
                return hunk.old_start;
            }
            shift = i64::from(hunk.old_end) - i64::from(hunk.new_end);
        }
        (i64::from(offset) + shift) as u32
    }

    /// The offset in the new text of `offset` in the old one, if the edit
    /// kept the text there.
    pub fn to_new(&self, offset: u32) -> Option<u32> {
        let mut shift = 0_i64;
        for hunk in &self.hunks {
            if offset <= hunk.old_start {
                break;
            }
            if offset < hunk.old_end {
                return None;
            }
            shift = i64::from(hunk.new_end) - i64::from(hunk.old_end);
        }
        Some((i64::from(offset) + shift) as u32)
    }
}

/// The replacement of `old[old_start..old_end]` by `new[new_start..new_end]`,
/// without the bytes both start and end with.
fn narrow(
    old: &str,
    new: &str,
    old_start: usize,
    old_end: usize,
    new_start: usize,
    new_end: usize,
) -> Hunk {
    let (old_bytes, new_bytes) = (
        &old.as_bytes()[old_start..old_end],
        &new.as_bytes()[new_start..new_end],
    );
    let prefix = old_bytes
        .iter()
        .zip(new_bytes)
        .take_while(|(a, b)| a == b)
        .count();
    let room = old_bytes.len().min(new_bytes.len()) - prefix;
    let suffix = old_bytes
        .iter()
        .rev()
        .zip(new_bytes.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    Hunk {
        old_start: (old_start + prefix) as u32,
        old_end: (old_end - suffix) as u32,
        new_start: (new_start + prefix) as u32,
        new_end: (new_end - suffix) as u32,
    }
}

/// The lines of `text[start..end]`, each with its line break, as byte ranges
/// of `text`.
fn lines(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut at = start;
    while at < end {
        let next = text[at..end].find('\n').map_or(end, |line| at + line + 1);
        found.push((at, next));
        at = next;
    }
    found
}

/// The pairs of equal lines a shortest diff of `old_lines` and `new_lines`
/// keeps, in order, or nothing if it inserts and deletes more than
/// [`DIFF_LIMIT`] lines. This is Myers' algorithm.
fn matching(
    old: &str,
    old_lines: &[(usize, usize)],
    new: &str,
    new_lines: &[(usize, usize)],
) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (old_lines.len() as isize, new_lines.len() as isize);
    let equal = |x: isize, y: isize| {
        let (a, b) = (old_lines[x as usize], new_lines[y as usize]);
        old[a.0..a.1] == new[b.0..b.1]
    };
    let limit = DIFF_LIMIT.min(old_lines.len() + new_lines.len()) as isize;
    let center = limit + 1;
    // `furthest[center + k]`: the furthest old line reached on diagonal `k`.
    let mut furthest = vec![0_isize; 2 * limit as usize + 3];
    let mut trace = Vec::new();

    for d in 0..=limit {
        trace.push(furthest.clone());
        for k in (-d..=d).step_by(2) {
            let at = (center + k) as usize;
            let mut x = if k == -d || (k != d && furthest[at - 1] < furthest[at + 1]) {
                furthest[at + 1]
            } else {
                furthest[at - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && equal(x, y) {
                x += 1;
                y += 1;
            }
            furthest[at] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, center, n, m));
            }
        }
    }
    None
}

/// The equal pairs on the path [`matching`] found to `(n, m)`, from the
/// state before each step.
fn backtrack(trace: &[Vec<isize>], center: isize, n: isize, m: isize) -> Vec<(usize, usize)> {
    let mut kept = Vec::new();
    let (mut x, mut y) = (n, m);
    for (d, furthest) in trace.iter().enumerate().rev() {
        let d = d as isize;
        let k = x - y;
        let previous = if k == -d
            || (k != d && furthest[(center + k - 1) as usize] < furthest[(center + k + 1) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let previous_x = furthest[(center + previous) as usize];
        let previous_y = previous_x - previous;
        while x > previous_x && y > previous_y {
            x -= 1;
            y -= 1;
            kept.push((x as usize, y as usize));
        }
        if d > 0 {
            (x, y) = (previous_x, previous_y);
        }
    }
    kept.reverse();
    kept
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
