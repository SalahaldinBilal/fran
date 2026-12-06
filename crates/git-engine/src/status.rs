//! What changed in a checkout, read from `git status --porcelain=v2 -z`.

use std::collections::{BTreeSet, HashMap};

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::error::{GitError, GitResult};
use crate::oid::Oid;
use crate::paths::is_within;

pub const UNCHANGED: u8 = b'.';

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Branch {
    /// None before the first commit.
    pub commit: Option<Oid>,
    /// None on a detached HEAD.
    pub name: Option<String>,
    pub upstream: Option<String>,
    /// None without an upstream, or when its branch is gone.
    pub ahead_behind: Option<(u32, u32)>,
    pub stashes: u32,
    /// Read from the git folder, not from the status.
    pub operation: Option<crate::operation::Operation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Submodule {
    pub is: bool,
    /// Its checked out commit isn't the recorded one.
    pub moved: bool,
    pub modified: bool,
    pub untracked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Side {
    /// 0 where the file doesn't exist.
    pub mode: u32,
    pub oid: Oid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tracked,
    /// Similarity in percent. `staged` or `unstaged` is `R` or `C`.
    Renamed(u8),
    /// Base, ours and theirs.
    Unmerged([Side; 3]),
    Untracked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: u32,
    len: u32,
}

#[derive(Debug, Clone, Copy)]
struct Record {
    path: Span,
    original: Option<Span>,
    kind: Kind,
    staged: u8,
    unstaged: u8,
    submodule: Submodule,
    head: Side,
    index: Side,
    worktree_mode: u32,
}

/// One changed path. `staged` and `unstaged` are git's letters, `UNCHANGED` for none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub path: &'a [u8],
    /// Where a rename or copy came from.
    pub original: Option<&'a [u8]>,
    pub kind: Kind,
    pub staged: u8,
    pub unstaged: u8,
    pub submodule: Submodule,
    pub head: Side,
    pub index: Side,
    pub worktree_mode: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Section {
    Conflicts,
    Staged,
    Changes,
    /// Every path that isn't as it is in the last commit, staged or not, conflicts included. The window's one list.
    All,
}

/// Never changed once made, so readers keep the one they have while the next is built.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub branch: Branch,
    /// Some untracked folders held too many files to list, so they're one row each and end in `/`.
    pub folded: bool,
    text: Vec<u8>,
    /// Sorted by path.
    records: Vec<Record>,
    conflicts: Vec<u32>,
    staged: Vec<u32>,
    changes: Vec<u32>,
    all: Vec<u32>,
}

impl Snapshot {
    pub fn parse(output: &[u8]) -> GitResult<Self> {
        let mut builder = Builder::default();
        let mut tokens = output.split(|byte| *byte == 0);
        while let Some(token) = tokens.next() {
            match token.first() {
                None => {}
                Some(b'#') => builder.header(token),
                Some(b'?') => builder.untracked(token.get(2..).unwrap_or_default()),
                Some(b'1') => builder.changed(token, None)?,
                Some(b'2') => {
                    let original = tokens.next().ok_or_else(|| unreadable(token))?;
                    builder.changed(token, Some(original))?;
                }
                Some(b'u') => builder.unmerged(token)?,
                Some(b'!') => {}
                Some(_) => return Err(unreadable(token)),
            }
        }
        Ok(builder.finish())
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn section_len(&self, section: Section) -> usize {
        self.section(section).len()
    }

    fn section(&self, section: Section) -> &[u32] {
        match section {
            Section::Conflicts => &self.conflicts,
            Section::Staged => &self.staged,
            Section::Changes => &self.changes,
            Section::All => &self.all,
        }
    }

    /// The rows from `from` on, at most `count`.
    pub fn rows(&self, section: Section, from: usize, count: usize) -> impl Iterator<Item = Entry<'_>> {
        self.section(section).iter().skip(from).take(count).map(|index| self.entry(&self.records[*index as usize]))
    }

    /// Positions within the section whose path holds every word of `text`. A word is held when its letters appear in
    /// order with anything between them, case and accents aside. The window's search (`helpers/fuzzy.ts`) matches the
    /// same way and only ranks and marks.
    pub fn matching(&self, section: Section, text: &str) -> Vec<u32> {
        let words = query_words(text);
        let holds = |path: &[u8]| {
            let path = String::from_utf8_lossy(path);
            words.iter().all(|word| letters_in_order(word, &path))
        };
        let rows = self.section(section).iter().enumerate();
        rows.filter(|(_, index)| holds(self.bytes(self.records[**index as usize].path))).map(|(position, _)| position as u32).collect()
    }

    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        self.records.iter().map(|record| self.entry(record))
    }

    /// An edit to a file that was already changed looks the same here. `Checkout::edits` tells about those.
    pub fn same_as(&self, other: &Snapshot) -> bool {
        self.branch == other.branch && self.folded == other.folded && self.len() == other.len() && self.entries().eq(other.entries())
    }

    pub fn find(&self, path: &[u8]) -> Option<Entry<'_>> {
        let index = self.records.binary_search_by(|record| self.bytes(record.path).cmp(path)).ok()?;
        Some(self.entry(&self.records[index]))
    }

    /// By a path as it's shown, which for one that isn't UTF-8 differs from the path itself.
    pub fn find_shown(&self, path: &str) -> Option<Entry<'_>> {
        self.find(path.as_bytes()).or_else(|| self.entries().find(|entry| String::from_utf8_lossy(entry.path) == path))
    }

    fn bytes(&self, span: Span) -> &[u8] {
        &self.text[span.start as usize..(span.start + span.len) as usize]
    }

    fn entry(&self, record: &Record) -> Entry<'_> {
        Entry {
            path: self.bytes(record.path),
            original: record.original.map(|span| self.bytes(span)),
            kind: record.kind,
            staged: record.staged,
            unstaged: record.unstaged,
            submodule: record.submodule,
            head: record.head,
            index: record.index,
            worktree_mode: record.worktree_mode,
        }
    }

    /// The paths to ask git about when these changed. A rename is only seen when both of its paths are asked for, and a
    /// folder listed as one row only when the folder is.
    pub fn to_ask(&self, paths: &BTreeSet<Vec<u8>>) -> BTreeSet<Vec<u8>> {
        let mut all = paths.clone();
        for entry in self.entries() {
            if let Some(original) = entry.original
                && (covers(paths, entry.path) || covers(paths, original))
            {
                all.insert(entry.path.to_vec());
                all.insert(original.to_vec());
            }
            if let Some(folder) = entry.path.strip_suffix(b"/")
                && covers(paths, entry.path)
            {
                all.retain(|path| !is_within(path, folder));
                all.insert(folder.to_vec());
            }
        }
        all
    }

    /// This list, read with every untracked file, with each untracked folder of `whole_folders` (the same list read
    /// with untracked folders as one row) that holds more than `past` files here as one row.
    pub fn folding(&self, whole_folders: &Snapshot, past: usize) -> Snapshot {
        let mut counts: HashMap<&[u8], usize> = whole_folders.entries().filter(|entry| entry.kind == Kind::Untracked).filter_map(|entry| entry.path.strip_suffix(b"/")).map(|folder| (folder, 0)).collect();
        for entry in self.entries().filter(|entry| entry.kind == Kind::Untracked) {
            let mut parents = entry.path.iter().enumerate().filter(|(_, byte)| **byte == b'/').map(|(end, _)| &entry.path[..end]);
            if let Some(count) = parents.find(|folder| counts.contains_key(folder)).and_then(|folder| counts.get_mut(folder)) {
                *count += 1;
            }
        }
        let folded: BTreeSet<Vec<u8>> = counts.into_iter().filter(|(_, count)| *count > past).map(|(folder, _)| folder.to_vec()).collect();
        if folded.is_empty() {
            return self.clone();
        }
        let mut builder = Builder { snapshot: Snapshot { branch: self.branch.clone(), folded: true, ..Snapshot::default() } };
        for entry in self.entries().filter(|entry| !covers(&folded, entry.path)) {
            builder.copy(&entry);
        }
        for entry in whole_folders.entries().filter(|entry| entry.path.strip_suffix(b"/").is_some_and(|folder| folded.contains(folder))) {
            builder.copy(&entry);
        }
        builder.finish()
    }

    /// Whether `path` is listed as one folder row.
    pub fn lists_as_folder(&self, path: &[u8]) -> bool {
        let mut row = path.to_vec();
        row.push(b'/');
        self.find(&row).is_some_and(|entry| entry.kind == Kind::Untracked)
    }

    /// This snapshot with everything at or below `paths` taken from `fresh`, which was read for only those.
    pub fn replacing(&self, paths: &BTreeSet<Vec<u8>>, fresh: &Snapshot) -> Snapshot {
        let mut builder = Builder { snapshot: Snapshot { branch: self.branch.clone(), folded: self.folded || fresh.folded, ..Snapshot::default() } };
        for entry in self.entries().filter(|entry| !covers(paths, entry.path)) {
            builder.copy(&entry);
        }
        for entry in fresh.entries() {
            builder.copy(&entry);
        }
        builder.finish()
    }

    /// The same text git prints, so a saved snapshot is read back by `parse`.
    pub fn to_porcelain(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.text.len() + self.records.len() * 120);
        let mut line = |text: String| {
            out.extend_from_slice(text.as_bytes());
            out.push(0);
        };
        let branch = &self.branch;
        line(format!("# branch.oid {}", branch.commit.map(|oid| oid.to_string()).unwrap_or_else(|| "(initial)".into())));
        line(format!("# branch.head {}", branch.name.as_deref().unwrap_or("(detached)")));
        if let Some(upstream) = &branch.upstream {
            line(format!("# branch.upstream {upstream}"));
        }
        if let Some((ahead, behind)) = branch.ahead_behind {
            line(format!("# branch.ab +{ahead} -{behind}"));
        }
        line(format!("# stash {}", branch.stashes));
        if self.folded {
            line("# fran.folded 1".into());
        }
        for entry in self.entries() {
            let letters = format!("{}{}", entry.staged as char, entry.unstaged as char);
            let submodule = entry.submodule;
            let flag = |on: bool, letter: &'static str| if on { letter } else { "." };
            let submodule = if submodule.is { format!("S{}{}{}", flag(submodule.moved, "C"), flag(submodule.modified, "M"), flag(submodule.untracked, "U")) } else { "N...".into() };
            let sides = || format!("{:06o} {:06o} {:06o} {} {}", entry.head.mode, entry.index.mode, entry.worktree_mode, entry.head.oid, entry.index.oid);
            let start = match entry.kind {
                Kind::Untracked => "? ".to_string(),
                Kind::Tracked => format!("1 {letters} {submodule} {} ", sides()),
                Kind::Renamed(score) => format!("2 {letters} {submodule} {} R{score} ", sides()),
                Kind::Unmerged([base, ours, theirs]) => format!(
                    "u {letters} {submodule} {:06o} {:06o} {:06o} {:06o} {} {} {} ",
                    base.mode, ours.mode, theirs.mode, entry.worktree_mode, base.oid, ours.oid, theirs.oid
                ),
            };
            out.extend_from_slice(start.as_bytes());
            out.extend_from_slice(entry.path);
            out.push(0);
            if let Some(original) = entry.original {
                out.extend_from_slice(original);
                out.push(0);
            }
        }
        out
    }
}

