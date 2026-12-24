//! Places in a text: byte offsets, as the parser gives them, and the positions of LSP, a line
//! from 0 and a character from 0 counted in UTF-16 code units.

use lsp_types::Position;

/// A byte offset a client gave, on the start of a character of the text
pub fn floor(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// The starts of the lines of a text, to go between offsets and positions
pub struct LineIndex<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        LineIndex { text, starts }
    }

    /// The position of a byte offset; one past the end is the end
    pub fn position(&self, offset: usize) -> Position {
        let offset = offset.min(self.text.len());
        let line = self.starts.partition_point(|&s| s <= offset) - 1;
        let start = self.starts[line];
        let mut end = offset;
        // an offset inside a character counts from its start
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let character = self.text[start..end].encode_utf16().count();
        Position::new(line as u32, character as u32)
    }

    /// The byte offset of a position; past the end of its line, the end of the line
    pub fn offset(&self, position: Position) -> usize {
        let line = position.line as usize;
        if line >= self.starts.len() {
            return self.text.len();
        }
        let start = self.starts[line];
        let end = self.starts.get(line + 1).map(|&s| s - 1).unwrap_or(self.text.len());
        let mut units = 0u32;
        for (i, c) in self.text[start..end].char_indices() {
            if units >= position.character {
                return start + i;
            }
            units += c.len_utf16() as u32;
        }
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16() {
        // e with an acute accent: 2 bytes, 1 unit; the emoji: 4 bytes, 2 units
        let text = "ab\n\u{e9}x\u{1F600}y\n";
        let index = LineIndex::new(text);
        assert_eq!(index.position(0), Position::new(0, 0));
        assert_eq!(index.position(3), Position::new(1, 0));
        assert_eq!(index.position(5), Position::new(1, 1)); // x
        assert_eq!(index.position(10), Position::new(1, 4)); // y
        assert_eq!(index.offset(Position::new(1, 4)), 10);
        assert_eq!(index.offset(Position::new(1, 99)), 11);
        assert_eq!(index.offset(Position::new(9, 0)), text.len());
        assert_eq!(index.position(text.len()), Position::new(2, 0));
    }
}
