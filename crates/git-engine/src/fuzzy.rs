//! How well a search word matches a text, scored the same way as the window's `helpers/fuzzy.ts`, so lists ranked here
//! and lists ranked there agree.

use crate::status::fold;

const WHOLE_AT_WORD_START: f64 = 3000.0;
const WORD_STARTS: f64 = 2000.0;
const WHOLE: f64 = 1000.0;
const SCATTERED: f64 = 0.0;
const MOST_BACKTRACKS: usize = 200;

pub(crate) struct Prepared {
    folded: Vec<char>,
    starts: Vec<bool>,
    next_start: Vec<usize>,
}

/// Where a word starts: the first character, after anything that isn't a letter or digit, a capital after a small
/// letter, the last capital of a run that a small letter follows (the S of "FService"), and where letters and digits meet.
pub(crate) fn prepare(text: &str) -> Prepared {
    let chars: Vec<char> = text.chars().collect();
    let folded = chars.iter().map(|character| fold(*character)).collect();
    let starts: Vec<bool> = (0..chars.len())
        .map(|index| {
            let character = chars[index];
            if !character.is_alphanumeric() {
                return false;
            }
            let Some(&before) = index.checked_sub(1).and_then(|at| chars.get(at)) else {
                return true;
            };
            if !before.is_alphanumeric() {
                return true;
            }
            let after_lower = chars.get(index + 1).is_some_and(|next| next.is_lowercase());
            if character.is_uppercase() && (before.is_lowercase() || (before.is_uppercase() && after_lower)) {
                return true;
            }
            before.is_numeric() != character.is_numeric()
        })
        .collect();
    let mut next_start = vec![chars.len(); chars.len()];
    let mut next = chars.len();
    for index in (0..chars.len()).rev() {
        next_start[index] = next;
        if starts[index] {
            next = index;
        }
    }
    Prepared { folded, starts, next_start }
}

fn scattered(word: &[char], target: &Prepared) -> Option<Vec<usize>> {
    let mut positions = Vec::with_capacity(word.len());
    for (index, character) in target.folded.iter().enumerate() {
        if positions.len() == word.len() {
            break;
        }
        if *character == word[positions.len()] {
            positions.push(index);
        }
    }
    (positions.len() == word.len()).then_some(positions)
}

/// Each letter starts a word or comes right after the letter before it, like "fsp" in "FServiceProvider".
fn at_word_starts(word: &[char], target: &Prepared) -> Option<Vec<usize>> {
    let mut positions: Vec<usize> = Vec::with_capacity(word.len());
    let mut index = target.starts.iter().position(|start| *start).unwrap_or(target.folded.len());
    let mut backtracks = 0;
    while positions.len() < word.len() {
        if index >= target.folded.len() {
            backtracks += 1;
            let last = positions.pop()?;
            if backtracks > MOST_BACKTRACKS {
                return None;
            }
            index = target.next_start[last];
            continue;
        }
        if target.folded[index] == word[positions.len()] {
            positions.push(index);
            index += 1;
        } else {
            index = target.next_start[index];
        }
    }
    Some(positions)
}

/// The whole word in one run, preferring a run that starts a word.
fn whole(word: &[char], target: &Prepared) -> Option<(Vec<usize>, bool)> {
    let mut found = None;
    for start in 0..=target.folded.len().saturating_sub(word.len()) {
        if start + word.len() > target.folded.len() || target.folded[start..start + word.len()] != *word {
            continue;
        }
        if target.starts[start] {
            return Some(((start..start + word.len()).collect(), true));
        }
        found.get_or_insert(start);
    }
    found.map(|start| ((start..start + word.len()).collect(), false))
}

fn penalty(positions: &[usize], length: usize) -> f64 {
    let breaks = positions.windows(2).filter(|pair| pair[1] != pair[0] + 1).count();
    let spread = positions[positions.len() - 1] - positions[0] + 1 - positions.len();
    positions[0] as f64 + breaks as f64 * 12.0 + spread as f64 + length as f64 * 0.1
}

/// None when the word isn't in the text. Higher is better.
pub(crate) fn word_score(word: &[char], target: &Prepared) -> Option<f64> {
    if word.is_empty() {
        return Some(0.0);
    }
    let loose = scattered(word, target)?;
    let length = target.folded.len();
    let run = whole(word, target);
    if let Some((positions, true)) = &run {
        return Some(WHOLE_AT_WORD_START - penalty(positions, length));
    }
    if let Some(positions) = at_word_starts(word, target) {
        return Some(WORD_STARTS - penalty(&positions, length));
    }
    if let Some((positions, false)) = &run {
        return Some(WHOLE - penalty(positions, length));
    }
    Some(SCATTERED - penalty(&loose, length))
}

/// For a typed commit id: as good as a whole word at the start.
pub(crate) const ID_SCORE: f64 = WHOLE_AT_WORD_START;