/// The words of a search, folded like the text they're looked for in.
pub(crate) fn query_words(text: &str) -> Vec<Vec<char>> {
    text.split_whitespace().map(|word| word.chars().map(fold).collect()).collect()
}

/// Whether the word's letters appear in the text in order, with anything between them. The search rule everywhere.
pub(crate) fn letters_in_order(word: &[char], text: &str) -> bool {
    let mut letters = word.iter().peekable();
    for character in text.chars() {
        match letters.peek() {
            None => break,
            Some(&&wanted) if wanted == fold(character) => {
                letters.next();
            }
            Some(_) => {}
        }
    }
    letters.peek().is_none()
}

/// Lower case without accents, one character for one, so positions stay the same.
pub(crate) fn fold(character: char) -> char {
    if character.is_ascii() {
        return character.to_ascii_lowercase();
    }
    let base = std::iter::once(character).nfd().find(|part| !is_combining_mark(*part)).unwrap_or(character);
    base.to_lowercase().next().unwrap_or(base)
}

/// Whether a path is one of `paths` or below one.
fn covers(paths: &BTreeSet<Vec<u8>>, path: &[u8]) -> bool {
    let parents = path.iter().enumerate().filter(|(_, byte)| **byte == b'/').map(|(end, _)| &path[..end]);
    let folder = path.strip_suffix(b"/").unwrap_or(path);
    parents.chain([folder]).any(|candidate| paths.contains(candidate)) || (path.ends_with(b"/") && paths.iter().any(|changed| is_within(changed, folder)))
}

