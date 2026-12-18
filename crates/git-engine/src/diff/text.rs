use std::borrow::Cow;

/// Text split into lines without copying it. A line keeps its line break.
#[derive(Debug, Default)]
pub struct Text {
    bytes: Vec<u8>,
    /// Where each line starts, and the end after the last one.
    starts: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Lf,
    CrLf,
    /// Only the last line can have none.
    None,
}

impl Text {
    pub fn new(bytes: Vec<u8>) -> Self {
        let mut starts = Vec::with_capacity(bytes.len() / 32 + 2);
        starts.push(0);
        starts.extend(memchr::memchr_iter(b'\n', &bytes).map(|at| at as u32 + 1));
        if starts.last() != Some(&(bytes.len() as u32)) {
            starts.push(bytes.len() as u32);
        }
        Self { bytes, starts }
    }

    pub fn len(&self) -> u32 {
        self.starts.len() as u32 - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn line(&self, line: u32) -> &[u8] {
        &self.bytes[self.starts[line as usize] as usize..self.starts[line as usize + 1] as usize]
    }

    /// Without the line break.
    pub fn content(&self, line: u32) -> (&[u8], Ending) {
        let line = self.line(line);
        match line {
            [content @ .., b'\r', b'\n'] => (content, Ending::CrLf),
            [content @ .., b'\n'] => (content, Ending::Lf),
            content => (content, Ending::None),
        }
    }

    pub fn lines(&self, from: u32, to: u32) -> &[u8] {
        &self.bytes[self.starts[from as usize] as usize..self.starts[to as usize] as usize]
    }

    /// Whole lines that end at or before this byte.
    pub fn lines_before(&self, byte: usize) -> u32 {
        self.starts.partition_point(|start| *start as usize <= byte) as u32 - 1
    }

    /// Whole lines that start at or after this byte.
    pub fn lines_from(&self, byte: usize) -> u32 {
        self.len() - self.starts[..self.len() as usize].partition_point(|start| (*start as usize) < byte) as u32
    }

    pub fn memory(&self) -> usize {
        self.bytes.len() + self.starts.len() * 4
    }
}

/// How one line is drawn: tabs as spaces, and characters that hide or reorder text as their names.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    /// In terminal columns, so a wide character counts as two.
    pub columns: u32,
    /// `(column in the original, columns added by drawing it)`, in UTF-16 units like JavaScript counts.
    pub shifts: Vec<(u32, u32)>,
    /// Ranges of `text` standing for characters that can't be seen.
    pub odd: Vec<(u32, u32)>,
    /// Where the wanted byte offsets ended up in `text`.
    pub at: Vec<u32>,
    /// Where a wrapped line breaks, in `text`.
    pub breaks: Vec<u32>,
    /// Columns the rows after the first start in, under the line's indent.
    pub indent: u32,
}

/// Bidirectional controls can make code read differently from how it runs. The others just can't be seen.
fn hidden(character: char) -> bool {
    matches!(character, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{2060}' | '\u{feff}' | '\u{00ad}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn picture(character: char) -> Option<char> {
    match character {
        '\u{0}'..='\u{1f}' => char::from_u32(0x2400 + character as u32),
        '\u{7f}' => Some('\u{2421}'),
        _ => None,
    }
}

pub struct Drawing<'a> {
    pub tab: u32,
    /// Wraps after this many columns.
    pub wrap: Option<u32>,
    /// Byte offsets to find, ascending.
    pub wanted: &'a [usize],
}

impl Drawing<'_> {
    pub fn draw(&self, bytes: &[u8]) -> Shown {
        let mut pen = Pen { shown: Shown { text: String::with_capacity(bytes.len()), ..Shown::default() }, units: 0, original: 0, line_start: 0, wrap: self.wrap.unwrap_or(u32::MAX), opening: None, last_text: 0, lead: 0 };
        let mut wanted = self.wanted.iter().peekable();
        let mut offset = 0;
        for chunk in bytes.utf8_chunks() {
            for character in chunk.valid().chars() {
                while wanted.next_if(|wanted| **wanted <= offset).is_some() {
                    pen.shown.at.push(pen.units);
                }
                pen.put(character, self.tab);
                offset += character.len_utf8();
            }
            if !chunk.invalid().is_empty() {
                while wanted.next_if(|wanted| **wanted <= offset).is_some() {
                    pen.shown.at.push(pen.units);
                }
                pen.put('\u{fffd}', self.tab);
                offset += chunk.invalid().len();
            }
        }
        for _ in wanted {
            pen.shown.at.push(pen.units);
        }
        if !pen.shown.breaks.is_empty() {
            pen.shown.indent = pen.indent();
        }
        pen.shown
    }
}

