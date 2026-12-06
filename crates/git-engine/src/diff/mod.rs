pub mod convert;
pub mod open;
pub mod rows;
pub mod sides;
pub mod stage;
pub mod text;
pub mod words;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use imara_diff::{Algorithm, IndentHeuristic, IndentLevel, InternedInput, Token, TokenSource};

use text::Text;

/// Above this many lines a faster method is used, which can find a few more changes than there are.
const CAREFUL_LINES: usize = 2_000_000;
/// A line that occurs more often than this on both sides counts as repeating.
const OFTEN: u32 = 32;
const MANY_REPEATING: u64 = 20_000;
const PIECE: usize = 2_500;
/// Histogram's time on a piece of a file without repeating lines grows with its square, so these stay short.
const UNIQUE_PIECE: usize = 200;
const MOST_THREADS: usize = 8;
/// Kept around the changed middle, so a change can still be moved to where it reads best.
const AROUND: u32 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Whitespace {
    #[default]
    Show,
    /// More or fewer spaces count as the same, and none at the end.
    IgnoreChanges,
    IgnoreAll,
}

/// Lines of the old text replaced by lines of the new. Either can be empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub old: Range<u32>,
    pub new: Range<u32>,
}

#[derive(Debug, Default)]
pub struct Diff {
    pub old: Text,
    pub new: Text,
    /// In order, and never touching each other.
    pub changes: Vec<Change>,
    pub added: u32,
    pub removed: u32,
    /// Worked out the first time a view asks, since most diffs made aren't drawn.
    moved: std::sync::OnceLock<Moved>,
}

/// Lines removed in one place and added in another, the same apart from indentation. Ranges in order on each side.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub old: Vec<Range<u32>>,
    pub new: Vec<Range<u32>>,
}

/// Past this many changed lines moves aren't looked for, since a diff that large is drawn in pieces anyway.
const MOST_MOVE_LINES: u32 = 200_000;
/// A run shorter than this, or with fewer letters and digits than that, is too likely to repeat by chance, like a
/// closing brace and a blank line.
const LEAST_MOVED_LINES: u32 = 3;
const LEAST_MOVED_LETTERS: usize = 20;
/// A line removed more often than this only continues a run, it doesn't start one.
const MOST_RUN_STARTS: usize = 16;

impl Diff {
    /// Takes as long as the text is large, so it belongs on a blocking thread.
    pub fn compute(old: Text, new: Text, whitespace: Whitespace) -> Self {
        let changes = changes(&old, &new, whitespace);
        let added = changes.iter().map(|change| change.new.len() as u32).sum();
        let removed = changes.iter().map(|change| change.old.len() as u32).sum();
        Self { old, new, changes, added, removed, moved: std::sync::OnceLock::new() }
    }

    pub fn memory(&self) -> usize {
        self.old.memory() + self.new.memory() + self.changes.len() * size_of::<Change>()
    }

    pub fn moved(&self) -> &Moved {
        self.moved.get_or_init(|| find_moved(self))
    }

    /// Whether a changed line of the old side (`new` false) or the new side was moved.
    pub fn is_moved(&self, new: bool, line: u32) -> bool {
        let ranges = if new { &self.moved().new } else { &self.moved().old };
        let at = ranges.partition_point(|range| range.end <= line);
        ranges.get(at).is_some_and(|range| range.contains(&line))
    }
}

