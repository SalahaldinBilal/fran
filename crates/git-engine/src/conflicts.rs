use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult};
use crate::paths::{absolute, nul_list, to_os};
use crate::status::Kind;

const FROM_STDIN: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];
const SUBMODULE: u32 = 0o160000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Block {
    Same { text: String },
    /// `base` only with `merge.conflictStyle` set to `diff3` or `zdiff3`.
    Conflict { ours: String, base: Option<String>, theirs: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictKind {
    BothChanged,
    BothAdded,
    DeletedByUs,
    DeletedByThem,
    BothDeleted,
    AddedByUs,
    AddedByThem,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictView {
    pub path: String,
    pub kind: ConflictKind,
    pub submodule: bool,
    pub blocks: Option<Vec<Block>>,
    /// Choices made on an older version of the file are refused.
    pub version: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Choice {
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
    Base,
    Text { text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Ours,
    Theirs,
}

fn version_of(bytes: &[u8]) -> String {
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{}-{:016x}", bytes.len(), hasher.finish())
}

fn is_marker(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\r', '\n']))
}

pub fn blocks(text: &str) -> Vec<Block> {
    enum Part {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let mut blocks = Vec::new();
    let (mut same, mut ours, mut base, mut theirs) = (String::new(), String::new(), None::<String>, String::new());
    let mut part = Part::Outside;
    for line in text.split_inclusive('\n') {
        match part {
            Part::Outside if is_marker(line, "<<<<<<<") => {
                if !same.is_empty() {
                    blocks.push(Block::Same { text: std::mem::take(&mut same) });
                }
                part = Part::Ours;
            }
            Part::Outside => same.push_str(line),
            Part::Ours if is_marker(line, "|||||||") => {
                base = Some(String::new());
                part = Part::Base;
            }
            Part::Ours | Part::Base if is_marker(line, "=======") => part = Part::Theirs,
            Part::Ours => ours.push_str(line),
            Part::Base => base.get_or_insert_default().push_str(line),
            Part::Theirs if is_marker(line, ">>>>>>>") => {
                blocks.push(Block::Conflict { ours: std::mem::take(&mut ours), base: base.take(), theirs: std::mem::take(&mut theirs) });
                part = Part::Outside;
            }
            Part::Theirs => theirs.push_str(line),
        }
    }
    if !matches!(part, Part::Outside) {
        return vec![Block::Same { text: text.to_string() }];
    }
    if !same.is_empty() {
        blocks.push(Block::Same { text: same });
    }
    blocks
}

fn put_together(blocks: &[Block], choices: &[Choice]) -> GitResult<String> {
    let conflicts = blocks.iter().filter(|block| matches!(block, Block::Conflict { .. })).count();
    if choices.len() != conflicts {
        return Err(GitError::general("Choose how to resolve every conflict in the file first"));
    }
    let mut choices = choices.iter();
    let mut text = String::new();
    for block in blocks {
        match block {
            Block::Same { text: same } => text.push_str(same),
            Block::Conflict { ours, base, theirs } => match choices.next() {
                Some(Choice::Ours) => text.push_str(ours),
                Some(Choice::Theirs) => text.push_str(theirs),
                Some(Choice::OursThenTheirs) => text.push_str(&format!("{ours}{theirs}")),
                Some(Choice::TheirsThenOurs) => text.push_str(&format!("{theirs}{ours}")),
                Some(Choice::Base) => text.push_str(base.as_deref().unwrap_or_default()),
                Some(Choice::Text { text: typed }) => text.push_str(typed),
                None => unreachable!("counted above"),
            },
        }
    }
    Ok(text)
}

fn kind_of(letters: (u8, u8)) -> ConflictKind {
    match letters {
        (b'D', b'D') => ConflictKind::BothDeleted,
        (b'A', b'U') => ConflictKind::AddedByUs,
        (b'U', b'D') => ConflictKind::DeletedByThem,
        (b'U', b'A') => ConflictKind::AddedByThem,
        (b'D', b'U') => ConflictKind::DeletedByUs,
        (b'A', b'A') => ConflictKind::BothAdded,
        _ => ConflictKind::BothChanged,
    }
}

impl Checkout {
    pub fn conflict(&self, path: &[u8]) -> GitResult<ConflictView> {
        let snapshot = self.snapshot();
        let shown = String::from_utf8_lossy(path).into_owned();
        let entry = snapshot.find(path).filter(|entry| matches!(entry.kind, Kind::Unmerged(_))).ok_or_else(|| GitError::general(format!("{shown} has no conflict anymore")))?;
        let Kind::Unmerged(sides) = entry.kind else { unreachable!("filtered above") };
        let submodule = sides.iter().any(|side| side.mode == SUBMODULE);
        let bytes = if submodule { None } else { crate::fs::read(absolute(self.root(), path)).ok() };
        let text = bytes.as_deref().filter(|bytes| !bytes[..bytes.len().min(8000)].contains(&0)).and_then(|bytes| std::str::from_utf8(bytes).ok());
        Ok(ConflictView { path: shown, kind: kind_of((entry.staged, entry.unstaged)), submodule, blocks: text.map(blocks), version: version_of(bytes.as_deref().unwrap_or_default()) })
    }

    /// One choice per conflict, in file order.
    pub async fn resolve_blocks(self: &Arc<Self>, path: Vec<u8>, version: String, choices: Vec<Choice>) -> GitResult<()> {
        self.write(move |checkout| async move {
            let file = absolute(checkout.root(), &path);
            let bytes = crate::fs::read(&file)?;
            if version_of(&bytes) != version {
                return Err(GitError::general("This file changed since it was shown. Look at it again."));
            }
            let text = std::str::from_utf8(&bytes).map_err(|_| GitError::general("Only text files can be put together block by block"))?;
            crate::fs::write(&file, put_together(&blocks(text), &choices)?)?;
            let command = checkout.command().args(["add", "--all"]).args(FROM_STDIN).env("GIT_LITERAL_PATHSPECS", "1");
            command.stdin(nul_list([path.as_slice()])).run().await?;
            Ok(())
        })
        .await
    }

    pub async fn take_side(self: &Arc<Self>, paths: Vec<Vec<u8>>, side: Side) -> GitResult<()> {
        self.write(move |checkout| async move {
            let snapshot = checkout.snapshot();
            for path in &paths {
                let Some(Kind::Unmerged(sides)) = snapshot.find(path).map(|entry| entry.kind) else { continue };
                let chosen = sides[if side == Side::Ours { 1 } else { 2 }];
                let literal = || checkout.command().env("GIT_LITERAL_PATHSPECS", "1");
                if chosen.mode == 0 {
                    literal().args(["rm", "--quiet", "--force", "--ignore-unmatch", "--"]).arg(to_os(path)).run().await?;
                } else if chosen.mode == SUBMODULE {
                    // Only the recorded commit changes. The submodule's checkout stays until it's updated.
                    checkout.set_index(path, Some((chosen.mode, chosen.oid))).await?;
                } else {
                    let flag = if side == Side::Ours { "--ours" } else { "--theirs" };
                    literal().args(["checkout", flag, "--"]).arg(to_os(path)).run().await?;
                    literal().args(["add", "--"]).arg(to_os(path)).run().await?;
                }
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merging::MergeHow;
    use crate::testing::TestRepo;

    #[tokio::test]
    async fn conflicts_come_in_blocks_with_the_base_and_a_deleted_side_is_taken_whole() {
        let repo = TestRepo::new().await;
        repo.git(&["config", "merge.conflictStyle", "diff3"]).await;
        repo.write("a.txt", "top\none\nmiddle\ntwo\nend\n");
        repo.write("gone.txt", "kept here\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "--create", "feature"]).await;
        repo.write("a.txt", "top\nONE\nmiddle\nTWO\nend\n");
        repo.write("gone.txt", "changed on feature\n");
        repo.commit_all("feature work").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("a.txt", "top\nuno\nmiddle\ndos\nend\n");
        repo.remove("gone.txt");
        repo.commit_all("main work").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        checkout.refresh().await.unwrap();
        assert!(checkout.merge("feature".into(), MergeHow::Merge).await.unwrap().stopped);

        let view = checkout.conflict(b"a.txt").unwrap();
        let conflict = |ours: &str, base: &str, theirs: &str| Block::Conflict { ours: ours.into(), base: Some(base.into()), theirs: theirs.into() };
        let same = |text: &str| Block::Same { text: text.into() };
        assert_eq!(view.blocks.unwrap(), [same("top\n"), conflict("uno\n", "one\n", "ONE\n"), same("middle\n"), conflict("dos\n", "two\n", "TWO\n"), same("end\n")]);
        assert_eq!(checkout.conflict(b"gone.txt").unwrap().kind, ConflictKind::DeletedByUs);

        let choices = vec![Choice::Theirs, Choice::Text { text: "both\n".into() }];
        repo.write("a.txt", "edited in an editor meanwhile\n");
        let refused = checkout.resolve_blocks(b"a.txt".to_vec(), view.version, choices.clone()).await.unwrap_err();
        assert!(refused.message.contains("changed since"), "{}", refused.message);
        repo.git(&["checkout", "--merge", "--", "a.txt"]).await;
        checkout.refresh().await.unwrap();
        let view = checkout.conflict(b"a.txt").unwrap();
        checkout.resolve_blocks(b"a.txt".to_vec(), view.version, choices).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.dir().join("a.txt")).unwrap(), "top\nONE\nmiddle\nboth\nend\n");

        checkout.take_side(vec![b"gone.txt".to_vec()], Side::Theirs).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.dir().join("gone.txt")).unwrap(), "changed on feature\n");
        assert_eq!(checkout.snapshot().section_len(crate::status::Section::Conflicts), 0);
    }
}
