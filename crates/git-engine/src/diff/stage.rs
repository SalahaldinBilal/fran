//! Building the file that results from taking only some of the changed lines.

use std::ops::Range;

use super::Diff;

/// Changed lines, as ranges in order. Lines that didn't change are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub old: Vec<Range<u32>>,
    pub new: Vec<Range<u32>>,
}

impl Picks {
    pub fn is_empty(&self) -> bool {
        self.old.is_empty() && self.new.is_empty()
    }

    pub fn add_old(&mut self, line: u32) {
        add(&mut self.old, line);
    }

    pub fn add_new(&mut self, line: u32) {
        add(&mut self.new, line);
    }
}

fn add(ranges: &mut Vec<Range<u32>>, line: u32) {
    match ranges.last_mut() {
        Some(last) if last.end == line => last.end += 1,
        Some(last) if last.contains(&line) => {}
        _ => ranges.push(line..line + 1),
    }
}

pub(crate) fn holds(ranges: &[Range<u32>], line: u32) -> bool {
    let after = ranges.partition_point(|range| range.start <= line);
    after > 0 && ranges[after - 1].contains(&line)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    /// The old text with the picked changes made. What staging lines puts in the index.
    Make,
    /// The new text with the picked changes undone. What unstaging or discarding lines leaves.
    Undo,
}

impl Diff {
    pub fn take(&self, picks: &Picks, take: Take) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.old.bytes().len().max(self.new.bytes().len()));
        let mut push = |line: &[u8]| {
            // The old last line can end up in the middle, where it needs a line break it didn't have.
            if out.last().is_some_and(|byte| *byte != b'\n') {
                out.push(b'\n');
            }
            out.extend_from_slice(line);
        };
        let (mut old, mut new) = (0, 0);
        for change in &self.changes {
            match take {
                Take::Make => push_all(&mut push, self.old.lines(old, change.old.start)),
                Take::Undo => push_all(&mut push, self.new.lines(new, change.new.start)),
            }
            let keeps_old = |line| holds(&picks.old, line) != (take == Take::Make);
            let keeps_new = |line| holds(&picks.new, line) == (take == Take::Make);
            // Lines replaced one for one stay in their place when only some are taken.
            let paired = change.old.len() == change.new.len();
            if paired {
                for (old, new) in change.old.clone().zip(change.new.clone()) {
                    if keeps_old(old) {
                        push(self.old.line(old));
                    }
                    if keeps_new(new) {
                        push(self.new.line(new));
                    }
                }
            } else {
                change.old.clone().filter(|line| keeps_old(*line)).for_each(|line| push(self.old.line(line)));
                change.new.clone().filter(|line| keeps_new(*line)).for_each(|line| push(self.new.line(line)));
            }
            (old, new) = (change.old.end, change.new.end);
        }
        match take {
            Take::Make => push_all(&mut push, self.old.lines(old, self.old.len())),
            Take::Undo => push_all(&mut push, self.new.lines(new, self.new.len())),
        }
        out
    }
}

fn push_all(push: &mut impl FnMut(&[u8]), lines: &[u8]) {
    if !lines.is_empty() {
        push(lines);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Random, diff};
    use super::*;

    fn all(diff: &Diff) -> Picks {
        let mut picks = Picks::default();
        for change in &diff.changes {
            change.old.clone().for_each(|line| picks.add_old(line));
            change.new.clone().for_each(|line| picks.add_new(line));
        }
        picks
    }

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn taking_everything_or_nothing_gives_one_of_the_two_texts() {
        let mut random = Random(7);
        for _ in 0..3000 {
            let lines = random.below(30);
            let old = random.text(lines);
            let new = random.edited(&old);
            let diff = diff(&old, &new);
            let (all, none) = (all(&diff), Picks::default());
            assert_eq!(text(diff.take(&all, Take::Make)), new);
            assert_eq!(text(diff.take(&none, Take::Make)), old);
            assert_eq!(text(diff.take(&all, Take::Undo)), old);
            assert_eq!(text(diff.take(&none, Take::Undo)), new);
        }
    }

    #[test]
    fn what_is_staged_and_what_is_left_add_up_to_the_whole_change() {
        let mut random = Random(11);
        for _ in 0..3000 {
            let lines = random.below(30);
            let old = random.text(lines);
            let new = random.edited(&old);
            let diff = diff(&old, &new);
            let mut picked = Picks::default();
            let mut rest = Picks::default();
            for change in &diff.changes {
                for line in change.old.clone() {
                    if random.below(2) == 0 { picked.add_old(line) } else { rest.add_old(line) }
                }
                for line in change.new.clone() {
                    if random.below(2) == 0 { picked.add_new(line) } else { rest.add_new(line) }
                }
            }
            // Staging some lines leaves the same file as unstaging the others.
            assert_eq!(text(diff.take(&picked, Take::Make)), text(diff.take(&rest, Take::Undo)));
        }
    }

    #[test]
    fn one_of_several_replaced_lines_stays_in_its_place() {
        let diff = diff("a\nb\nc\n", "A\nB\nC\n");
        let picks = Picks { old: vec![1..2], new: vec![1..2] };
        assert_eq!(text(diff.take(&picks, Take::Make)), "a\nB\nc\n");
        assert_eq!(text(diff.take(&picks, Take::Undo)), "A\nb\nC\n");
    }

    #[test]
    fn a_last_line_without_a_break_gets_one_when_lines_come_after_it() {
        let diff = diff("a\nb", "a\nb\nc");
        // Only the added line is taken, not the line break the old last line gained.
        let picks = Picks { old: vec![], new: vec![2..3] };
        assert_eq!(text(diff.take(&picks, Take::Make)), "a\nb\nc");
    }
}
