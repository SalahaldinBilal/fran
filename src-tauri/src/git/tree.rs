//! The one list as folders. Built from the rows the window shows, in their order, so sorting and the filter work the
//! same as in the flat list.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use super::commands::ChangesOrder;

pub enum Node {
    Folder {
        /// With a `/` at the end. A chain of folders that only hold one folder is one node.
        path: Vec<u8>,
        /// Where its shown name starts in `path`.
        name_at: usize,
        /// Its files in `Tree::leaves`.
        leaves: Range<u32>,
        /// The node after its last one.
        end: u32,
    },
    File {
        position: u32,
    },
}

pub struct TreeNode {
    pub node: Node,
    pub depth: u32,
}

pub struct Tree {
    pub nodes: Vec<TreeNode>,
    /// Every file's position in the one list, in the order the tree shows them, so a folder's files are one range.
    pub leaves: Vec<u32>,
    pub folders: HashMap<Vec<u8>, usize>,
}

#[derive(Default)]
struct Dir {
    /// By name with case aside, then the name itself.
    dirs: BTreeMap<(Vec<u8>, Vec<u8>), Dir>,
    files: Vec<u32>,
}

impl Tree {
    /// `files` in the order they're shown. Folders come before files, by name.
    pub fn build<'a>(files: impl IntoIterator<Item = (u32, &'a [u8])>) -> Self {
        let mut root = Dir::default();
        for (position, path) in files {
            // An untracked folder folded into one row is a file here.
            let path = path.strip_suffix(b"/").unwrap_or(path);
            let mut parts: Vec<&[u8]> = path.split(|byte| *byte == b'/').collect();
            parts.pop();
            let mut dir = &mut root;
            for part in parts {
                dir = dir.dirs.entry((part.to_ascii_lowercase(), part.to_vec())).or_default();
            }
            dir.files.push(position);
        }
        let mut tree = Self { nodes: Vec::new(), leaves: Vec::new(), folders: HashMap::new() };
        tree.add(&root, &[], 0);
        tree
    }

    fn add(&mut self, dir: &Dir, prefix: &[u8], depth: u32) {
        for ((_, name), sub) in &dir.dirs {
            let mut path = [prefix, name.as_slice(), b"/"].concat();
            let mut inner = sub;
            while inner.files.is_empty()
                && inner.dirs.len() == 1
                && let Some(((_, next), deeper)) = inner.dirs.iter().next()
            {
                path.extend_from_slice(next);
                path.push(b'/');
                inner = deeper;
            }
            let at = self.nodes.len();
            let first = self.leaves.len() as u32;
            self.nodes.push(TreeNode { node: Node::Folder { path: path.clone(), name_at: prefix.len(), leaves: first..first, end: 0 }, depth });
            self.add(inner, &path, depth + 1);
            let (last, after) = (self.leaves.len() as u32, self.nodes.len() as u32);
            if let Node::Folder { leaves, end, .. } = &mut self.nodes[at].node {
                leaves.end = last;
                *end = after;
            }
            self.folders.insert(path, at);
        }
        for position in &dir.files {
            self.nodes.push(TreeNode { node: Node::File { position: *position }, depth });
            self.leaves.push(*position);
        }
    }

    /// The nodes shown with only these folders open, every other one closed. None opens them all.
    pub fn lines(&self, open: Option<&HashSet<Vec<u8>>>) -> Vec<u32> {
        let mut lines = Vec::new();
        let mut at = 0;
        while at < self.nodes.len() {
            lines.push(at as u32);
            at = match &self.nodes[at].node {
                Node::Folder { path, end, .. } if open.is_some_and(|open| !open.contains(path)) => *end as usize,
                _ => at + 1,
            };
        }
        lines
    }

    /// The files of a folder that's in the tree.
    pub fn files_in(&self, folder: &[u8]) -> Option<&[u32]> {
        let at = *self.folders.get(folder)?;
        match &self.nodes[at].node {
            Node::Folder { leaves, .. } => Some(&self.leaves[leaves.start as usize..leaves.end as usize]),
            Node::File { .. } => None,
        }
    }

    /// The folders a file is in, the outermost first.
    pub fn folders_above(&self, position: u32) -> Vec<&[u8]> {
        let Some(leaf) = self.leaves.iter().position(|at| *at == position) else { return Vec::new() };
        self.nodes
            .iter()
            .filter_map(|node| match &node.node {
                Node::Folder { path, leaves, .. } if leaves.contains(&(leaf as u32)) => Some(path.as_slice()),
                _ => None,
            })
            .collect()
    }
}

