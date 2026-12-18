//! The OS's own date and time formats, custom ones included, turned into parts the window fills in.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;
#[cfg(windows)]
use windows as os;

use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    Year,
    ShortYear,
    Month,
    Day,
    Hour12,
    Hour24,
    Minute,
    Second,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Part {
    Text { text: String },
    Number { field: Field, digits: u8 },
    /// `alone` takes the name used on its own (nominative) instead of the one used with a day.
    Month { long: bool, alone: bool },
    Weekday { long: bool },
    Period { letter: bool },
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DateFormats {
    pub short_date: Vec<Part>,
    pub long_date: Vec<Part>,
    pub time: Vec<Part>,
    pub short_time: Vec<Part>,
    pub months: Vec<String>,
    pub months_alone: Vec<String>,
    pub short_months: Vec<String>,
    /// Sunday first.
    pub weekdays: Vec<String>,
    pub short_weekdays: Vec<String>,
    pub am: String,
    pub pm: String,
}

#[tauri::command]
pub fn date_formats() -> DateFormats {
    os::read()
}

enum Token {
    Literal,
    Drop,
    Part(Part),
}

fn number(field: Field, digits: usize) -> Token {
    Token::Part(Part::Number { field, digits: digits.min(255) as u8 })
}

fn push_text(parts: &mut Vec<Part>, text: &str) {
    if let Some(Part::Text { text: last }) = parts.last_mut() {
        last.push_str(text);
    } else {
        parts.push(Part::Text { text: text.to_string() });
    }
}

fn letter_runs(pattern: &str, token: impl Fn(char, usize) -> Token) -> Vec<Part> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut parts = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let letter = chars[at];
        if letter == '\'' {
            at += 1;
            if chars.get(at) == Some(&'\'') {
                push_text(&mut parts, "'");
                at += 1;
                continue;
            }
            while at < chars.len() {
                if chars[at] != '\'' {
                    push_text(&mut parts, &chars[at].to_string());
                    at += 1;
                } else if chars.get(at + 1) == Some(&'\'') {
                    push_text(&mut parts, "'");
                    at += 2;
                } else {
                    at += 1;
                    break;
                }
            }
            continue;
        }
        let run = chars[at..].iter().take_while(|&&next| next == letter).count();
        match token(letter, run) {
            Token::Literal => push_text(&mut parts, &chars[at..at + run].iter().collect::<String>()),
            Token::Drop => {}
            Token::Part(part) => parts.push(part),
        }
        at += run;
    }
    tidy(parts)
}

fn tidy(mut parts: Vec<Part>) -> Vec<Part> {
    if let Some(Part::Text { text }) = parts.first_mut() {
        *text = text.trim_start().to_string();
    }
    if let Some(Part::Text { text }) = parts.last_mut() {
        *text = text.trim_end().to_string();
    }
    parts.retain(|part| !matches!(part, Part::Text { text } if text.is_empty()));
    parts
}

pub fn windows_pattern(pattern: &str) -> Vec<Part> {
    let mut parts = letter_runs(pattern, |letter, run| match (letter, run) {
        ('d', 1 | 2) => number(Field::Day, run),
        ('d', 3) => Token::Part(Part::Weekday { long: false }),
        ('d', _) => Token::Part(Part::Weekday { long: true }),
        ('M', 1 | 2) => number(Field::Month, run),
        ('M', 3) => Token::Part(Part::Month { long: false, alone: false }),
        ('M', _) => Token::Part(Part::Month { long: true, alone: false }),
        ('y', 1 | 2) => number(Field::ShortYear, run),
        ('y', _) => number(Field::Year, 1),
        ('h', _) => number(Field::Hour12, run.min(2)),
        ('H', _) => number(Field::Hour24, run.min(2)),
        ('m', _) => number(Field::Minute, run.min(2)),
        ('s', _) => number(Field::Second, run.min(2)),
        ('t', 1) => Token::Part(Part::Period { letter: true }),
        ('t', _) => Token::Part(Part::Period { letter: false }),
        ('g', _) => Token::Drop,
        _ => Token::Literal,
    });
    if !parts.iter().any(|part| matches!(part, Part::Number { field: Field::Day, .. })) {
        for part in &mut parts {
            if let Part::Month { long: true, alone } = part {
                *alone = true;
            }
        }
    }
    parts
}

pub fn unicode_pattern(pattern: &str) -> Vec<Part> {
    letter_runs(pattern, |letter, run| match (letter, run) {
        ('d', _) => number(Field::Day, run.min(2)),
        ('E' | 'c' | 'e', 4) => Token::Part(Part::Weekday { long: true }),
        ('E', _) | ('c' | 'e', 3 | 5 | 6) => Token::Part(Part::Weekday { long: false }),
        ('M' | 'L', 1 | 2) => number(Field::Month, run),
        ('M' | 'L', 3 | 5) => Token::Part(Part::Month { long: false, alone: false }),
        ('M', _) => Token::Part(Part::Month { long: true, alone: false }),
        ('L', _) => Token::Part(Part::Month { long: true, alone: true }),
        ('y' | 'u' | 'Y', 2) => number(Field::ShortYear, 2),
        ('y' | 'u' | 'Y', _) => number(Field::Year, run),
        ('h' | 'K', _) => number(Field::Hour12, run.min(2)),
        ('H' | 'k', _) => number(Field::Hour24, run.min(2)),
        ('m', _) => number(Field::Minute, run.min(2)),
        ('s', _) => number(Field::Second, run.min(2)),
        ('a' | 'b' | 'B', _) => Token::Part(Part::Period { letter: false }),
        _ if letter.is_ascii_alphabetic() => Token::Drop,
        _ => Token::Literal,
    })
}