struct Pen {
    shown: Shown,
    /// UTF-16 units drawn, and read.
    units: u32,
    original: u32,
    /// The column the wrapped line started at.
    line_start: u32,
    wrap: u32,
    /// The last place on this line where it can break between words, as `(units, columns)`.
    opening: Option<(u32, u32)>,
    /// The column after the last character that isn't a space.
    last_text: u32,
    /// Columns of whitespace the line starts with.
    lead: u32,
}

impl Pen {
    fn put(&mut self, character: char, tab: u32) {
        let read = character.len_utf16() as u32;
        let before = self.units;
        if character == '\t' {
            let width = tab - (self.shown.columns - self.line_start) % tab;
            for _ in 0..width {
                self.push(' ', 1);
            }
        } else if hidden(character) {
            for part in format!("<U+{:04X}>", character as u32).chars() {
                self.push(part, 1);
            }
            self.shown.odd.push((before, self.units));
        } else if let Some(picture) = picture(character) {
            self.push(picture, 1);
            self.shown.odd.push((before, self.units));
        } else {
            self.push(character, unicode_width::UnicodeWidthChar::width(character).unwrap_or(1) as u32);
        }
        let drawn = self.units - before;
        if drawn != read {
            self.shown.shifts.push((self.original, drawn - read));
        }
        self.original += read;
    }

    /// A line breaks after a space that follows text on its row, around a wide character (CJK has no spaces), and
    /// only in a word that's longer than the row. A space that doesn't fit starts the next row, so the word before it
    /// stays. Rows after the first are narrower by the indent.
    fn push(&mut self, character: char, width: u32) {
        let wide = width > 1;
        if wide {
            self.opening = Some((self.units, self.shown.columns));
        }
        if self.overflows(width) {
            let opening = self.opening.take().filter(|(_, columns)| *columns > self.line_start && character != ' ');
            match opening {
                Some((units, columns)) => {
                    self.shown.breaks.push(units);
                    self.line_start = columns;
                    if self.overflows(width) {
                        self.shown.breaks.push(self.units);
                        self.line_start = self.shown.columns;
                    }
                }
                None => {
                    self.shown.breaks.push(self.units);
                    self.line_start = self.shown.columns;
                }
            }
        }
        if character != ' ' && self.last_text == 0 {
            self.lead = self.shown.columns;
        }
        self.shown.text.push(character);
        self.shown.columns += width;
        self.units += character.len_utf16() as u32;
        if character != ' ' {
            self.last_text = self.shown.columns;
        }
        if wide || (character == ' ' && self.last_text > self.line_start) {
            self.opening = Some((self.units, self.shown.columns));
        }
    }

    fn indent(&self) -> u32 {
        if self.last_text == 0 { 0 } else { indent_of(self.lead, self.wrap) }
    }

    fn overflows(&self, width: u32) -> bool {
        let room = if self.shown.breaks.is_empty() { self.wrap } else { self.wrap - self.indent() };
        self.shown.columns - self.line_start + width > room && self.shown.columns > self.line_start
    }
}

/// Deep code keeps at least half the row for its text.
fn indent_of(lead: u32, wrap: u32) -> u32 {
    lead.min(wrap / 2)
}