/// The list's version and how the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListKey {
    pub version: u64,
    pub order: ChangesOrder,
    pub filter: String,
    pub conflicts_only: bool,
}

impl ListKey {
    /// Some files may be left out of the list.
    pub fn narrowed(&self) -> bool {
        self.conflicts_only || !self.filter.is_empty()
    }
}

/// The last tree and the last lines shown of it, so scrolling builds nothing again.
#[derive(Default)]
pub struct TreeCache {
    tree: Option<(ListKey, Arc<Tree>)>,
    lines: Option<(ListKey, Option<Vec<Vec<u8>>>, Arc<Vec<u32>>)>,
}

impl TreeCache {
    pub fn tree(&mut self, key: &ListKey, build: impl FnOnce() -> Tree) -> Arc<Tree> {
        if let Some((at, tree)) = &self.tree
            && at == key
        {
            return tree.clone();
        }
        let tree = Arc::new(build());
        self.tree = Some((key.clone(), tree.clone()));
        tree
    }

    /// While the list is narrowed every folder is open, so no match is hidden in a closed one.
    pub fn lines(&mut self, key: &ListKey, tree: &Tree, open: Vec<Vec<u8>>) -> Arc<Vec<u32>> {
        let mut open = (!key.narrowed()).then_some(open);
        if let Some(open) = &mut open {
            open.sort();
            open.dedup();
        }
        if let Some((at, shown, lines)) = &self.lines
            && at == key
            && shown == &open
        {
            return lines.clone();
        }
        let set: Option<HashSet<Vec<u8>>> = open.as_ref().map(|open| open.iter().cloned().collect());
        let lines = Arc::new(tree.lines(set.as_ref()));
        self.lines = Some((key.clone(), open, lines.clone()));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(tree: &Tree, open: Option<&[&str]>) -> Vec<String> {
        let open: Option<HashSet<Vec<u8>>> = open.map(|open| open.iter().map(|path| path.as_bytes().to_vec()).collect());
        tree.lines(open.as_ref())
            .into_iter()
            .map(|at| {
                let node = &tree.nodes[at as usize];
                let indent = "  ".repeat(node.depth as usize);
                match &node.node {
                    Node::Folder { path, name_at, .. } => format!("{indent}{}", String::from_utf8_lossy(&path[*name_at..])),
                    Node::File { position } => format!("{indent}#{position}"),
                }
            })
            .collect()
    }

    fn tree_of(paths: &[&str]) -> Tree {
        Tree::build(paths.iter().enumerate().map(|(at, path)| (at as u32, path.as_bytes())))
    }

    #[test]
    fn folders_come_first_and_chains_of_single_folders_are_one_row() {
        let tree = tree_of(&["README.md", "src/components/Diff/View.tsx", "src/components/Diff/Body.tsx", "src/App.tsx", "build/"]);
        assert_eq!(shown(&tree, None), ["src/", "  components/Diff/", "    #1", "    #2", "  #3", "#0", "#4"]);
        assert_eq!(tree.files_in(b"src/").unwrap(), [1, 2, 3]);
        assert_eq!(tree.files_in(b"src/components/Diff/").unwrap(), [1, 2]);
        assert!(tree.files_in(b"src/components/").is_none());
    }

    #[test]
    fn folders_start_closed_and_opening_one_leaves_the_folders_inside_it_closed() {
        let tree = tree_of(&["a/b/one", "a/two", "a/c/d/three", "z"]);
        assert_eq!(shown(&tree, Some(&[])), ["a/", "#3"]);
        assert_eq!(shown(&tree, Some(&["a/"])), ["a/", "  b/", "  c/d/", "  #1", "#3"]);
        assert_eq!(shown(&tree, Some(&["a/", "a/c/d/"])), ["a/", "  b/", "  c/d/", "    #2", "  #1", "#3"]);
        // A folder open inside a closed one stays hidden until that one opens.
        assert_eq!(shown(&tree, Some(&["a/b/"])), ["a/", "#3"]);
    }

    #[test]
    fn folders_sort_with_case_aside_and_files_keep_the_order_given() {
        let tree = Tree::build([(5, b"lib/b".as_slice()), (2, b"Docs/x".as_slice()), (9, b"lib/a".as_slice()), (1, b"docs2/y".as_slice())]);
        assert_eq!(shown(&tree, None), ["Docs/", "  #2", "docs2/", "  #1", "lib/", "  #5", "  #9"]);
    }
}