/// Every added line is matched against the removed lines with the same content, indentation aside, and the longest
/// run of lines that follow on both sides is taken. A block moved and re-indented counts, the same block re-indented
/// where it was doesn't.
fn find_moved(diff: &Diff) -> Moved {
    if diff.added == 0 || diff.removed == 0 || diff.added + diff.removed > MOST_MOVE_LINES {
        return Moved::default();
    }
    fn key(text: &Text, line: u32) -> &[u8] {
        text.content(line).0.trim_ascii()
    }
    let (old_len, new_len) = (diff.old.len() as usize, diff.new.len() as usize);
    // Which change each changed line is in, plus one, 0 for unchanged lines.
    let mut old_change = vec![0u32; old_len];
    let mut new_change = vec![0u32; new_len];
    let mut removed: HashMap<&[u8], Vec<u32>> = HashMap::new();
    for (index, change) in diff.changes.iter().enumerate() {
        for line in change.old.clone() {
            old_change[line as usize] = index as u32 + 1;
            let content = key(&diff.old, line);
            if !content.is_empty() {
                removed.entry(content).or_default().push(line);
            }
        }
        for line in change.new.clone() {
            new_change[line as usize] = index as u32 + 1;
        }
    }
    let mut old_moved = vec![false; old_len];
    let mut new_moved = vec![false; new_len];
    for change in &diff.changes {
        let mut line = change.new.start;
        while line < change.new.end {
            let content = key(&diff.new, line);
            let starts = removed.get(content).filter(|starts| !content.is_empty() && starts.len() <= MOST_RUN_STARTS);
            let mut best = (0u32, 0u32);
            for &old in starts.into_iter().flatten() {
                let same_place = old_change[old as usize] == new_change[line as usize] && old - diff.changes[old_change[old as usize] as usize - 1].old.start == line - change.new.start;
                if same_place {
                    continue;
                }
                let mut length = 0;
                while (line + length) < change.new.end
                    && ((old + length) as usize) < old_len
                    && old_change[(old + length) as usize] != 0
                    && key(&diff.new, line + length) == key(&diff.old, old + length)
                {
                    length += 1;
                }
                if length > best.0 {
                    best = (length, old);
                }
            }
            let (length, old) = best;
            let letters: usize = (line..line + length).map(|at| key(&diff.new, at).iter().filter(|byte| byte.is_ascii_alphanumeric()).count()).sum();
            if length >= LEAST_MOVED_LINES && letters >= LEAST_MOVED_LETTERS {
                new_moved[line as usize..(line + length) as usize].fill(true);
                old_moved[old as usize..(old + length) as usize].fill(true);
                line += length;
            } else {
                line += 1;
            }
        }
    }
    Moved { old: runs(&old_moved), new: runs(&new_moved) }
}

fn runs(marked: &[bool]) -> Vec<Range<u32>> {
    let mut found: Vec<Range<u32>> = Vec::new();
    for (line, _) in marked.iter().enumerate().filter(|(_, marked)| **marked) {
        let line = line as u32;
        match found.last_mut() {
            Some(last) if last.end == line => last.end += 1,
            _ => found.push(line..line + 1),
        }
    }
    found
}

fn changes(old: &Text, new: &Text, whitespace: Whitespace) -> Vec<Change> {
    if old.is_empty() || new.is_empty() {
        let whole = Change { old: 0..old.len(), new: 0..new.len() };
        return if whole.old.is_empty() && whole.new.is_empty() { Vec::new() } else { vec![whole] };
    }
    if old.bytes() == new.bytes() {
        return Vec::new();
    }
    let (start, end) = if whitespace == Whitespace::Show { same_ends(old, new) } else { (0, 0) };
    let old_lines = Lines { text: old, range: start..old.len() - end, whitespace };
    let new_lines = Lines { text: new, range: start..new.len() - end, whitespace };
    let input = InternedInput::new(old_lines, new_lines);
    let (pieces, repeating) = pieces(&input);
    let threads = std::thread::available_parallelism().map_or(1, |threads| threads.get()).min(MOST_THREADS).min(pieces.len());
    let found: Vec<Vec<Change>> = if threads <= 1 {
        vec![compare_pieces(&input, &pieces, repeating)]
    } else {
        let input = &input;
        std::thread::scope(|scope| {
            let parts = pieces.chunks(pieces.len().div_ceil(threads)).map(|part| scope.spawn(move || compare_pieces(input, part, repeating)));
            let running: Vec<_> = parts.collect();
            running.into_iter().map(|part| part.join().expect("comparing a piece doesn't panic")).collect()
        })
    };

    let mut changes = joined(found.into_iter().flatten());
    if repeating && pieces.len() > 1 {
        changes = joined(across_cuts(&input, &pieces, changes));
    }
    for change in &mut changes {
        change.old = change.old.start + start..change.old.end + start;
        change.new = change.new.start + start..change.new.end + start;
    }
    changes
}