/// How many lines a drawn line takes, without drawing it when that can be told from its bytes.
pub fn height(bytes: &[u8], tab: u32, wrap: u32) -> u32 {
    let plain = bytes.iter().all(|byte| (0x20..0x7f).contains(byte));
    if plain {
        // What `Pen::push` does when every character is one column wide.
        let (mut lines, mut start, mut opening, mut last_text, mut lead) = (1, 0, None, 0, 0);
        let room = |lines: u32, last_text: u32, lead: u32| if lines == 1 || last_text == 0 { wrap } else { wrap - indent_of(lead, wrap) };
        for (column, byte) in bytes.iter().enumerate() {
            let column = column as u32;
            if column - start >= room(lines, last_text, lead) && column > start {
                start = opening.take().filter(|at| *at > start && *byte != b' ').unwrap_or(column);
                lines += 1;
                if column - start >= room(lines, last_text, lead) && column > start {
                    start = column;
                    lines += 1;
                }
            }
            if *byte == b' ' {
                if last_text > start {
                    opening = Some(column + 1);
                }
            } else {
                if last_text == 0 {
                    lead = column;
                }
                last_text = column + 1;
            }
        }
        return lines;
    }
    Drawing { tab, wrap: Some(wrap), wanted: &[] }.draw(bytes).breaks.len() as u32 + 1
}

/// An upper bound for how wide a line is drawn, cheap enough for every line of a file.
pub fn most_columns(bytes: &[u8], tab: u32) -> u32 {
    let mut columns = 0;
    for byte in bytes {
        columns += match byte {
            b'\t' => tab,
            // A character of three or four bytes can be two columns wide, one of two bytes is one.
            0x80..=0xbf => 0,
            0xe0..=0xff => 2,
            _ => 1,
        };
    }
    columns
}

/// The byte offset of a column in the drawn text.
pub fn byte_at(bytes: &[u8], tab: u32, column: u32) -> usize {
    let mut offsets: Vec<usize> = Vec::with_capacity(bytes.len() + 1);
    let mut offset = 0;
    for chunk in bytes.utf8_chunks() {
        offsets.extend(chunk.valid().char_indices().map(|(at, _)| offset + at));
        offset += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            offsets.push(offset);
            offset += chunk.invalid().len();
        }
    }
    let shown = Drawing { tab, wrap: None, wanted: &offsets }.draw(bytes);
    let index = shown.at.partition_point(|at| *at < column);
    offsets.get(index).copied().unwrap_or(bytes.len())
}

