//! Which parts of a changed line changed.

use std::ops::Range;

use imara_diff::{Algorithm, InternedInput, TokenSource};

const LONGEST: usize = 1000;
/// Of the longer line's characters. Less in common than this, and marking parts would only be noise.
const LEAST_IN_COMMON: f32 = 0.35;

pub type Marks = Vec<Range<usize>>;

struct Words<'a>(&'a [u8]);

fn kind(byte: u8) -> u8 {
    match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | 0x80.. => 0,
        b' ' | b'\t' => 1,
        _ => 2,
    }
}

impl<'a> Iterator for Words<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let first = kind(*self.0.first()?);
        // Punctuation stands alone, so `))` against `)` marks one of them.
        let end = if first == 2 { 1 } else { self.0.iter().position(|byte| kind(*byte) != first).unwrap_or(self.0.len()) };
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(word)
    }
}

impl<'a> TokenSource for Words<'a> {
    type Token = &'a [u8];
    type Tokenizer = Words<'a>;

    fn tokenize(&self) -> Words<'a> {
        Words(self.0)
    }

    fn estimate_tokens(&self) -> u32 {
        self.0.len() as u32 / 4
    }
}

/// Byte ranges of each line. None when the lines have too little in common.
pub fn compare(old: &[u8], new: &[u8]) -> Option<(Marks, Marks)> {
    if old.len() > LONGEST || new.len() > LONGEST {
        return None;
    }
    let input = InternedInput::new(Words(old), Words(new));
    let diff = imara_diff::Diff::compute(Algorithm::MyersMinimal, &input);
    let ends = |words: Words<'_>| words.scan(0, |at, word| {
        *at += word.len();
        Some(*at)
    }).collect::<Vec<usize>>();
    let (old_ends, new_ends) = (ends(Words(old)), ends(Words(new)));
    let range = |ends: &[usize], words: Range<u32>| {
        let at = |word: u32| if word == 0 { 0 } else { ends[word as usize - 1] };
        at(words.start)..at(words.end)
    };
    let mut marks = (Marks::new(), Marks::new());
    for hunk in diff.hunks() {
        if !hunk.before.is_empty() {
            marks.0.push(range(&old_ends, hunk.before));
        }
        if !hunk.after.is_empty() {
            marks.1.push(range(&new_ends, hunk.after));
        }
    }
    let solid = |text: &[u8]| text.iter().filter(|byte| !byte.is_ascii_whitespace()).count();
    let marked: usize = marks.0.iter().map(|range| solid(&old[range.clone()])).sum();
    let common = solid(old) - marked;
    let longer = solid(old).max(solid(new)).max(1);
    (common as f32 / longer as f32 >= LEAST_IN_COMMON).then_some(marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_in_a_line_is_marked() {
        let (old, new) = (&b"const total = sum(items, 1);"[..], &b"const total = sum(entries, 1));"[..]);
        let (removed, added) = compare(old, new).unwrap();
        let parts = |text: &[u8], marks: &Marks| marks.iter().map(|range| String::from_utf8_lossy(&text[range.clone()]).into_owned()).collect::<Vec<_>>();
        assert_eq!(parts(old, &removed), ["items"]);
        assert_eq!(parts(new, &added), ["entries", ")"]);
        assert!(compare(b"import a from 'b';", b"function other() {").is_none());
        assert_eq!(compare(b"  x = 1", b"      x = 1").unwrap().0.len(), 1);
    }
}
