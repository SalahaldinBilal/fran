//! A diff laid out as rows. Only the rows asked for are made.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::stage::Picks;
use super::text::{Drawing, Ending, Text, byte_at, height, lossy, most_columns};
use super::{Change, Diff, words};

/// Longer lines are cut on screen.
const LONGEST: usize = 5_000;
const HEADING_SEARCH: u32 = 2_000;
const HEADING_LENGTH: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Unified,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub mode: Mode,
    /// Unchanged lines around a change.
    pub context: u32,
    pub tab: u32,
    /// Columns a line can take before it wraps. In split mode that's for each half.
    pub wrap: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SideName {
    Old,
    New,
}

/// A place in the drawn text. `column` counts UTF-16 units over all of a wrapped line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub row: u32,
    pub column: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reveal {
    /// From the gap's start down.
    Down(u32),
    /// From its end up.
    Up(u32),
    All,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    /// Counted from 0.
    pub line: u32,
    pub text: String,
    pub shifts: Vec<(u32, u32)>,
    pub marks: Vec<(u32, u32)>,
    pub odd: Vec<(u32, u32)>,
    pub breaks: Vec<u32>,
    /// Columns the rows after the first are drawn in by.
    pub indent: u32,
    /// The line has no line break at its end, like only a last line can.
    pub no_newline: bool,
    pub carriage_return: bool,
    /// The whole line's length in bytes, when it's cut.
    pub cut: Option<u32>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RowContent {
    /// Lines that aren't shown.
    #[serde(rename_all = "camelCase")]
    Gap { old: u32, new: u32, lines: u32, heading: Option<String> },
    /// The numbers are the same line on both sides. `oldCell` is set in split mode when only whitespace differs.
    #[serde(rename_all = "camelCase")]
    Same { old: u32, cell: Cell, old_cell: Option<Cell> },
    Removed { cell: Cell },
    Added { cell: Cell },
    /// Split mode only. Either side can be missing.
    Pair { old: Option<Cell>, new: Option<Cell> },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub row: u32,
    /// In drawn lines from the top, with wrapping.
    pub y: u32,
    pub height: u32,
    /// The change this row belongs to.
    pub change: Option<u32>,
    pub content: RowContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Gap { old: u32, new: u32, lines: u32 },
    Same { old: u32, new: u32, lines: u32 },
    Change(u32),
}

#[derive(Debug, Clone)]
struct Placed {
    row: u32,
    segment: Segment,
}

/// One row without its text.
enum Place {
    Gap { old: u32, new: u32, lines: u32 },
    Same { old: u32, new: u32 },
    Old { change: u32, line: u32 },
    New { change: u32, line: u32 },
    Pair { change: u32, old: Option<u32>, new: Option<u32> },
}

pub struct View {
    diff: Arc<Diff>,
    options: Options,
    /// Lines of the new text shown although they're far from a change.
    revealed: Vec<Range<u32>>,
    /// Lines of the new text left out of changes, like the original lines of a conflict.
    folded: Vec<Range<u32>>,
    /// For each change with folded lines, the new lines still shown.
    shown_new: Vec<Option<Vec<u32>>>,
    segments: Vec<Placed>,
    rows: u32,
    /// With wrapping, the first drawn line of each row, and the end.
    tops: Option<Vec<u32>>,
    columns: u32,
    /// For each change drawn so far, which of its old lines became which new one.
    pairs: RefCell<HashMap<u32, Vec<(u32, u32)>>>,
}

impl View {
    pub fn new(diff: Arc<Diff>, options: Options) -> Self {
        let mut view = Self {
            diff,
            options,
            revealed: Vec::new(),
            folded: Vec::new(),
            shown_new: Vec::new(),
            segments: Vec::new(),
            rows: 0,
            tops: None,
            columns: 0,
            pairs: RefCell::default(),
        };
        view.lay_out();
        view
    }

    pub fn diff(&self) -> &Arc<Diff> {
        &self.diff
    }

    /// Drawn lines in total.
    pub fn height(&self) -> u32 {
        self.tops.as_ref().and_then(|tops| tops.last().copied()).unwrap_or(self.rows)
    }

    /// At least as wide as the widest line that can be shown.
    pub fn columns(&self) -> u32 {
        self.columns
    }

    pub fn set_options(&mut self, options: Options) {
        if self.options != options {
            if self.options.tab != options.tab {
                self.columns = 0;
            }
            self.options = options;
            self.lay_out();
        }
    }

    /// `gap` is the first hidden line of the new text.
    pub fn reveal(&mut self, gap: u32, reveal: Reveal) {
        let found = self.segments.iter().find_map(|placed| match placed.segment {
            Segment::Gap { new, lines, .. } if new == gap => Some(new..new + lines),
            _ => None,
        });
        let Some(hidden) = found else {
            return;
        };
        let shown = match reveal {
            Reveal::Down(lines) => hidden.start..hidden.end.min(hidden.start.saturating_add(lines)),
            Reveal::Up(lines) => hidden.start.max(hidden.end.saturating_sub(lines))..hidden.end,
            Reveal::All => hidden,
        };
        self.revealed.push(shown);
        self.lay_out();
    }

    /// Only lines inside changes fold. Replaces what was folded before.
    pub fn fold(&mut self, lines: Vec<Range<u32>>) {
        if self.folded != lines {
            self.folded = lines;
            self.lay_out();
        }
    }

    fn new_count(&self, index: u32) -> u32 {
        match &self.shown_new[index as usize] {
            Some(shown) => shown.len() as u32,
            None => self.diff.changes[index as usize].new.len() as u32,
        }
    }

    fn new_line_at(&self, index: u32, offset: u32) -> u32 {
        match &self.shown_new[index as usize] {
            Some(shown) => shown[offset as usize],
            None => self.diff.changes[index as usize].new.start + offset,
        }
    }

    fn change_rows(&self, index: u32) -> u32 {
        let old = self.diff.changes[index as usize].old.len() as u32;
        match self.options.mode {
            Mode::Unified => old + self.new_count(index),
            Mode::Split => old.max(self.new_count(index)),
        }
    }

    fn lay_out(&mut self) {
        let diff = self.diff.clone();
        self.segments.clear();
        self.rows = 0;
        self.shown_new = diff
            .changes
            .iter()
            .map(|change| {
                let hidden = |line: &u32| self.folded.iter().any(|range| range.contains(line));
                change.new.clone().any(|line| hidden(&line)).then(|| change.new.clone().filter(|line| !hidden(line)).collect())
            })
            .collect();
        let (mut old, mut new) = (0, 0);
        for (index, change) in diff.changes.iter().enumerate() {
            self.place_same(old, new, change.new.start - new, index > 0, true);
            let rows = self.change_rows(index as u32);
            self.place(Segment::Change(index as u32), rows);
            (old, new) = (change.old.end, change.new.end);
        }
        self.place_same(old, new, diff.new.len() - new, !diff.changes.is_empty(), false);
        self.measure();
    }

    fn place(&mut self, segment: Segment, rows: u32) {
        if rows > 0 {
            self.segments.push(Placed { row: self.rows, segment });
            self.rows += rows;
        }
    }

    /// A run of unchanged lines: the ones near a change or revealed are shown, the rest become gaps.
    fn place_same(&mut self, old: u32, new: u32, lines: u32, after_change: bool, before_change: bool) {
        let end = new + lines;
        let mut shown: Vec<Range<u32>> = Vec::new();
        if after_change {
            shown.push(new..end.min(new + self.options.context));
        }
        if before_change {
            shown.push(new.max(end.saturating_sub(self.options.context))..end);
        }
        shown.extend(self.revealed.iter().map(|range| range.start.max(new)..range.end.min(end)));
        shown.retain(|range| !range.is_empty());
        shown.sort_by_key(|range| range.start);

        let mut at = new;
        let gap = |view: &mut Self, from: u32, to: u32| match to - from {
            0 => {}
            // A gap takes as much room as the line it would hide.
            1 => view.place(Segment::Same { old: old + from - new, new: from, lines: 1 }, 1),
            lines => view.place(Segment::Gap { old: old + from - new, new: from, lines }, 1),
        };
        for range in shown {
            if range.start > at {
                gap(self, at, range.start);
                at = range.start;
            }
            if range.end > at {
                self.place(Segment::Same { old: old + at - new, new: at, lines: range.end - at }, range.end - at);
                at = range.end;
            }
        }
        gap(self, at, end);
    }

    fn measure(&mut self) {
        let diff = self.diff.clone();
        let tab = self.options.tab;
        let widest = |text: &Text| (0..text.len()).map(|line| most_columns(&text.line(line)[..text.line(line).len().min(LONGEST)], tab)).max().unwrap_or(0);
        if self.columns == 0 {
            self.columns = widest(&diff.old).max(widest(&diff.new));
        }
        let wrap = self.options.wrap.filter(|wrap| *wrap > 0 && self.columns > *wrap);
        self.tops = wrap.map(|wrap| {
            let mut tops = Vec::with_capacity(self.rows as usize + 1);
            let mut top = 0;
            for placed in &self.segments {
                for row in placed.row..self.end_of(placed) {
                    tops.push(top);
                    top += self.height_of(&self.place_in(placed, row), tab, wrap);
                }
            }
            tops.push(top);
            tops
        });
    }

    fn height_of(&self, place: &Place, tab: u32, wrap: u32) -> u32 {
        let of = |text: &Text, line: u32| {
            let (bytes, _) = text.content(line);
            height(&bytes[..cut_at(bytes)], tab, wrap)
        };
        match place {
            Place::Gap { .. } => 1,
            Place::Same { old, new } if self.differs_in_whitespace(*old, *new) => of(&self.diff.old, *old).max(of(&self.diff.new, *new)),
            Place::Same { new, .. } | Place::New { line: new, .. } => of(&self.diff.new, *new),
            Place::Old { line, .. } => of(&self.diff.old, *line),
            Place::Pair { old, new, .. } => old.map_or(1, |line| of(&self.diff.old, line)).max(new.map_or(1, |line| of(&self.diff.new, line))),
        }
    }

    fn differs_in_whitespace(&self, old: u32, new: u32) -> bool {
        self.options.mode == Mode::Split && self.diff.old.line(old) != self.diff.new.line(new)
    }

    fn end_of(&self, placed: &Placed) -> u32 {
        placed.row
            + match &placed.segment {
                Segment::Gap { .. } => 1,
                Segment::Same { lines, .. } => *lines,
                Segment::Change(index) => self.change_rows(*index),
            }
    }

    fn place_in(&self, placed: &Placed, row: u32) -> Place {
        let offset = row - placed.row;
        match &placed.segment {
            Segment::Gap { old, new, lines } => Place::Gap { old: *old, new: *new, lines: *lines },
            Segment::Same { old, new, .. } => Place::Same { old: old + offset, new: new + offset },
            Segment::Change(index) => {
                let old = &self.diff.changes[*index as usize].old;
                match self.options.mode {
                    Mode::Unified if offset < old.len() as u32 => Place::Old { change: *index, line: old.start + offset },
                    Mode::Unified => Place::New { change: *index, line: self.new_line_at(*index, offset - old.len() as u32) },
                    Mode::Split => {
                        let old = (offset < old.len() as u32).then_some(old.start + offset);
                        let new = (offset < self.new_count(*index)).then(|| self.new_line_at(*index, offset));
                        Place::Pair { change: *index, old, new }
                    }
                }
            }
        }
    }

    fn place_of(&self, row: u32) -> Place {
        let index = self.segments.partition_point(|placed| placed.row <= row) - 1;
        self.place_in(&self.segments[index], row)
    }

    fn row_at(&self, y: u32) -> u32 {
        match &self.tops {
            Some(tops) => (tops.partition_point(|top| *top <= y) as u32).saturating_sub(1).min(self.rows.saturating_sub(1)),
            None => y,
        }
    }

    /// The rows that cover the drawn lines from `from` up to `to`.
    pub fn rows(&self, from: u32, to: u32) -> Vec<Row> {
        let to = to.min(self.height());
        if from >= to {
            return Vec::new();
        }
        (self.row_at(from)..=self.row_at(to - 1)).map(|row| self.row(row)).collect()
    }

    /// The first drawn line of the next or previous change.
    pub fn change_from(&self, y: u32, forward: bool) -> Option<u32> {
        let tops = self.segments.iter().filter(|placed| matches!(placed.segment, Segment::Change(_))).map(|placed| self.top(placed.row));
        if forward { tops.skip_while(|top| *top <= y).next() } else { tops.take_while(|top| *top < y).last() }
    }

    /// The first drawn line showing this line of the new text. A line hidden in a gap is where the gap is.
    pub fn top_of_new_line(&self, line: u32) -> Option<u32> {
        self.segments.iter().find_map(|placed| {
            let row = match &placed.segment {
                Segment::Gap { new, lines, .. } if (*new..new + lines).contains(&line) => placed.row,
                Segment::Same { new, lines, .. } if (*new..new + lines).contains(&line) => placed.row + line - new,
                Segment::Change(index) => {
                    let change = &self.diff.changes[*index as usize];
                    if !change.new.contains(&line) {
                        return None;
                    }
                    let before = if self.options.mode == Mode::Unified { change.old.len() as u32 } else { 0 };
                    let offset = match &self.shown_new[*index as usize] {
                        // A folded line is where the shown line before it is.
                        Some(shown) => shown.partition_point(|shown| *shown <= line).saturating_sub(1) as u32,
                        None => line - change.new.start,
                    };
                    placed.row + before + offset
                }
                _ => return None,
            };
            Some(self.top(row))
        })
    }

    fn top(&self, row: u32) -> u32 {
        self.tops.as_ref().map_or(row, |tops| tops[row as usize])
    }

    fn row(&self, row: u32) -> Row {
        let place = self.place_of(row);
        let y = self.top(row);
        let height = self.tops.as_ref().map_or(1, |tops| tops[row as usize + 1] - y);
        let change = match place {
            Place::Old { change, .. } | Place::New { change, .. } | Place::Pair { change, .. } => Some(change),
            _ => None,
        };
        let content = match place {
            Place::Gap { old, new, lines } => RowContent::Gap { old, new, lines, heading: self.heading(new + lines) },
            Place::Same { old, new } => RowContent::Same {
                old,
                cell: self.cell(&self.diff.new, new, &[]),
                old_cell: self.differs_in_whitespace(old, new).then(|| self.cell(&self.diff.old, old, &[])),
            },
            Place::Old { change, line } => RowContent::Removed { cell: self.changed_cell(change, SideName::Old, line) },
            Place::New { change, line } => RowContent::Added { cell: self.changed_cell(change, SideName::New, line) },
            Place::Pair { change, old, new } => {
                RowContent::Pair { old: old.map(|line| self.changed_cell(change, SideName::Old, line)), new: new.map(|line| self.changed_cell(change, SideName::New, line)) }
            }
        };
        Row { row, y, height, change, content }
    }

    /// A line with the parts marked that changed from its other version, when it has one.
    fn changed_cell(&self, change: u32, side: SideName, line: u32) -> Cell {
        let Change { old, new } = &self.diff.changes[change as usize];
        let is_old = side == SideName::Old;
        let mut pairs = self.pairs.borrow_mut();
        let pairs = pairs.entry(change).or_insert_with(|| {
            words::pair(old.clone().map(|line| self.diff.old.content(line).0), new.clone().map(|line| self.diff.new.content(line).0))
        });
        let place = line - if is_old { old.start } else { new.start };
        let marks = pairs.binary_search_by_key(&place, |pair| if is_old { pair.0 } else { pair.1 }).ok().and_then(|at| {
            let (old_place, new_place) = pairs[at];
            words::compare(self.diff.old.content(old.start + old_place).0, self.diff.new.content(new.start + new_place).0)
        });
        let (removed, added) = marks.unwrap_or_default();
        if is_old { self.cell(&self.diff.old, line, &removed) } else { self.cell(&self.diff.new, line, &added) }
    }

    fn cell(&self, text: &Text, line: u32, marks: &[Range<usize>]) -> Cell {
        let (bytes, ending) = text.content(line);
        let end = cut_at(bytes);
        let wanted: Vec<usize> = marks.iter().flat_map(|range| [range.start, range.end]).collect();
        let wrap = self.options.wrap.filter(|_| self.tops.is_some());
        let shown = Drawing { tab: self.options.tab, wrap, wanted: &wanted }.draw(&bytes[..end]);
        Cell {
            line,
            marks: shown.at.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect(),
            text: shown.text,
            shifts: shown.shifts,
            odd: shown.odd,
            breaks: shown.breaks,
            indent: shown.indent,
            no_newline: ending == Ending::None,
            carriage_return: ending == Ending::CrLf,
            cut: (end < bytes.len()).then_some(bytes.len() as u32),
        }
    }

    /// The last line before a gap's end that starts something, like git shows after `@@`.
    fn heading(&self, before: u32) -> Option<String> {
        let starts = |line: &[u8]| line.first().is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$' | b'#' | b'@' | b'['));
        let line = (before.saturating_sub(HEADING_SEARCH)..before).rev().map(|line| self.diff.new.content(line).0).find(|line| starts(line))?;
        Some(lossy(&line[..line.len().min(HEADING_LENGTH)]).trim_end().to_string())
    }

    /// The changed lines in these drawn lines, on one side or both.
    pub fn picks(&self, from: u32, to: u32, side: Option<SideName>) -> Picks {
        let mut picks = Picks::default();
        let to = to.min(self.height());
        if from >= to {
            return picks;
        }
        for row in self.row_at(from)..=self.row_at(to - 1) {
            match self.place_of(row) {
                Place::Old { line, .. } => picks.add_old(line),
                Place::New { line, .. } => picks.add_new(line),
                Place::Pair { old, new, .. } => {
                    if let Some(line) = old.filter(|_| side != Some(SideName::New)) {
                        picks.add_old(line);
                    }
                    if let Some(line) = new.filter(|_| side != Some(SideName::Old)) {
                        picks.add_new(line);
                    }
                }
                Place::Gap { .. } | Place::Same { .. } => {}
            }
        }
        picks
    }

    pub fn change_picks(&self, change: u32) -> Picks {
        let Some(Change { old, new }) = self.diff.changes.get(change as usize) else {
            return Picks::default();
        };
        let some = |range: &Range<u32>| if range.is_empty() { Vec::new() } else { vec![range.clone()] };
        Picks { old: some(old), new: some(new) }
    }

    /// The text between two places, as it is in the file. In split mode only of `side`.
    pub fn copy(&self, from: Point, to: Point, side: SideName) -> String {
        if self.rows == 0 {
            return String::new();
        }
        let (from, to) = if (from.row, from.column) <= (to.row, to.column) { (from, to) } else { (to, from) };
        let mut lines: Vec<String> = Vec::new();
        for row in from.row..=to.row.min(self.rows.saturating_sub(1)) {
            let line = match self.place_of(row) {
                Place::Gap { .. } => None,
                Place::Same { old, .. } if self.options.mode == Mode::Split && side == SideName::Old => Some((&self.diff.old, old)),
                Place::Same { new, .. } => Some((&self.diff.new, new)),
                Place::Old { line, .. } => Some((&self.diff.old, line)),
                Place::New { line, .. } => Some((&self.diff.new, line)),
                Place::Pair { old, new, .. } => match side {
                    SideName::Old => old.map(|line| (&self.diff.old, line)),
                    SideName::New => new.map(|line| (&self.diff.new, line)),
                },
            };
            let Some((text, line)) = line else {
                continue;
            };
            let (bytes, _) = text.content(line);
            let start = if row == from.row { byte_at(bytes, self.options.tab, from.column) } else { 0 };
            let end = if row == to.row { byte_at(bytes, self.options.tab, to.column) } else { bytes.len() };
            lines.push(lossy(&bytes[start.min(end)..end]).into_owned());
        }
        lines.join("\n")
    }

    pub fn last_point(&self) -> Point {
        Point { row: self.rows.saturating_sub(1), column: u32::MAX }
    }
}

/// Never inside a character.
fn cut_at(bytes: &[u8]) -> usize {
    if bytes.len() <= LONGEST {
        return bytes.len();
    }
    let mut end = LONGEST;
    while end > LONGEST - 4 && bytes[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Random, diff};
    use super::*;

    fn options(mode: Mode, wrap: Option<u32>) -> Options {
        Options { mode, context: 3, tab: 4, wrap }
    }

    fn view(old: &str, new: &str, options: Options) -> View {
        View::new(Arc::new(diff(old, new)), options)
    }

    fn describe(view: &View) -> Vec<String> {
        let cell = |cell: &Option<Cell>| cell.as_ref().map_or("~".to_string(), |cell| cell.text.clone());
        let rows = view.rows(0, u32::MAX);
        let describe = |row: &Row| match &row.content {
            RowContent::Gap { lines, .. } => format!("... {lines}"),
            RowContent::Same { cell, .. } => format!(" {}", cell.text),
            RowContent::Removed { cell } => format!("-{}", cell.text),
            RowContent::Added { cell } => format!("+{}", cell.text),
            RowContent::Pair { old, new } => format!("{} | {}", cell(old), cell(new)),
        };
        rows.iter().map(describe).collect()
    }

    fn numbered(range: Range<u32>) -> String {
        range.map(|line| format!("{line}\n")).collect()
    }

    #[test]
    fn both_layouts_show_the_change_with_lines_around_it() {
        let old = numbered(0..20);
        let new = old.replace("10\n", "ten\neleventy\n");
        assert_eq!(describe(&view(&old, &new, options(Mode::Unified, None))), ["... 7", " 7", " 8", " 9", "-10", "+ten", "+eleventy", " 11", " 12", " 13", "... 6"]);
        assert_eq!(describe(&view(&old, &new, options(Mode::Split, None))), ["... 7", " 7", " 8", " 9", "10 | ten", "~ | eleventy", " 11", " 12", " 13", "... 6"]);
    }

    #[test]
    fn marks_follow_a_lines_own_new_version_in_both_layouts() {
        let (old, new) = ("a\nlet first = open(one);\nlet second = open(two);\nz\n", "a\n// Both are needed.\nlet first = open(three);\nlet second = open(four);\nz\n");
        let marked = |cell: &Cell| cell.marks.iter().map(|(from, to)| cell.text[*from as usize..*to as usize].to_string()).collect::<Vec<_>>();
        for mode in [Mode::Unified, Mode::Split] {
            let (mut removed, mut added) = (Vec::new(), Vec::new());
            for row in view(old, new, options(mode, None)).rows(0, u32::MAX) {
                match &row.content {
                    RowContent::Removed { cell } => removed.push(marked(cell)),
                    RowContent::Added { cell } => added.push(marked(cell)),
                    RowContent::Pair { old, new } => {
                        removed.extend(old.as_ref().map(marked));
                        added.extend(new.as_ref().map(marked));
                    }
                    _ => {}
                }
            }
            assert_eq!(removed, [["one"], ["two"]]);
            assert_eq!(added, [vec![], vec!["three".to_string()], vec!["four".to_string()]]);
        }
    }

    #[test]
    fn folded_lines_of_a_change_leave_the_rest_where_it_belongs() {
        let old = numbered(0..20);
        // Like a conflict: the original line between the two sides is folded away.
        let new = old.replace("10\n", "<<<<<<< main\nmain\n||||||| base\nbase\n=======\nfeature\n>>>>>>> feature\n");
        let mut unified = view(&old, &new, options(Mode::Unified, None));
        unified.fold(vec![13..14]);
        assert_eq!(describe(&unified)[3..11], [" 9", "-10", "+<<<<<<< main", "+main", "+||||||| base", "+=======", "+feature", "+>>>>>>> feature"]);
        assert_eq!(unified.top_of_new_line(15), Some(9));
        let mut split = view(&old, &new, options(Mode::Split, None));
        split.fold(vec![13..14]);
        assert_eq!(describe(&split)[3..10], [" 9", "10 | <<<<<<< main", "~ | main", "~ | ||||||| base", "~ | =======", "~ | feature", "~ | >>>>>>> feature"]);
        split.fold(Vec::new());
        assert!(describe(&split).contains(&"~ | base".to_string()));
    }

    #[test]
    fn hidden_lines_can_be_revealed_from_either_end() {
        let old = numbered(0..40);
        let mut view = view(&old, &old.replace("20\n", "x\n"), options(Mode::Unified, None));
        view.reveal(0, Reveal::Up(2));
        assert_eq!(describe(&view)[..4], ["... 15", " 15", " 16", " 17"]);
        view.reveal(0, Reveal::Down(14));
        assert_eq!(describe(&view)[..3], [" 0", " 1", " 2"], "a gap of one line is shown instead");
        view.reveal(24, Reveal::All);
        assert_eq!(describe(&view).len(), 41);
        assert_eq!((view.change_from(0, true), view.change_from(20, true)), (Some(20), None));
        assert_eq!((view.change_from(40, false), view.change_from(20, false)), (Some(20), None));
    }

    #[test]
    fn every_line_is_in_exactly_one_row_and_its_top_is_where_the_one_before_ends() {
        let mut random = Random(5);
        for round in 0..600 {
            let lines = random.below(60);
            let old = random.text(lines).replace('2', "\twide 漢字 and quite a bit longer than the others");
            let new = random.edited(&old);
            let mode = if round % 2 == 0 { Mode::Unified } else { Mode::Split };
            let view = view(&old, &new, options(mode, (round % 3 == 0).then_some(12)));
            let rows = view.rows(0, u32::MAX);
            let mut top = 0;
            let (mut old_seen, mut new_seen) = (Vec::new(), Vec::new());
            for (index, row) in rows.iter().enumerate() {
                assert_eq!((row.y, row.row), (top, index as u32));
                let broken = |cell: &Cell| cell.breaks.len() as u32 + 1;
                let tallest = match &row.content {
                    RowContent::Gap { old, new, lines, .. } => {
                        old_seen.extend(*old..old + lines);
                        new_seen.extend(*new..new + lines);
                        1
                    }
                    RowContent::Same { old, cell, .. } => {
                        old_seen.push(*old);
                        new_seen.push(cell.line);
                        broken(cell)
                    }
                    RowContent::Removed { cell } => {
                        old_seen.push(cell.line);
                        broken(cell)
                    }
                    RowContent::Added { cell } => {
                        new_seen.push(cell.line);
                        broken(cell)
                    }
                    RowContent::Pair { old, new } => {
                        old_seen.extend(old.as_ref().map(|cell| cell.line));
                        new_seen.extend(new.as_ref().map(|cell| cell.line));
                        old.as_ref().map_or(1, broken).max(new.as_ref().map_or(1, broken))
                    }
                };
                assert_eq!(row.height, tallest);
                top += row.height;
            }
            assert_eq!(view.height(), top);
            assert!(old_seen.into_iter().eq(0..view.diff().old.len()) && new_seen.into_iter().eq(0..view.diff().new.len()));

            // Any window has the same rows as the whole.
            if top > 0 {
                let from = random.below(top as u64) as u32;
                let to = from + 1 + random.below(10) as u32;
                let window = view.rows(from, to);
                let wanted: Vec<&Row> = rows.iter().filter(|row| row.y < to.min(top) && row.y + row.height > from).collect();
                assert!(window.iter().eq(wanted));
            }
        }
    }

    #[test]
    fn copying_gives_the_files_own_text() {
        let view = view("a\tb\nold\nc\n", "a\tb\nnew 漢\nc\n", options(Mode::Unified, None));
        assert_eq!(view.copy(Point { row: 0, column: 4 }, Point { row: 3, column: 1 }, SideName::New), "b\nold\nnew 漢\nc");
        assert_eq!(view.copy(Point { row: 2, column: 4 }, Point { row: 0, column: 1 }, SideName::New), "\tb\nold\nnew ");
        let all = view.copy(Point { row: 0, column: 0 }, view.last_point(), SideName::New);
        assert_eq!(all, "a\tb\nold\nnew 漢\nc");

        let split = self::view("a\nold\nc\n", "a\nnew\nmore\nc\n", options(Mode::Split, None));
        assert_eq!(split.copy(Point { row: 0, column: 0 }, split.last_point(), SideName::Old), "a\nold\nc");
        assert_eq!(split.copy(Point { row: 0, column: 0 }, split.last_point(), SideName::New), "a\nnew\nmore\nc");
    }

    #[test]
    fn picked_rows_become_the_lines_to_stage() {
        let unified = view("a\nb\nc\n", "a\nB\nC\n", options(Mode::Unified, None));
        // Rows: a, -b, -c, +B, +C
        assert_eq!(unified.picks(1, 2, None), Picks { old: vec![1..2], new: vec![] });
        assert_eq!(unified.picks(0, 5, None), Picks { old: vec![1..3], new: vec![1..3] });
        let split = view("a\nb\nc\n", "a\nB\nC\n", options(Mode::Split, None));
        assert_eq!(split.picks(2, 3, None), Picks { old: vec![2..3], new: vec![2..3] });
        assert_eq!(split.picks(2, 3, Some(SideName::Old)), Picks { old: vec![2..3], new: vec![] });
    }

    #[test]
    fn a_very_long_line_is_cut_and_says_so() {
        let long = format!("{}漢\n", "x".repeat(LONGEST - 1));
        let view = view("", &format!("{long}{}\n", "y".repeat(20_000)), options(Mode::Unified, Some(80)));
        let rows = view.rows(0, u32::MAX);
        let RowContent::Added { cell } = &rows[0].content else { panic!() };
        assert!(cell.text.ends_with('x'), "the character at the cut isn't split");
        let RowContent::Added { cell } = &rows[1].content else { panic!() };
        assert_eq!((cell.text.len(), cell.cut), (LONGEST, Some(20_000)));
        assert_eq!(rows[1].height, (LONGEST as u32).div_ceil(80));
    }
}
