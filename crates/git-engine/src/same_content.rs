//! Files git lists as changed although it would store the same content for them. Git goes by the size it last saw on
//! disk, so a build that writes other line endings than the checkout had leaves files nothing can be committed from.

use std::collections::{BTreeSet, HashMap};

use crate::checkout::Checkout;
use crate::diff::sides::Stamp;
use crate::error::GitResult;
use crate::oid::Oid;
use crate::paths::nul_list;
use crate::status::{Kind, Snapshot, UNCHANGED};

const REGULAR_FILE: u32 = 0o100000;
const FILE_TYPE: u32 = 0o170000;

/// By path: the version on disk and in the index that were compared, and whether they're the same.
pub(crate) type Compared = HashMap<Vec<u8>, (Stamp, Oid, bool)>;

impl Checkout {
    /// The list without the files that are only different on disk. When git can't say, they stay.
    pub(crate) async fn without_same_content(&self, snapshot: Snapshot) -> Snapshot {
        let mut compared = self.same_content().lock().await;
        let mut same = BTreeSet::new();
        let mut unknown = Vec::new();
        let mut asked = Vec::new();
        for entry in snapshot.entries() {
            let only_content = entry.kind == Kind::Tracked && entry.staged == UNCHANGED && entry.unstaged == b'M' && entry.index.mode == entry.worktree_mode;
            // One path per line is all `hash-object` takes, and it reads a leading quote as an escaped name.
            let nameable = !entry.path.contains(&b'\n') && !entry.path.starts_with(b"\"");
            if only_content && entry.index.mode & FILE_TYPE == REGULAR_FILE && nameable && self.converts(entry.path).await {
                asked.push((entry.path, entry.index.oid));
            }
        }
        if asked.is_empty() {
            return snapshot;
        }
        let stamps = self.stamps(&asked.iter().map(|(path, _)| *path).collect::<Vec<_>>()).await;
        for ((path, oid), stamp) in asked.into_iter().zip(stamps) {
            match compared.get(path) {
                Some((then, with, is_same)) if (*then, *with) == (stamp, oid) => {
                    if *is_same {
                        same.insert(path.to_vec());
                    }
                }
                _ => unknown.push((path.to_vec(), stamp, oid)),
            }
        }
        if let Ok(stored) = self.stored_ids(&unknown).await {
            for ((path, stamp, oid), stored) in unknown.into_iter().zip(stored) {
                if stored == Some(oid) {
                    same.insert(path.clone());
                }
                compared.insert(path, (stamp, oid, stored == Some(oid)));
            }
        }
        if same.is_empty() { snapshot } else { snapshot.replacing(&same, &Snapshot::default()) }
    }

    /// The ids git would store these files under.
    async fn stored_ids(&self, files: &[(Vec<u8>, Stamp, Oid)]) -> GitResult<Vec<Option<Oid>>> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let list: Vec<u8> = files.iter().flat_map(|(path, ..)| path.iter().copied().chain([b'\n'])).collect();
        let ids = self.command().args(["hash-object", "--stdin-paths"]).stdin(list).background().text().await?;
        Ok(ids.lines().map(|id| Oid::parse(id.as_bytes())).collect())
    }

    /// Tells git's index about the files left out of the list, since git would refuse to switch over them.
    pub(crate) async fn settle_same_content(&self) {
        let mut compared = self.same_content().lock().await;
        let (paths, then): (Vec<&[u8]>, Vec<Stamp>) = compared.iter().filter(|(_, (.., same))| *same).map(|(path, (then, ..))| (path.as_slice(), *then)).unzip();
        if paths.is_empty() {
            return;
        }
        // One edited since has to stay out, or its edit would be staged.
        let now = self.stamps(&paths).await;
        let settled = paths.into_iter().zip(then).zip(now).filter(|((_, then), now)| then == now).map(|((path, _), _)| path);
        let _ = self.command().args(["update-index", "-z", "--stdin"]).stdin(nul_list(settled)).run().await;
        compared.retain(|_, (.., same)| !*same);
    }
}