fn unreadable(token: &[u8]) -> GitError {
    GitError::general(format!("git status printed a line Fran can't read: {}", String::from_utf8_lossy(token)))
}

#[derive(Default)]
struct Builder {
    snapshot: Snapshot,
}

impl Builder {
    fn header(&mut self, token: &[u8]) {
        let text = String::from_utf8_lossy(token);
        let Some((name, value)) = text.strip_prefix("# ").and_then(|rest| rest.split_once(' ')) else {
            return;
        };
        let branch = &mut self.snapshot.branch;
        match name {
            "fran.folded" => self.snapshot.folded = true,
            "branch.oid" => branch.commit = Oid::parse(value.as_bytes()),
            "branch.head" => branch.name = (value != "(detached)").then(|| value.to_string()),
            "branch.upstream" => branch.upstream = Some(value.to_string()),
            "branch.ab" => {
                let counts = value.split_once(' ').and_then(|(ahead, behind)| Some((ahead.strip_prefix('+')?.parse().ok()?, behind.strip_prefix('-')?.parse().ok()?)));
                branch.ahead_behind = counts;
            }
            "stash" => branch.stashes = value.parse().unwrap_or(0),
            _ => {}
        }
    }

    fn span(&mut self, bytes: &[u8]) -> Span {
        let text = &mut self.snapshot.text;
        let span = Span { start: text.len() as u32, len: bytes.len() as u32 };
        text.extend_from_slice(bytes);
        span
    }