/// `expand` gives the locale's own pattern for `%r`, `%x`, `%X` and `%c`.
pub fn strftime_pattern(pattern: &str, expand: &dyn Fn(char) -> Option<String>) -> Vec<Part> {
    let mut parts = Vec::new();
    strftime_into(&mut parts, pattern, expand, 0);
    tidy(parts)
}

fn strftime_into(parts: &mut Vec<Part>, pattern: &str, expand: &dyn Fn(char) -> Option<String>, depth: u8) {
    let mut chars = pattern.chars().peekable();
    while let Some(letter) = chars.next() {
        if letter != '%' {
            push_text(parts, &letter.to_string());
            continue;
        }
        let mut padded = true;
        while let Some(&flag) = chars.peek().filter(|flag| "-_0^#".contains(**flag)) {
            padded &= flag != '-' && flag != '_';
            chars.next();
        }
        let alone = chars.peek() == Some(&'O');
        if chars.peek().is_some_and(|modifier| *modifier == 'E' || *modifier == 'O') {
            chars.next();
        }
        let digits = if padded { 2 } else { 1 };
        let part = |field| Part::Number { field, digits };
        let inner = |parts: &mut Vec<Part>, pattern: &str| {
            if depth < 4 {
                strftime_into(parts, pattern, expand, depth + 1);
            }
        };
        match chars.next() {
            Some('d') => parts.push(part(Field::Day)),
            Some('e') => parts.push(Part::Number { field: Field::Day, digits: 1 }),
            Some('m') => parts.push(part(Field::Month)),
            Some('b' | 'h') => parts.push(Part::Month { long: false, alone: false }),
            Some('B') => parts.push(Part::Month { long: true, alone }),
            Some('a') => parts.push(Part::Weekday { long: false }),
            Some('A') => parts.push(Part::Weekday { long: true }),
            Some('y') => parts.push(part(Field::ShortYear)),
            Some('Y') => parts.push(Part::Number { field: Field::Year, digits: 1 }),
            Some('H') => parts.push(part(Field::Hour24)),
            Some('k') => parts.push(Part::Number { field: Field::Hour24, digits: 1 }),
            Some('I') => parts.push(part(Field::Hour12)),
            Some('l') => parts.push(Part::Number { field: Field::Hour12, digits: 1 }),
            Some('M') => parts.push(part(Field::Minute)),
            Some('S') => parts.push(part(Field::Second)),
            Some('p' | 'P') => parts.push(Part::Period { letter: false }),
            Some('n') => push_text(parts, "\n"),
            Some('t') => push_text(parts, "\t"),
            Some('%') => push_text(parts, "%"),
            Some('R') => inner(parts, "%H:%M"),
            Some('T') => inner(parts, "%H:%M:%S"),
            Some('D') => inner(parts, "%m/%d/%y"),
            Some('F') => inner(parts, "%Y-%m-%d"),
            Some(named @ ('r' | 'x' | 'X' | 'c')) => {
                if let Some(pattern) = expand(named) {
                    inner(parts, &pattern);
                }
            }
            _ => {}
        }
    }
}

fn is_time(part: &Part) -> bool {
    matches!(
        part,
        Part::Period { .. } | Part::Number { field: Field::Hour12 | Field::Hour24 | Field::Minute | Field::Second, .. }
    )
}

pub fn date_only(parts: &[Part]) -> Vec<Part> {
    let end = parts.iter().position(is_time).unwrap_or(parts.len());
    tidy(parts[..end].to_vec())
}