/// Changes that touch become one.
fn joined(found: impl IntoIterator<Item = Change>) -> Vec<Change> {
    let mut changes: Vec<Change> = Vec::new();
    for change in found {
        match changes.last_mut() {
            Some(last) if last.old.end == change.old.start && last.new.end == change.new.start => {
                last.old.end = change.old.end;
                last.new.end = change.new.end;
            }
            _ => changes.push(change),
        }
    }
    changes
}

/// A piece can't see the lines past its ends, so the lines around each cut are compared again in one go. The stretch
/// starts and ends between changes, where both sides are known to line up.
fn across_cuts<T: AsRef<[u8]>>(input: &InternedInput<T>, pieces: &[(Range<usize>, Range<usize>)], mut changes: Vec<Change>) -> Vec<Change> {
    const AROUND_CUT: u32 = 500;
    let lines = input.before.len() as u32;
    for (cut, _) in &pieces[1..] {
        let cut = cut.start as u32;
        let (from_old, from_new) = line_up(&changes, cut.saturating_sub(AROUND_CUT), true);
        let (to_old, to_new) = line_up(&changes, (cut + AROUND_CUT).min(lines), false);
        if from_old >= to_old && from_new >= to_new {
            continue;
        }
        let first = changes.partition_point(|change| change.old.start < from_old);
        let last = changes.partition_point(|change| change.old.start < to_old || (change.old.start == to_old && change.old.is_empty()));
        let fresh = compare_pieces(input, &[(from_old as usize..to_old as usize, from_new as usize..to_new as usize)], true);
        changes.splice(first..last, fresh);
    }
    changes
}

/// The place in the new text that lines up with `old`. Inside a change, or touching one, it moves to the change's start
/// (`back`) or end, so the change is taken whole.
fn line_up(changes: &[Change], old: u32, back: bool) -> (u32, u32) {
    let after = changes.partition_point(|change| change.old.end < old);
    let touching = changes[after..].iter().take_while(|change| change.old.start <= old);
    let found = if back { touching.take(1).last() } else { touching.last() };
    if let Some(change) = found {
        return if back { (change.old.start, change.new.start) } else { (change.old.end, change.new.end) };
    }
    // Past a change both sides line up again, moved by what it added or took away.
    match after.checked_sub(1).map(|before| &changes[before]) {
        Some(change) => (old, old - change.old.end + change.new.end),
        None => (old, old),
    }
}

/// Histogram is slow on repeating lines, and Myers leaves out the ones only one side has before it starts.
fn compare_pieces<T: AsRef<[u8]>>(input: &InternedInput<T>, pieces: &[(Range<usize>, Range<usize>)], repeating: bool) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut diff = imara_diff::Diff::default();
    let cut = pieces.len() > 1;
    let (mut numbers, mut local_before, mut local_after) = (HashMap::new(), Vec::new(), Vec::new());
    for (old, new) in pieces {
        let (before, after) = (&input.before[old.clone()], &input.after[new.clone()]);
        let algorithm = if repeating || before.len().max(after.len()) > CAREFUL_LINES { Algorithm::Myers } else { Algorithm::Histogram };
        if cut {
            // Comparing sets up a table as long as the tokens there are, so a piece gets numbers of its own.
            numbers.clear();
            renumber(before, &mut numbers, &mut local_before);
            renumber(after, &mut numbers, &mut local_after);
            diff.compute_with(algorithm, &local_before, &local_after, numbers.len() as u32);
        } else {
            diff.compute_with(algorithm, before, after, input.interner.num_tokens());
        }
        diff.postprocess_with(before, after, IndentHeuristic::new(|token| IndentLevel::for_ascii_line(input.interner[token].as_ref().iter().copied(), 8)));
        let (old, new) = (old.start as u32, new.start as u32);
        changes.extend(diff.hunks().map(|hunk| Change { old: hunk.before.start + old..hunk.before.end + old, new: hunk.after.start + new..hunk.after.end + new }));
    }
    changes
}

