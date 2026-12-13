//! Which lines of a change are versions of each other, and which parts of them changed.

use std::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use imara_diff::{Algorithm, InternedInput, TokenSource};
use unicode_width::UnicodeWidthChar;

const LONGEST: usize = 1000;
/// Per thousand of the longer line's characters. Less in common than this, and marking parts would only be noise.
const LEAST_IN_COMMON: usize = 500;
/// Old lines times new lines. Past this, pairing them by what they have in common takes too long.
const MOST_PAIRINGS: usize = 40_000;

pub type Marks = Vec<Range<usize>>;

struct Words<'a>(&'a [u8]);

#[derive(PartialEq)]
enum Kind {
    Word,
    Space,
    Alone,
}

/// The first character's kind and length. Bytes that aren't UTF-8 are part of a word.
fn first(text: &[u8]) -> (Kind, usize) {
    match text[0] {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' => (Kind::Word, 1),
        b' ' | b'\t' => (Kind::Space, 1),
        byte if byte.is_ascii() => (Kind::Alone, 1),
        _ => match text[..text.len().min(4)].utf8_chunks().next().and_then(|chunk| chunk.valid().chars().next()) {
            // No width is an accent or another mark on the letter before it.
            Some(character) if character.is_alphanumeric() || character.width() == Some(0) => (Kind::Word, character.len_utf8()),
            Some(character) => (Kind::Alone, character.len_utf8()),
            None => (Kind::Word, 1),
        },
    }
}

impl<'a> Iterator for Words<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.0.is_empty() {
            return None;
        }
        let (kind, mut end) = first(self.0);
        // Punctuation stands alone, so `))` against `)` marks one of them.
        while kind != Kind::Alone && end < self.0.len() {
            let (next, length) = first(&self.0[end..]);
            if next != kind {
                break;
            }
            end += length;
        }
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

/// Characters that aren't spaces. The bytes after a character's first one aren't counted.
fn solid(text: &[u8]) -> usize {
    text.iter().filter(|byte| !byte.is_ascii_whitespace() && **byte & 0xc0 != 0x80).count()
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
    let marked: usize = marks.0.iter().map(|range| solid(&old[range.clone()])).sum();
    let common = solid(old) - marked;
    let longer = solid(old).max(solid(new)).max(1);
    (common * 1000 / longer >= LEAST_IN_COMMON).then_some(marks)
}

/// A line's words without its spaces, as sorted hashes with their lengths.
struct Bag {
    words: Vec<(u64, usize)>,
    solid: usize,
}

impl Bag {
    fn of(line: &[u8]) -> Self {
        if line.len() > LONGEST {
            return Self { words: Vec::new(), solid: 0 };
        }
        let mut words: Vec<(u64, usize)> = Words(line)
            .map(|word| {
                let mut hasher = DefaultHasher::new();
                word.hash(&mut hasher);
                (hasher.finish(), solid(word))
            })
            .filter(|(_, length)| *length > 0)
            .collect();
        words.sort_unstable();
        Self { words, solid: solid(line) }
    }

    /// Per thousand of the longer line, never less than what `compare` finds. 0 when that's too little.
    fn alike(&self, other: &Self) -> usize {
        let longer = self.solid.max(other.solid).max(1);
        let enough = |common: usize| common * 1000 / longer >= LEAST_IN_COMMON;
        if !enough(self.solid.min(other.solid)) {
            return 0;
        }
        let (mut common, mut mine, mut theirs) = (0, 0, 0);
        while let (Some(a), Some(b)) = (self.words.get(mine), other.words.get(theirs)) {
            match a.cmp(b) {
                Ordering::Less => mine += 1,
                Ordering::Greater => theirs += 1,
                Ordering::Equal => {
                    common += a.1;
                    mine += 1;
                    theirs += 1;
                }
            }
        }
        if enough(common) { common * 1000 / longer } else { 0 }
    }
}