pub fn without_seconds(parts: &[Part]) -> Vec<Part> {
    let mut kept: Vec<Part> = Vec::new();
    for part in parts {
        if matches!(part, Part::Number { field: Field::Second, .. }) {
            if matches!(kept.last(), Some(Part::Text { .. })) {
                kept.pop();
            }
        } else {
            kept.push(part.clone());
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Part {
        Part::Text { text: text.to_string() }
    }

    fn num(field: Field, digits: u8) -> Part {
        Part::Number { field, digits }
    }

    #[test]
    fn windows_short_dates() {
        assert_eq!(
            windows_pattern("dd/MM/yyyy"),
            [num(Field::Day, 2), text("/"), num(Field::Month, 2), text("/"), num(Field::Year, 1)]
        );
        assert_eq!(
            windows_pattern("yyyy-MM-dd"),
            [num(Field::Year, 1), text("-"), num(Field::Month, 2), text("-"), num(Field::Day, 2)]
        );
        assert_eq!(
            windows_pattern("M/d/yy"),
            [num(Field::Month, 1), text("/"), num(Field::Day, 1), text("/"), num(Field::ShortYear, 2)]
        );
    }

    #[test]
    fn windows_long_dates_take_the_month_name_used_with_a_day() {
        assert_eq!(
            windows_pattern("dddd, d MMMM yyyy"),
            [
                Part::Weekday { long: true },
                text(", "),
                num(Field::Day, 1),
                text(" "),
                Part::Month { long: true, alone: false },
                text(" "),
                num(Field::Year, 1),
            ]
        );
        assert_eq!(windows_pattern("MMMM yyyy")[0], Part::Month { long: true, alone: true });
    }

    #[test]
    fn windows_quoted_text_stays_as_written() {
        assert_eq!(
            windows_pattern("dddd, d' de 'MMMM' de 'yyyy"),
            [
                Part::Weekday { long: true },
                text(", "),
                num(Field::Day, 1),
                text(" de "),
                Part::Month { long: true, alone: false },
                text(" de "),
                num(Field::Year, 1),
            ]
        );
        assert_eq!(windows_pattern("d 'o''clock'")[1], text(" o'clock"));
    }

    #[test]
    fn windows_times() {
        assert_eq!(
            windows_pattern("h:mm:ss tt"),
            [
                num(Field::Hour12, 1),
                text(":"),
                num(Field::Minute, 2),
                text(":"),
                num(Field::Second, 2),
                text(" "),
                Part::Period { letter: false },
            ]
        );
        assert_eq!(windows_pattern("HH.mm"), [num(Field::Hour24, 2), text("."), num(Field::Minute, 2)]);
        assert_eq!(windows_pattern("tt h:mm")[0], Part::Period { letter: false });
    }

    #[test]
    fn unicode_patterns_from_macos() {
        assert_eq!(
            unicode_pattern("d MMM y"),
            [num(Field::Day, 1), text(" "), Part::Month { long: false, alone: false }, text(" "), num(Field::Year, 1)]
        );
        assert_eq!(
            unicode_pattern("h:mm a"),
            [num(Field::Hour12, 1), text(":"), num(Field::Minute, 2), text(" "), Part::Period { letter: false }]
        );
        assert_eq!(
            unicode_pattern("y年M月d日"),
            [num(Field::Year, 1), text("年"), num(Field::Month, 1), text("月"), num(Field::Day, 1), text("日")]
        );
        assert_eq!(unicode_pattern("LLLL y")[0], Part::Month { long: true, alone: true });
        assert_eq!(unicode_pattern("HH:mm:ss z"), unicode_pattern("HH:mm:ss"));
        assert_eq!(
            unicode_pattern("dd.MM.yy 'um' HH:mm"),
            [
                num(Field::Day, 2),
                text("."),
                num(Field::Month, 2),
                text("."),
                num(Field::ShortYear, 2),
                text(" um "),
                num(Field::Hour24, 2),
                text(":"),
                num(Field::Minute, 2),
            ]
        );
    }

    fn glibc_en_us(named: char) -> Option<String> {
        match named {
            'r' => Some("%I:%M:%S %p".into()),
            'x' => Some("%m/%d/%Y".into()),
            'X' => Some("%r".into()),
            'c' => Some("%a %d %b %Y %r %Z".into()),
            _ => None,
        }
    }

    #[test]
    fn strftime_patterns_from_glibc() {
        assert_eq!(
            strftime_pattern("%d/%m/%Y", &glibc_en_us),
            [num(Field::Day, 2), text("/"), num(Field::Month, 2), text("/"), num(Field::Year, 1)]
        );
        let twelve_hour = [
            num(Field::Hour12, 2),
            text(":"),
            num(Field::Minute, 2),
            text(":"),
            num(Field::Second, 2),
            text(" "),
            Part::Period { letter: false },
        ];
        assert_eq!(strftime_pattern("%r", &glibc_en_us), twelve_hour);
        assert_eq!(strftime_pattern("%X", &glibc_en_us), twelve_hour);
        assert_eq!(strftime_pattern("%-d.%-m.%Y", &glibc_en_us)[0], num(Field::Day, 1));
        assert_eq!(strftime_pattern("%OB", &glibc_en_us), [Part::Month { long: true, alone: true }]);
    }

    #[test]
    fn the_date_half_of_glibc_date_and_time() {
        assert_eq!(
            date_only(&strftime_pattern("%c", &glibc_en_us)),
            [
                Part::Weekday { long: false },
                text(" "),
                num(Field::Day, 2),
                text(" "),
                Part::Month { long: false, alone: false },
                text(" "),
                num(Field::Year, 1),
            ]
        );
    }

    #[test]
    fn a_short_time_drops_the_seconds() {
        assert_eq!(
            without_seconds(&strftime_pattern("%r", &glibc_en_us)),
            [num(Field::Hour12, 2), text(":"), num(Field::Minute, 2), text(" "), Part::Period { letter: false }]
        );
        assert_eq!(without_seconds(&windows_pattern("HH:mm:ss")), windows_pattern("HH:mm"));
    }
}