fn renumber(tokens: &[Token], numbers: &mut HashMap<u32, u32>, out: &mut Vec<Token>) {
    out.clear();
    for token in tokens {
        let next = numbers.len() as u32;
        out.push(Token(*numbers.entry(token.0).or_insert(next)));
    }
}

/// Lines that occur over and over can be lined up in so many ways that a large file would take minutes. One with many of
/// them is cut where a line occurs exactly once on both sides, and between those into pieces of a bounded size. True
/// when it's such a file.
///
/// A long file with changes between unique lines is cut at those lines too, since histogram takes time that grows with
/// the square of the lines there (a second for 10,000 changes in 30,000 lines, git's own too). Histogram lines them up
/// anyway and a change can't slide past one, so only where a change sits among equal lines next to a cut can differ.
fn pieces<T>(input: &InternedInput<T>) -> (Vec<(Range<usize>, Range<usize>)>, bool) {
    let (before, after) = (&input.before, &input.after);
    let whole = vec![(0..before.len(), 0..after.len())];
    let mut counts = vec![(0u32, 0u32); input.interner.num_tokens() as usize];
    before.iter().for_each(|token| counts[token.0 as usize].0 += 1);
    after.iter().for_each(|token| counts[token.0 as usize].1 += 1);
    let repeating: u64 = counts.iter().filter(|(old, new)| old.min(new) > &OFTEN).map(|(old, new)| u64::from(old + new)).sum();
    let repeating = repeating > MANY_REPEATING;
    if !repeating && before.len().max(after.len()) <= PIECE {
        return (whole, false);
    }
    let shortest = if repeating { PIECE } else { UNIQUE_PIECE };

    let mut place_in_new = vec![u32::MAX; counts.len()];
    for (place, token) in after.iter().enumerate() {
        if counts[token.0 as usize] == (1, 1) {
            place_in_new[token.0 as usize] = place as u32;
        }
    }
    let once = before.iter().enumerate().filter_map(|(old, token)| Some((old, place_in_new[token.0 as usize])).filter(|(_, new)| *new != u32::MAX).map(|(old, new)| (old, new as usize)));
    let anchors = in_order(&once.collect::<Vec<_>>());

    let mut pieces = Vec::new();
    let (mut old, mut new) = (0, 0);
    for (old_end, new_end) in anchors.into_iter().chain([(before.len(), after.len())]) {
        let is_end = (old_end, new_end) == (before.len(), after.len());
        // Anchors close to each other are left in one piece, so the cuts have as little say as possible.
        if !is_end && (old_end - old).max(new_end - new) < shortest {
            continue;
        }
        let (old_lines, new_lines) = (old_end - old, new_end - new);
        let parts = if repeating { (old_lines.max(new_lines)).div_ceil(PIECE * 2).max(1) } else { 1 };
        let mut from = (old, new);
        for part in 1..=parts {
            let to = if part == parts {
                (old_end, new_end)
            } else {
                let guess = (old + old_lines * part / parts, new + new_lines * part / parts);
                matching_cut(before, after, guess, from, (old_end, new_end))
            };
            pieces.push((from.0..to.0, from.1..to.1));
            from = to;
        }
        (old, new) = (old_end, new_end);
    }
    (pieces, repeating)
}