/// Which old line became which new one, as places in each. Both go up. Lines pair so that they have the most in
/// common in total, and one that's like no other has no pair.
pub fn pair<'a>(old: impl ExactSizeIterator<Item = &'a [u8]>, new: impl ExactSizeIterator<Item = &'a [u8]>) -> Vec<(u32, u32)> {
    let width = new.len();
    if old.len() * width > MOST_PAIRINGS {
        let same_count = old.len() == width;
        return if same_count { (0..width as u32).map(|at| (at, at)).collect() } else { Vec::new() };
    }
    let old: Vec<Bag> = old.map(Bag::of).collect();
    let new: Vec<Bag> = new.map(Bag::of).collect();
    let alike: Vec<usize> = old.iter().flat_map(|old| new.iter().map(|new| old.alike(new))).collect();
    // The most the lines from `(a, b)` on can have in common.
    let mut best = vec![0; (old.len() + 1) * (width + 1)];
    let at = |a: usize, b: usize| a * (width + 1) + b;
    for a in (0..old.len()).rev() {
        for b in (0..width).rev() {
            best[at(a, b)] = best[at(a + 1, b)].max(best[at(a, b + 1)]).max(alike[a * width + b] + best[at(a + 1, b + 1)]);
        }
    }
    let mut pairs = Vec::new();
    let (mut a, mut b) = (0, 0);
    while a < old.len() && b < width {
        let score = alike[a * width + b];
        if score > 0 && best[at(a, b)] == score + best[at(a + 1, b + 1)] {
            pairs.push((a as u32, b as u32));
            a += 1;
            b += 1;
        } else if best[at(a, b)] == best[at(a + 1, b)] {
            a += 1;
        } else {
            b += 1;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(old: &str, new: &str) -> Option<(Vec<String>, Vec<String>)> {
        let (removed, added) = compare(old.as_bytes(), new.as_bytes())?;
        let parts = |text: &str, marks: Marks| marks.into_iter().map(|range| text[range].to_string()).collect();
        Some((parts(old, removed), parts(new, added)))
    }

    fn some(old: &[&str], new: &[&str]) -> Option<(Vec<String>, Vec<String>)> {
        let owned = |parts: &[&str]| parts.iter().map(|part| part.to_string()).collect();
        Some((owned(old), owned(new)))
    }

    #[test]
    fn only_what_changed_in_a_line_is_marked() {
        assert_eq!(marked("const total = sum(items, 1);", "const total = sum(entries, 1));"), some(&["items"], &["entries", ")"]));
        assert_eq!(marked("import a from 'b';", "function other() {"), None);
        assert_eq!(compare(b"  x = 1", b"      x = 1").unwrap().0.len(), 1);
    }

    #[test]
    fn letters_of_any_script_are_words_and_other_characters_are_marked_alone() {
        assert_eq!(marked("Files you've left out", "Files you\u{2019}ve left out"), some(&["'"], &["\u{2019}"]));
        assert_eq!(marked("Saved - 3 files", "Saved \u{2013} 3 files"), some(&["-"], &["\u{2013}"]));
        assert_eq!(marked("title: \"設定を開く\", id: 12", "title: \"設定を閉じる\", id: 12"), some(&["設定を開く"], &["設定を閉じる"]));
        assert_eq!(marked("le résumé final est prêt", "le résumés final est prêt"), some(&["résumé"], &["résumés"]));
        // The same word with its accents as characters of their own.
        assert_eq!(marked("le re\u{301}sume\u{301} final est la", "le re\u{301}sume\u{301}s final est la"), some(&["re\u{301}sume\u{301}"], &["re\u{301}sume\u{301}s"]));
        // Latin-1, where é is one byte that isn't UTF-8.
        let (removed, added) = compare(b"name = \"caf\xe9\" + tail", b"name = \"caf\xe9s\" + tail").unwrap();
        assert_eq!((removed, added), (vec![8..12], vec![8..13]));
    }

    #[test]
    fn lines_pair_with_their_own_new_version_and_comments_between_them_with_nothing() {
        let old = [
            "if (current.status === \"closed\") return null;",
            "if (current.files.length === 0) return <Empty />;",
            "if (current.loading) return <Spinner size={16} />;",
        ];
        let new = [
            "// Nothing to show once the request was closed.",
            "if (current.status === \"closed\" || gone) return null;",
            "// The list comes after the details, so it can be empty for a moment.",
            "if (current.files.length === 0 && loaded) return <Empty />;",
            "// Reading takes a while the first time.",
            "if (current.loading) return <Spinner size={20} />;",
        ];
        let pairs = |old: &[&str], new: &[&str]| pair(old.iter().map(|line| line.as_bytes()), new.iter().map(|line| line.as_bytes()));
        assert_eq!(pairs(&old, &new), [(0, 1), (1, 3), (2, 5)]);
        assert_eq!(pairs(&new, &old), [(1, 0), (3, 1), (5, 2)]);
        assert_eq!(pairs(&old, &[]), []);

        let many = ["value = 1;"; 201];
        assert_eq!(pairs(&many, &many).len(), 201, "too many to compare, but as many on each side");
        assert_eq!(pairs(&many, &many[1..]), []);
    }
}