pub fn lossy(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(text: &str, wrap: Option<u32>) -> Shown {
        Drawing { tab: 4, wrap, wanted: &[] }.draw(text.as_bytes())
    }

    #[test]
    fn lines_with_and_without_a_break_at_the_end() {
        for (text, lines) in [("", 0), ("a", 1), ("a\n", 1), ("a\nb", 2), ("\n\n", 2), ("a\r\nb\r\n", 2)] {
            assert_eq!(Text::new(text.into()).len(), lines, "{text:?}");
        }
        let text = Text::new(b"a\r\nb".to_vec());
        assert_eq!((text.content(0), text.content(1)), ((&b"a"[..], Ending::CrLf), (&b"b"[..], Ending::None)));
        assert_eq!((text.lines_before(2), text.lines_before(3), text.lines_from(1), text.lines_from(4)), (0, 1, 1, 0));
    }

    #[test]
    fn text_that_hides_or_reorders_code_is_shown() {
        let shown = draw("a\u{202e}b\u{0}\tc", None);
        assert_eq!(shown.text, "a<U+202E>b\u{2400} c", "the tab goes on to column 12");
        assert_eq!(shown.odd, [(1, 9), (10, 11)]);
        // Colors are given for the original's columns: `c` is at 5 there.
        let moved = |column: u32| column + shown.shifts.iter().filter(|(at, _)| *at < column).map(|(_, extra)| extra).sum::<u32>();
        assert_eq!(&shown.text[shown.text.char_indices().nth(moved(5) as usize).unwrap().0..], "c");
    }

    #[test]
    fn a_wide_character_never_sticks_out_of_a_wrapped_line() {
        let shown = draw("ab漢字cd", Some(3));
        assert_eq!(shown.breaks, [2, 3, 4], "ab / 漢 / 字 / cd");
        assert_eq!(height("ab漢字cd".as_bytes(), 4, 3), 4);
        assert_eq!((height(b"", 4, 3), height(b"abc", 4, 3), height(b"abcd", 4, 3)), (1, 1, 2));
        let tabs = draw("\tab\tc", Some(6));
        assert_eq!(tabs.breaks.len() as u32 + 1, height(b"\tab\tc", 4, 6));
    }

    fn wrapped(text: &str, wrap: u32) -> Vec<String> {
        let shown = draw(text, Some(wrap));
        let units: Vec<u16> = shown.text.encode_utf16().collect();
        let ends = shown.breaks.iter().copied().chain([units.len() as u32]);
        let mut start = 0;
        let lines = ends.map(|end| {
            let line = String::from_utf16_lossy(&units[start as usize..end as usize]);
            start = end;
            line
        });
        let lines: Vec<String> = lines.collect();
        assert_eq!(lines.len() as u32, height(text.as_bytes(), 4, wrap), "height has to agree with drawing for {text:?}");
        lines
    }

    #[test]
    fn long_lines_break_between_words() {
        assert_eq!(wrapped("let total = first + second;", 12), ["let total = ", "first + ", "second;"]);
        assert_eq!(wrapped("aaa bbb ccc", 7), ["aaa bbb", " ccc"], "a space that doesn't fit starts the next line");
        assert_eq!(wrapped("a verylongidentifier b", 8), ["a ", "verylong", "identifi", "er b"], "a word longer than the line is cut");
        assert_eq!(wrapped("// 漢字の説明 here", 8), ["// 漢字", "の説明 ", "here"]);
        assert_eq!(wrapped("	if (x) {", 6).len() as u32, height(b"	if (x) {", 4, 6));
        for text in ["", " ", "     ", "a b c d e f g", "x".repeat(30).as_str(), "  indented words that go on"] {
            for wrap in 1..12 {
                wrapped(text, wrap);
            }
        }
    }

    #[test]
    fn an_indented_line_never_leaves_a_row_of_only_its_indent() {
        let line = r#"    "/Game/Pal/Blueprint/UI/UserInterface/InGame/Compass/WBP_IngameCompass_CustomMarker.WBP_IngameCompass_CustomMarker_C";"#;
        let rows = wrapped(line, 60);
        assert!(rows.iter().all(|row| !row.trim().is_empty()), "{rows:?}");
        assert_eq!(rows[0], r#"    "/Game/Pal/Blueprint/UI/UserInterface/InGame/Compass/WBP"#, "the string starts on the indent's row");
        assert_eq!(draw(line, Some(60)).indent, 4);
        assert_eq!(wrapped("\tlet total = first + second;", 16), ["    let total = ", "first + ", "second;"]);
        assert_eq!(draw("\tlet total = first + second;", Some(16)).indent, 4);
        assert_eq!(draw(&" ".repeat(40), Some(10)).indent, 0, "a line of only spaces has no text to line up under");
        assert_eq!(draw(&format!("{}x {}", " ".repeat(30), "y".repeat(30)), Some(20)).indent, 10, "the indent takes at most half the row");
        for text in ["    \"a/long/path/with/no/spaces/at/all\"", "        deep words that wrap", "  x  y  z"] {
            for wrap in 1..40 {
                wrapped(text, wrap);
            }
        }
    }

    #[test]
    fn a_drawn_column_finds_its_way_back_to_the_bytes() {
        let text = "x\té\u{202e}漢y".as_bytes();
        let shown = draw("x\té\u{202e}漢y", None);
        let end = shown.text.encode_utf16().count() as u32;
        assert_eq!(byte_at(text, 4, 0), 0);
        assert_eq!(&text[byte_at(text, 4, 4)..], "é\u{202e}漢y".as_bytes());
        assert_eq!(&text[byte_at(text, 4, end - 1)..], b"y");
        assert_eq!(byte_at(text, 4, end), text.len());
        let invalid = b"a\xff\xfeb";
        assert_eq!(&invalid[byte_at(invalid, 4, 3)..], b"b");
    }
}