/// Where a cut between two anchors goes, near `guess`: where the lines around it are the same on both sides, so it
/// falls between lines that belong together. Placing it by share alone cuts through lines that moved, once lines were
/// added or removed before it, and they then show as changed.
fn matching_cut(before: &[Token], after: &[Token], guess: (usize, usize), low: (usize, usize), high: (usize, usize)) -> (usize, usize) {
    const AROUND: usize = 8;
    const REACH: usize = 2_000;
    let old = guess.0;
    if old < low.0 + AROUND || old + AROUND > high.0 {
        return guess;
    }
    let around_old = &before[old - AROUND..old + AROUND];
    let fits = |new: usize| new >= low.1 + AROUND && new + AROUND <= high.1 && after[new - AROUND..new + AROUND] == *around_old;
    for distance in 0..=REACH {
        if let Some(new) = guess.1.checked_add(distance).filter(|new| fits(*new)) {
            return (old, new);
        }
        if let Some(new) = guess.1.checked_sub(distance).filter(|new| distance > 0 && fits(*new)) {
            return (old, new);
        }
    }
    guess
}

/// The longest run of pairs that goes up on both sides. They go up on the first already.
fn in_order(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (index, (_, new)) in pairs.iter().enumerate() {
        let length = ends.partition_point(|end| pairs[*end].1 < *new);
        before.push(length.checked_sub(1).map(|last| ends[last]));
        match ends.get_mut(length) {
            Some(end) => *end = index,
            None => ends.push(index),
        }
    }
    let mut found = Vec::with_capacity(ends.len());
    let mut at = ends.last().copied();
    while let Some(index) = at {
        found.push(pairs[index]);
        at = before[index];
    }
    found.reverse();
    found
}

/// How many lines are the same at the start and at the end, less a few kept around the change.
fn same_ends(old: &Text, new: &Text) -> (u32, u32) {
    const STEP: usize = 4096;
    let (a, b) = (old.bytes(), new.bytes());
    let shorter = a.len().min(b.len());
    let mut same = 0;
    while same + STEP <= shorter && a[same..same + STEP] == b[same..same + STEP] {
        same += STEP;
    }
    same += a[same..shorter].iter().zip(&b[same..shorter]).take_while(|(a, b)| a == b).count();
    let start = old.lines_before(same).min(new.lines_before(same));

    let mut tail = 0;
    while tail + STEP <= shorter && a[a.len() - tail - STEP..a.len() - tail] == b[b.len() - tail - STEP..b.len() - tail] {
        tail += STEP;
    }
    tail += a[..a.len() - tail].iter().rev().zip(b[..b.len() - tail].iter().rev()).take_while(|(a, b)| a == b).count();
    let end = old.lines_from(a.len() - tail).min(new.lines_from(b.len() - tail));

    let start = start.saturating_sub(AROUND);
    let end = end.saturating_sub(AROUND).min(old.len().min(new.len()) - start);
    (start, end)
}

struct Lines<'a> {
    text: &'a Text,
    range: Range<u32>,
    whitespace: Whitespace,
}

impl<'a> TokenSource for Lines<'a> {
    type Token = Line<'a>;
    type Tokenizer = LineIter<'a>;

    fn tokenize(&self) -> LineIter<'a> {
        LineIter { text: self.text, range: self.range.clone(), whitespace: self.whitespace }
    }

    fn estimate_tokens(&self) -> u32 {
        self.range.len() as u32
    }
}

struct LineIter<'a> {
    text: &'a Text,
    range: Range<u32>,
    whitespace: Whitespace,
}

impl<'a> Iterator for LineIter<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        self.range.next().map(|line| Line { bytes: self.text.line(line), whitespace: self.whitespace })
    }
}

struct Line<'a> {
    bytes: &'a [u8],
    whitespace: Whitespace,
}

impl Line<'_> {
    /// The line as it's compared when whitespace doesn't all count.
    fn compared(&self) -> impl Iterator<Item = u8> + '_ {
        let all = self.whitespace == Whitespace::IgnoreAll;
        let bytes = self.bytes.trim_ascii_end();
        let spaced = bytes.iter().enumerate().filter_map(move |(at, byte)| {
            if !byte.is_ascii_whitespace() {
                return Some(*byte);
            }
            let first = at == 0 || !bytes[at - 1].is_ascii_whitespace();
            (!all && first).then_some(b' ')
        });
        spaced
    }
}