    fn push(&mut self, entry: Entry<'_>) {
        let record = Record {
            path: self.span(entry.path),
            original: entry.original.map(|original| self.span(original)),
            kind: entry.kind,
            staged: entry.staged,
            unstaged: entry.unstaged,
            submodule: entry.submodule,
            head: entry.head,
            index: entry.index,
            worktree_mode: entry.worktree_mode,
        };
        self.snapshot.records.push(record);
    }

    fn copy(&mut self, entry: &Entry<'_>) {
        self.push(*entry);
    }

    fn untracked(&mut self, path: &[u8]) {
        self.push(Entry {
            path,
            original: None,
            kind: Kind::Untracked,
            staged: UNCHANGED,
            unstaged: b'?',
            submodule: Submodule::default(),
            head: Side::default(),
            index: Side::default(),
            worktree_mode: 0,
        });
    }

    /// `1 XY sub mH mI mW hH hI path`, and for a rename `2 XY sub mH mI mW hH hI score path` with the original after it.
    fn changed(&mut self, token: &[u8], original: Option<&[u8]>) -> GitResult<()> {
        let mut fields = Fields { rest: token };
        let read = |fields: &mut Fields<'_>| -> Option<(u8, u8, Submodule, [u32; 3], [Oid; 2], u8)> {
            fields.next()?;
            let (staged, unstaged) = fields.letters()?;
            let submodule = fields.submodule()?;
            let modes = [fields.mode()?, fields.mode()?, fields.mode()?];
            let oids = [fields.oid()?, fields.oid()?];
            let score = if original.is_some() { std::str::from_utf8(fields.next()?.get(1..)?).ok()?.parse().ok()? } else { 0 };
            Some((staged, unstaged, submodule, modes, oids, score))
        };
        let (staged, unstaged, submodule, [head, index, worktree_mode], [head_oid, index_oid], score) = read(&mut fields).ok_or_else(|| unreadable(token))?;
        self.push(Entry {
            path: fields.rest,
            original,
            kind: if original.is_some() { Kind::Renamed(score) } else { Kind::Tracked },
            staged,
            unstaged,
            submodule,
            head: Side { mode: head, oid: head_oid },
            index: Side { mode: index, oid: index_oid },
            worktree_mode,
        });
        Ok(())
    }

    /// `u XY sub m1 m2 m3 mW h1 h2 h3 path`
    fn unmerged(&mut self, token: &[u8]) -> GitResult<()> {
        let mut fields = Fields { rest: token };
        let read = |fields: &mut Fields<'_>| -> Option<(u8, u8, Submodule, [u32; 4], [Oid; 3])> {
            fields.next()?;
            let (staged, unstaged) = fields.letters()?;
            let submodule = fields.submodule()?;
            let modes = [fields.mode()?, fields.mode()?, fields.mode()?, fields.mode()?];
            Some((staged, unstaged, submodule, modes, [fields.oid()?, fields.oid()?, fields.oid()?]))
        };
        let (staged, unstaged, submodule, modes, oids) = read(&mut fields).ok_or_else(|| unreadable(token))?;
        let side = |stage: usize| Side { mode: modes[stage], oid: oids[stage] };
        self.push(Entry {
            path: fields.rest,
            original: None,
            kind: Kind::Unmerged([side(0), side(1), side(2)]),
            staged,
            unstaged,
            submodule,
            head: Side::default(),
            index: Side::default(),
            worktree_mode: modes[3],
        });
        Ok(())
    }

    fn finish(self) -> Snapshot {
        let mut snapshot = self.snapshot;
        let text = std::mem::take(&mut snapshot.text);
        let path = |record: &Record| &text[record.path.start as usize..(record.path.start + record.path.len) as usize];
        snapshot.records.sort_by(|a, b| path(a).cmp(path(b)));
        snapshot.text = text;
        for (index, record) in snapshot.records.iter().enumerate() {
            let index = index as u32;
            // Added to the index and then deleted from the disk: the same as in the last commit, which doesn't have it.
            if !(record.staged == b'A' && record.unstaged == b'D') {
                snapshot.all.push(index);
            }
            if matches!(record.kind, Kind::Unmerged(_)) {
                snapshot.conflicts.push(index);
                continue;
            }
            if record.staged != UNCHANGED {
                snapshot.staged.push(index);
            }
            if record.unstaged != UNCHANGED {
                snapshot.changes.push(index);
            }
        }
        snapshot
    }
}

struct Fields<'a> {
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    fn next(&mut self) -> Option<&'a [u8]> {
        let end = self.rest.iter().position(|byte| *byte == b' ')?;
        let field = &self.rest[..end];
        self.rest = &self.rest[end + 1..];
        Some(field)
    }

    fn letters(&mut self) -> Option<(u8, u8)> {
        let [staged, unstaged] = self.next()? else {
            return None;
        };
        Some((*staged, *unstaged))
    }

    fn submodule(&mut self) -> Option<Submodule> {
        let [is, moved, modified, untracked] = self.next()? else {
            return None;
        };
        Some(Submodule { is: *is == b'S', moved: *moved == b'C', modified: *modified == b'M', untracked: *untracked == b'U' })
    }

    fn mode(&mut self) -> Option<u32> {
        u32::from_str_radix(std::str::from_utf8(self.next()?).ok()?, 8).ok()
    }

    fn oid(&mut self) -> Option<Oid> {
        Oid::parse(self.next()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(snapshot: &Snapshot, section: Section) -> Vec<String> {
        snapshot.rows(section, 0, usize::MAX).map(|entry| String::from_utf8_lossy(entry.path).into_owned()).collect()
    }

    #[test]
    fn odd_names_conflicts_renames_and_submodules_survive_being_saved() {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let zero = "0".repeat(40);
        let lines: Vec<Vec<u8>> = vec![
            format!("# branch.oid {a}").into(),
            b"# branch.head feature/with space".to_vec(),
            b"# branch.upstream origin/feature".to_vec(),
            b"# branch.ab +3 -12".to_vec(),
            b"# stash 2".to_vec(),
            [format!("1 M. N... 100644 100644 100644 {a} {b} ").as_bytes(), b"line\nbreak and  spaces .txt"].concat(),
            [format!("1 .M N... 100644 100755 100755 {a} {a} ").as_bytes(), b"not-utf8-\xff\xfe"].concat(),
            format!("2 RM N... 100644 100644 100644 {a} {a} R87 new name.txt").into(),
            b"old name.txt".to_vec(),
            format!("1 .M SCMU 160000 160000 160000 {a} {a} vendor/lib").into(),
            format!("u UD N... 100644 100644 000000 100644 {a} {b} {zero} both.txt").into(),
            format!("1 AM N... 000000 100644 100644 {zero} {c} added.txt").into(),
            format!("1 AD N... 000000 100644 000000 {zero} {c} added then gone.txt").into(),
            b"? # looks like a header.txt".to_vec(),
        ];
        let output: Vec<u8> = lines.iter().flat_map(|line| line.iter().copied().chain([0])).collect();
        let snapshot = Snapshot::parse(&output).unwrap();

        assert_eq!(snapshot.branch.ahead_behind, Some((3, 12)));
        assert_eq!(snapshot.branch.name.as_deref(), Some("feature/with space"));
        assert_eq!(paths(&snapshot, Section::Staged), ["added then gone.txt", "added.txt", "line\nbreak and  spaces .txt", "new name.txt"]);
        assert_eq!(paths(&snapshot, Section::Conflicts), ["both.txt"]);
        assert_eq!(snapshot.section_len(Section::Changes), 6, "a partly staged file is in both sections");
        // One row per path, and none for a file that's neither in the last commit nor on disk.
        assert_eq!(
            paths(&snapshot, Section::All),
            ["# looks like a header.txt", "added.txt", "both.txt", "line\nbreak and  spaces .txt", "new name.txt", "not-utf8-\u{fffd}\u{fffd}", "vendor/lib"]
        );
        assert_eq!(snapshot.find(b"new name.txt").unwrap().original, Some(&b"old name.txt"[..]));
        assert!(snapshot.find(b"vendor/lib").unwrap().submodule.untracked);
        assert!(snapshot.find(b"not-utf8-\xff\xfe").is_some());

        let again = Snapshot::parse(&snapshot.to_porcelain()).unwrap();
        assert!(snapshot.entries().eq(again.entries()));
        assert_eq!(snapshot.branch, again.branch);
    }

    #[test]
    fn the_filter_needs_every_word_with_its_letters_in_order_and_ignores_case_and_accents() {
        let zero = "0".repeat(40);
        let lines = ["src/pages/Git/ChangesList.tsx", "src/states/gitState.ts", "README.md", "docs/Café menu.md"].map(|path| format!("1 .M N... 100644 100644 100644 {zero} {zero} {path}"));
        let output: Vec<u8> = lines.iter().flat_map(|line| line.bytes().chain([0])).collect();
        let snapshot = Snapshot::parse(&output).unwrap();
        let found = |text: &str| snapshot.matching(Section::Changes, text).into_iter().map(|position| paths(&snapshot, Section::Changes)[position as usize].clone()).collect::<Vec<_>>();
        assert_eq!(found("chlst"), ["src/pages/Git/ChangesList.tsx"]);
        // Every word has to be found, in any order.
        assert_eq!(found("state GIT"), ["src/states/gitState.ts"]);
        assert_eq!(found("cafe"), ["docs/Café menu.md"]);
        assert!(found("tsxx").is_empty());
        assert!(found("readme tsx").is_empty());
    }

    #[test]
    fn a_torn_line_is_an_error_and_not_a_missing_file() {
        assert!(Snapshot::parse(b"1 M. N... 100644 100644\0").is_err());
        assert!(Snapshot::parse(b"1 M. N... 100644 100644 100644 zz zz file.txt\0").is_err());
    }
}