impl PartialEq for Line<'_> {
    fn eq(&self, other: &Self) -> bool {
        if self.whitespace == Whitespace::Show { self.bytes == other.bytes } else { self.compared().eq(other.compared()) }
    }
}

impl Eq for Line<'_> {}

impl Hash for Line<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if self.whitespace == Whitespace::Show {
            self.bytes.hash(state);
        } else {
            self.compared().for_each(|byte| state.write_u8(byte));
        }
    }
}

impl AsRef<[u8]> for Line<'_> {
    fn as_ref(&self) -> &[u8] {
        self.bytes
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn diff(old: &str, new: &str) -> Diff {
        Diff::compute(Text::new(old.into()), Text::new(new.into()), Whitespace::Show)
    }

    #[test]
    fn a_function_moved_down_and_indented_is_moved_on_both_sides_and_its_new_lines_are_not() {
        let helper = "function helper(value) {\n  const doubled = value * 2;\n  return doubled + offset;\n}\n";
        let main = "function main() {\n  run();\n}\n";
        let old = format!("{helper}\n{main}");
        // Moved below main and into a namespace, so one level deeper, with a new line of its own after it.
        let indented: String = helper.lines().map(|line| format!("  {line}\n")).collect();
        let new = format!("{main}\nnamespace tools {{\n{indented}  export const added = true;\n}}\n");
        let found = diff(&old, &new);
        let moved = found.moved();
        assert_eq!(moved.old, [0..4]);
        assert_eq!(moved.new.len(), 1);
        let shown: Vec<&str> = moved.new[0].clone().map(|line| std::str::from_utf8(found.new.content(line).0).unwrap().trim()).collect();
        assert_eq!(shown, ["function helper(value) {", "const doubled = value * 2;", "return doubled + offset;", "}"]);
        assert!(!found.is_moved(true, moved.new[0].end), "the export after it was added, not moved");
    }

    #[test]
    fn short_runs_and_blocks_reindented_where_they_were_dont_count_as_moved() {
        // Braces and blank lines repeat by chance.
        let found = diff("a\n}\n\n}\nb\n", "b\n}\n\n}\na\n");
        assert!(found.moved().new.is_empty());
        // The same lines one level deeper, in their old place.
        let block = "let first = compute(one);\nlet second = compute(two);\nlet third = compute(three);\n";
        let indented: String = block.lines().map(|line| format!("    {line}\n")).collect();
        let found = diff(&format!("start\n{block}end\n"), &format!("start\n{indented}end\n"));
        assert_eq!(found.changes.len(), 1);
        assert!(found.moved().old.is_empty() && found.moved().new.is_empty());
    }

    /// Small numbers without a crate for them.
    pub struct Random(pub u64);

    impl Random {
        pub fn below(&mut self, limit: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % limit
        }

        /// Lines that repeat a lot, so there's more than one way to line them up.
        pub fn text(&mut self, lines: u64) -> String {
            let mut text: String = (0..lines).map(|_| format!("line {}\n", self.below(6))).collect();
            if self.below(3) == 0 {
                text.pop();
            }
            text
        }

        pub fn edited(&mut self, text: &str) -> String {
            let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
            for _ in 0..self.below(6) {
                let at = self.below(lines.len() as u64 + 1) as usize;
                match self.below(3) {
                    0 => lines.insert(at, format!("line {}\n", self.below(6))),
                    _ if at < lines.len() => {
                        lines.remove(at);
                    }
                    _ => {}
                }
            }
            lines.concat()
        }
    }

    pub fn rebuilt(diff: &Diff) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = 0;
        for change in &diff.changes {
            out.extend_from_slice(diff.old.lines(at, change.old.start));
            out.extend_from_slice(diff.new.lines(change.new.start, change.new.end));
            at = change.old.end;
        }
        out.extend_from_slice(diff.old.lines(at, diff.old.len()));
        out
    }

    #[test]
    fn the_old_text_with_the_changes_is_the_new_text() {
        let mut random = Random(42);
        for round in 0..3000 {
            let lines = random.below(if round % 10 == 0 { 2000 } else { 40 });
            let old = random.text(lines);
            let new = random.edited(&old);
            let diff = diff(&old, &new);
            assert_eq!(String::from_utf8(rebuilt(&diff)).unwrap(), new, "from {old:?}");
            for pair in diff.changes.windows(2) {
                assert!(pair[0].old.end < pair[1].old.start && pair[0].new.end < pair[1].new.start, "changes touch");
            }
            assert_eq!(old == new, diff.changes.is_empty());
        }
    }

    #[test]
    fn a_large_text_of_repeating_lines_still_comes_out_right() {
        let mut random = Random(9);
        for unique_every in [0, 7, 5000] {
            let line = |random: &mut Random, number: u64| if unique_every > 0 && number % unique_every == 0 { format!("only {number}\n") } else { format!("line {}\n", random.below(20)) };
            let old: String = (0..60_000).map(|number| line(&mut random, number)).collect();
            let mut lines: Vec<&str> = old.split_inclusive('\n').collect();
            for _ in 0..300 {
                let at = random.below(lines.len() as u64) as usize;
                if random.below(2) == 0 {
                    lines.insert(at, "line 3\n");
                } else {
                    lines.remove(at);
                }
            }
            let new = lines.concat();
            let diff = diff(&old, &new);
            assert!(rebuilt(&diff) == new.as_bytes());
            assert!(diff.changes.windows(2).all(|pair| pair[0].old.end < pair[1].old.start && pair[0].new.end < pair[1].new.start), "changes touch");
            assert!(diff.added + diff.removed < 3_000, "{} and {} for 300 edits", diff.added, diff.removed);
        }
    }

    #[test]
    fn a_long_file_with_many_edits_has_no_more_changes_than_a_whole_comparison_finds() {
        let mut random = Random(77);
        let old: String = (0..1500).map(|function| format!("fn step_{function}() {{\n    let value = compute({function});\n    record(value, {function});\n}}\n\n")).collect();
        let mut lines: Vec<String> = old.split_inclusive('\n').map(str::to_string).collect();
        for edit in 0..2000 {
            let at = random.below(lines.len() as u64) as usize;
            match random.below(4) {
                0 => lines[at] = format!("    let value = changed({edit});\n"),
                1 => lines.splice(at..at, ["    // note\n".to_string(), "    record(0, 0);\n".to_string()]).for_each(drop),
                2 => lines.splice(at..at, ["}\n".to_string(), "\n".to_string()]).for_each(drop),
                _ => {
                    lines.remove(at);
                }
            }
        }
        let new = lines.concat();
        let (old_text, new_text) = (Text::new(old.clone().into_bytes()), Text::new(new.clone().into_bytes()));
        let line_source = |text| Lines { text, range: 0..text.len(), whitespace: Whitespace::Show };
        let input = InternedInput::new(line_source(&old_text), line_source(&new_text));
        let whole = compare_pieces(&input, &[(0..input.before.len(), 0..input.after.len())], false);
        let found = diff(&old, &new);
        assert!(found.changes.len() > 1000);
        assert!(rebuilt(&found) == new.as_bytes());
        let total = |changes: &[Change]| changes.iter().map(|change| change.old.len() + change.new.len()).sum::<usize>();
        assert!(total(&found.changes) <= total(&whole), "{} changed lines against {} compared whole", total(&found.changes), total(&whole));
    }

    /// Changed lines with the cuts, and without them.
    fn with_and_without_cuts(old: &str, new: &str) -> (usize, usize, std::time::Duration) {
        let total = |changes: &[Change]| changes.iter().map(|change| change.old.len() + change.new.len()).sum::<usize>();
        let start = std::time::Instant::now();
        let cut = diff(old, new);
        let took = start.elapsed();
        assert!(rebuilt(&cut) == new.as_bytes());
        let (old_text, new_text) = (Text::new(old.as_bytes().to_vec()), Text::new(new.as_bytes().to_vec()));
        let line_source = |text| Lines { text, range: 0..text.len(), whitespace: Whitespace::Show };
        let input = InternedInput::new(line_source(&old_text), line_source(&new_text));
        let whole = compare_pieces(&input, &[(0..input.before.len(), 0..input.after.len())], true);
        (total(&cut.changes), total(&whole), took)
    }

    #[test]
    #[ignore = "measures, run with --release"]
    fn cutting_a_repetitive_file_adds_few_changed_lines() {
        let mut random = Random(5);
        let mut cases: Vec<(&str, String, String)> = Vec::new();

        let lines: Vec<String> = (0..200_000).map(|_| format!("}} // {}\n", random.below(50))).collect();
        let mut edited = lines.clone();
        for _ in 0..3000 {
            let at = random.below(edited.len() as u64) as usize;
            match random.below(3) {
                0 => edited.insert(at, format!("}} // {}\n", random.below(50))),
                1 => {
                    edited.remove(at);
                }
                _ => edited[at] = format!("}} // {}\n", random.below(50)),
            }
        }
        cases.push(("an edited file of 50 repeating lines", lines.concat(), edited.concat()));

        let unrelated = |random: &mut Random| (0..40_000).map(|_| format!("}} // {}\n", random.below(50))).collect::<String>();
        cases.push(("two unrelated files of 50 repeating lines", unrelated(&mut random), unrelated(&mut random)));

        let code = |word: &str| (0..200_000).map(|number| match number % 7 {
            5 => "}\n".to_string(),
            6 => "\n".to_string(),
            _ => format!("export const value{number} = {word}({number});\n"),
        }).collect::<String>();
        cases.push(("code with most lines changed", code("compute"), code("computeAgain")));

        let mut over = Vec::new();
        for (what, old, new) in &cases {
            let (cut, whole, took) = with_and_without_cuts(old, new);
            let extra = (cut as f64 - whole as f64) / whole as f64 * 100.0;
            println!("{what}: {cut} changed lines cut, {whole} whole, {extra:+.2}%, {took:.1?}");
            if extra > 2.0 {
                over.push(*what);
            }
        }
        assert!(over.is_empty(), "more than 2% over: {over:?}");
    }

    #[test]
    fn a_change_is_found_wherever_it_is_in_a_long_text() {
        let old: String = (0..5000).map(|line| format!("line {line}\n")).collect();
        for at in [0, 1, 199, 200, 201, 2500, 4798, 4799, 4800, 4999] {
            let new = old.replace(&format!("line {at}\n"), "changed\n");
            let diff = diff(&old, &new);
            assert_eq!(diff.changes, [Change { old: at..at + 1, new: at..at + 1 }]);
        }
        assert_eq!(diff(&old, old.strip_suffix('\n').unwrap()).changes, [Change { old: 4999..5000, new: 4999..5000 }]);
    }

    #[test]
    fn whitespace_can_be_left_out_of_the_comparison() {
        let (old, new) = ("if a {\n  b;\n}\nx  y\nz\n", "if a {\n\tb;  \n}\nx y\nz z\n");
        let changed = |whitespace| Diff::compute(Text::new(old.into()), Text::new(new.into()), whitespace).changes.iter().map(|change| change.new.start).collect::<Vec<_>>();
        assert_eq!(changed(Whitespace::Show), [1, 3]);
        assert_eq!(changed(Whitespace::IgnoreChanges), [4]);
        assert_eq!(changed(Whitespace::IgnoreAll), [4]);
        let joined = Diff::compute(Text::new("ab\n".into()), Text::new("a b\n".into()), Whitespace::IgnoreAll);
        assert!(joined.changes.is_empty());
        assert_eq!(Diff::compute(Text::new("ab\n".into()), Text::new("a b\n".into()), Whitespace::IgnoreChanges).added, 1);
    }
}
