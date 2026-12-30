//! History lists: one `git log` per list, read into a table as git prints it, with the graph worked out row by row.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

use crate::checkout::Checkout;
use crate::error::{GitError, GitResult, Problem};
use crate::history::{CommitSummary, parse_summary, summary_format};
use crate::reads::ObjectKind;


/// What a history list shows. Empty is the current branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryQuery {
    #[serde(default)]
    pub all_branches: bool,
    /// Another branch or a tag by its full name, like `refs/heads/main`.
    pub branch: Option<String>,
    pub author: Option<String>,
    /// The author's date, seconds since 1970, both ends included.
    pub since: Option<i64>,
    pub until: Option<i64>,
    /// A file or folder from the repository's root.
    pub path: Option<String>,
    /// Found anywhere in the message, its body too.
    pub message: Option<String>,
    pub code: Option<CodeSearch>,
    pub lines: Option<LineRange>,
}

/// Commits that added or removed this text (`-S`), or changed lines matching it as a regular expression (`-G`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSearch {
    pub text: String,
    pub regex: bool,
}

/// Lines of a file as they are in `commit`, counted from 1, both ends included.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineRange {
    pub path: String,
    pub from: u32,
    pub to: u32,
    pub commit: String,
}

impl HistoryQuery {
    fn text(value: &Option<String>) -> Option<&str> {
        value.as_deref().map(str::trim).filter(|text| !text.is_empty())
    }

    /// Only a list whose every commit's parents are in it too can be drawn as a graph.
    fn cut(&self) -> bool {
        Self::text(&self.author).is_some() || self.since.is_some() || self.until.is_some() || Self::text(&self.message).is_some() || self.code.as_ref().is_some_and(|code| !code.text.is_empty()) || self.lines.is_some()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    #[serde(flatten)]
    pub commit: CommitSummary,
    /// Local and remote branches at this commit, short names.
    pub branches: Vec<String>,
    pub head: bool,
    pub graph: Option<GraphRow>,
}

impl AsRef<CommitSummary> for HistoryRow {
    fn as_ref(&self) -> &CommitSummary {
        &self.commit
    }
}

/// One row of the graph. Lines are `[from, to, color]`: through the top half from a column at the row's top edge to
/// one at its middle, through the bottom half from the middle to the bottom edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRow {
    pub node: u16,
    pub color: u16,
    pub up: Vec<[u16; 3]>,
    pub down: Vec<[u16; 3]>,
}

/// The commit each column waits for, with the column's color.
#[derive(Default)]
struct Lanes {
    columns: Vec<Option<(String, u16)>>,
    colors: u16,
    /// Git lists by date as it walks, so with a clock that was wrong a parent can come before its child. A line to
    /// one already placed would run on forever, so there's none.
    placed: std::collections::HashSet<String>,
}

impl Lanes {
    fn free(&mut self) -> usize {
        match self.columns.iter().position(Option::is_none) {
            Some(column) => column,
            None => {
                self.columns.push(None);
                self.columns.len() - 1
            }
        }
    }

    fn new_color(&mut self) -> u16 {
        let color = self.colors;
        self.colors = self.colors.wrapping_add(1);
        color
    }

    fn place(&mut self, id: &str, parents: &[String]) -> GraphRow {
        let waiting: Vec<usize> = self.columns.iter().enumerate().filter(|(_, lane)| lane.as_ref().is_some_and(|(wanted, _)| wanted == id)).map(|(column, _)| column).collect();
        let (node, color) = match waiting.first() {
            Some(&column) => (column, self.columns[column].as_ref().map_or(0, |(_, color)| *color)),
            None => {
                let column = self.free();
                (column, self.new_color())
            }
        };
        let mut up = Vec::new();
        for (column, lane) in self.columns.iter().enumerate() {
            if let Some((wanted, lane_color)) = lane {
                let to = if wanted == id { node } else { column };
                up.push([column as u16, to as u16, *lane_color]);
            }
        }
        for column in waiting {
            self.columns[column] = None;
        }
        let mut down: Vec<[u16; 3]> = self.columns.iter().enumerate().filter_map(|(column, lane)| lane.as_ref().map(|(_, lane_color)| [column as u16, column as u16, *lane_color])).collect();
        self.placed.insert(id.to_string());
        let unplaced: Vec<(usize, &String)> = parents.iter().enumerate().filter(|(_, parent)| !self.placed.contains(*parent)).collect();
        for (index, parent) in unplaced {
            if let Some(column) = self.columns.iter().position(|lane| lane.as_ref().is_some_and(|(wanted, _)| wanted == parent)) {
                let lane_color = self.columns[column].as_ref().map_or(0, |(_, lane_color)| *lane_color);
                down.push([node as u16, column as u16, lane_color]);
                continue;
            }
            let (column, lane_color) = if index == 0 && self.columns[node].is_none() {
                (node, color)
            } else {
                let column = self.free();
                (column, self.new_color())
            };
            self.columns[column] = Some((parent.clone(), lane_color));
            down.push([node as u16, column as u16, lane_color]);
        }
        while self.columns.last().is_some_and(Option::is_none) {
            self.columns.pop();
        }
        GraphRow { node: node as u16, color, up, down }
    }
}

#[derive(Default)]
struct Table {
    rows: Arc<Vec<HistoryRow>>,
    /// Columns the widest row of the graph so far takes, so the window lines rows up without reading them all.
    lanes: u16,
    done: bool,
    stopped: bool,
    error: Option<GitError>,
}

fn width(graph: &GraphRow) -> u16 {
    graph.up.iter().chain(&graph.down).map(|line| line[0].max(line[1]) + 1).max().unwrap_or(0).max(graph.node + 1)
}

/// Turns git's output into rows as it comes.
struct Reader {
    pending: Vec<u8>,
    lanes: Option<Lanes>,
    since: Option<i64>,
    until: Option<i64>,
    table: Arc<Mutex<Table>>,
    grown: Arc<watch::Sender<u64>>,
}

impl Reader {
    fn push(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let Some(end) = self.pending.iter().rposition(|byte| *byte == 0) else { return };
        let records: Vec<u8> = self.pending.drain(..=end).collect();
        let rows: Vec<HistoryRow> = records.split(|byte| *byte == 0).filter_map(|record| self.row(record)).collect();
        self.add(rows);
    }

    fn finish(&mut self) {
        let rest = std::mem::take(&mut self.pending);
        let rows: Vec<HistoryRow> = self.row(&rest).into_iter().collect();
        self.add(rows);
    }

    fn row(&mut self, record: &[u8]) -> Option<HistoryRow> {
        let text = String::from_utf8_lossy(record);
        let (commit, [names]) = parse_summary(&text)?;
        let (branches, head) = decorations(names);
        if self.since.is_some_and(|since| commit.authored_at < since) || self.until.is_some_and(|until| commit.authored_at > until) {
            return None;
        }
        let graph = self.lanes.as_mut().map(|lanes| lanes.place(&commit.id, &commit.parents));
        Some(HistoryRow { commit, branches, head, graph })
    }

    fn add(&self, rows: Vec<HistoryRow>) {
        if rows.is_empty() {
            return;
        }
        if let Ok(mut table) = self.table.lock() {
            let widest = rows.iter().filter_map(|row| row.graph.as_ref()).map(width).max().unwrap_or(0);
            table.lanes = table.lanes.max(widest);
            Arc::make_mut(&mut table.rows).extend(rows);
        }
        self.grown.send_modify(|count| *count += 1);
    }
}

/// `%D` with only branches decorated: `HEAD -> main, origin/main, origin/HEAD`.
fn decorations(text: &str) -> (Vec<String>, bool) {
    let mut head = false;
    let mut branches = Vec::new();
    for name in text.split(", ").map(str::trim).filter(|name| !name.is_empty()) {
        let name = match name.strip_prefix("HEAD -> ") {
            Some(branch) => {
                head = true;
                branch
            }
            None if name == "HEAD" => {
                head = true;
                continue;
            }
            None => name,
        };
        if !name.ends_with("/HEAD") {
            branches.push(name.to_string());
        }
    }
    (branches, head)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub rows: Vec<HistoryRow>,
    /// Git is done, or was stopped.
    pub done: bool,
    pub stopped: bool,
    /// Rows read so far.
    pub loaded: usize,
    /// Columns the widest row of the graph read so far takes.
    pub lanes: u16,
}

/// One list being read. Dropping it stops git.
pub struct HistoryReading {
    pub query: HistoryQuery,
    table: Arc<Mutex<Table>>,
    grown: watch::Receiver<u64>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl HistoryReading {
    fn finished(query: HistoryQuery) -> Self {
        let table = Table { done: true, ..Table::default() };
        Self { query, table: Arc::new(Mutex::new(table)), grown: watch::channel(0).1, task: Mutex::new(None) }
    }

    fn damaged() -> GitError {
        GitError::general("The history list is damaged. Open History again.")
    }

    /// `count` rows from `from`, once git printed that many or is done, or what's there after `wait`.
    pub async fn rows(&self, from: usize, count: usize, wait: Duration) -> GitResult<HistoryPage> {
        let deadline = Instant::now() + wait;
        let mut grown = self.grown.clone();
        loop {
            {
                let table = self.table.lock().map_err(|_| Self::damaged())?;
                if let Some(error) = &table.error {
                    return Err(error.clone());
                }
                let enough = table.rows.len() >= from + count;
                if enough || table.done || Instant::now() >= deadline {
                    let rows = table.rows.iter().skip(from).take(count).cloned().collect();
                    return Ok(HistoryPage { rows, done: table.done, stopped: table.stopped, loaded: table.rows.len(), lanes: table.lanes });
                }
            }
            tokio::select! {
                changed = grown.changed() => {
                    if changed.is_err() {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
                () = sleep_until(deadline) => {}
            }
        }
    }

    /// Every row once git is done, for searching.
    pub async fn all(&self) -> GitResult<Arc<Vec<HistoryRow>>> {
        let mut grown = self.grown.clone();
        loop {
            {
                let table = self.table.lock().map_err(|_| Self::damaged())?;
                if let Some(error) = &table.error {
                    return Err(error.clone());
                }
                if table.done {
                    return Ok(table.rows.clone());
                }
            }
            if grown.changed().await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    pub fn done(&self) -> bool {
        self.table.lock().map(|table| table.done).unwrap_or(true)
    }

    /// Stops git and keeps what it found.
    pub fn stop(&self) {
        if let Some(task) = self.task.lock().ok().and_then(|mut task| task.take()) {
            task.abort();
        }
        if let Ok(mut table) = self.table.lock()
            && !table.done
        {
            table.done = true;
            table.stopped = true;
        }
    }
}

impl Drop for HistoryReading {
    fn drop(&mut self) {
        if let Some(task) = self.task.get_mut().ok().and_then(Option::take) {
            task.abort();
        }
    }
}

impl Checkout {
    /// Starts reading a history list. Rows come in as git finds them.
    pub async fn read_history(&self, query: HistoryQuery) -> GitResult<HistoryReading> {
        let start = HistoryQuery::text(&query.branch).unwrap_or("HEAD").to_string();
        let start_exists = self.reads().info(start.as_bytes()).await?.is_some();
        let lines = query.lines.clone();
        if let Some(lines) = &lines {
            if lines.from == 0 || lines.to < lines.from {
                return Err(GitError::general("Those lines aren't a range of the file"));
            }
            if crate::oid::Oid::parse(lines.commit.as_bytes()).is_none() {
                return Err(GitError::general(format!("\"{}\" isn't a commit id", lines.commit)));
            }
        } else if !start_exists && query.branch.is_some() {
            return Err(GitError::general("That branch or tag doesn't exist anymore"));
        } else if !start_exists && !query.all_branches {
            return Ok(HistoryReading::finished(query));
        }
        let path = if lines.is_some() { None } else { HistoryQuery::text(&query.path).map(|path| path.trim_matches('/').to_string()) };
        // A file is followed through renames, which git only does without a graph.
        let follows = match &path {
            Some(path) if start_exists => matches!(self.reads().info(format!("{start}:{path}").as_bytes()).await?, Some(info) if info.kind == ObjectKind::Blob),
            _ => false,
        };
        let graphed = !query.cut() && !follows;

        let mut command = self
            .command()
            .args(["log", "-z", &summary_format(&["%D"]), "--decorate=short", "--decorate-refs=refs/heads/", "--decorate-refs=refs/remotes/", "--decorate-refs=HEAD", "--no-show-signature", "--no-color"])
            .env("GIT_LITERAL_PATHSPECS", "1")
            .background();
        // Git's own order, newest first as it walks, so the first rows come at once. `--date-order` and `--topo-order`
        // walk every commit before printing one.
        if graphed && path.is_some() {
            command = command.arg("--parents");
        }
        if follows {
            command = command.arg("--follow");
        }
        let author = HistoryQuery::text(&query.author);
        let message = HistoryQuery::text(&query.message);
        if author.is_some() || message.is_some() {
            command = command.args(["--fixed-strings", "--regexp-ignore-case"]);
        }
        if let Some(author) = author {
            command = command.arg(format!("--author={author}"));
        }
        if let Some(message) = message {
            command = command.arg(format!("--grep={message}"));
        }
        if let Some(code) = query.code.as_ref().filter(|code| !code.text.is_empty()) {
            command = command.arg(format!("{}{}", if code.regex { "-G" } else { "-S" }, code.text));
        }
        match &lines {
            Some(lines) => command = command.arg(format!("-L{},{}:{}", lines.from, lines.to, lines.path)).arg("-s").args(["--end-of-options", &lines.commit]),
            None if query.all_branches => {
                command = command.args(["--branches", "--remotes", "--tags"]);
                if start_exists {
                    command = command.args(["--end-of-options", &start]);
                }
            }
            None => command = command.args(["--end-of-options", &start]),
        }
        command = command.arg("--");
        if let Some(path) = &path {
            command = command.arg(path);
        }

        let table = Arc::new(Mutex::new(Table::default()));
        let (sender, grown) = watch::channel(0);
        let sender = Arc::new(sender);
        let reader = Arc::new(Mutex::new(Reader { pending: Vec::new(), lanes: graphed.then(Lanes::default), since: query.since, until: query.until, table: table.clone(), grown: sender.clone() }));
        let feeding = reader.clone();
        let command = command.on_output(move |bytes| {
            if let Ok(mut reader) = feeding.lock() {
                reader.push(bytes);
            }
        });
        let ended = table.clone();
        let task = tokio::spawn(async move {
            let result = command.run().await;
            if let Ok(mut reader) = reader.lock() {
                reader.finish();
            }
            if let Ok(mut table) = ended.lock() {
                table.done = true;
                if let Err(error) = result {
                    let unreadable_pattern = error.problem == Problem::General && error.message.to_lowercase().contains("regex");
                    table.error = Some(if unreadable_pattern { GitError::general(format!("Git can't read that regular expression. {}", error.message)) } else { error });
                }
            }
            sender.send_modify(|count| *count += 1);
        });
        Ok(HistoryReading { query, table, grown, task: Mutex::new(Some(task)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepo;

    const WAIT: Duration = Duration::from_secs(20);

    async fn subjects(checkout: &Checkout, query: HistoryQuery) -> Vec<String> {
        let reading = checkout.read_history(query).await.unwrap();
        reading.all().await.unwrap().iter().map(|row| row.commit.subject.clone()).collect()
    }

    #[test]
    fn lanes_split_at_a_branch_and_join_at_its_merge() {
        // Newest first: M merges F into B, F and B both come from A.
        let mut lanes = Lanes::default();
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let merge = lanes.place("M", &ids(&["B", "F"]));
        assert_eq!((merge.node, merge.up.len()), (0, 0));
        assert_eq!(merge.down, [[0, 0, 0], [0, 1, 1]]);
        let main = lanes.place("B", &ids(&["A"]));
        assert_eq!(main.node, 0);
        assert_eq!(main.up, [[0, 0, 0], [1, 1, 1]]);
        assert_eq!(main.down, [[1, 1, 1], [0, 0, 0]]);
        let feature = lanes.place("F", &ids(&["A"]));
        assert_eq!(feature.node, 1);
        // F's line goes into A's lane, which column 0 already waits on.
        assert_eq!(feature.down, [[0, 0, 0], [1, 0, 0]]);
        let root = lanes.place("A", &[]);
        assert_eq!((root.node, root.up.clone(), root.down.clone()), (0, vec![[0, 0, 0]], vec![]));
        // A new tip starts in the first free column with a new color.
        let tip = lanes.place("T", &ids(&["X"]));
        assert_eq!((tip.node, tip.color), (0, 2));
    }

    #[test]
    fn a_parent_listed_before_its_child_gets_no_line_that_would_never_end() {
        // A commit made on a computer whose clock was behind comes after its parent.
        let mut lanes = Lanes::default();
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        lanes.place("P", &ids(&["R"]));
        let child = lanes.place("C", &ids(&["P"]));
        assert_eq!((child.node, child.down.clone()), (1, vec![[0, 0, 0]]));
        let root = lanes.place("R", &[]);
        assert_eq!((root.node, root.up.len()), (0, 1));
        assert!(lanes.columns.is_empty());
    }

    #[tokio::test]
    async fn rows_come_with_branches_and_a_graph_and_all_branches_lists_the_others_too() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "-c", "feature"]).await;
        repo.write("f.txt", "f\n");
        repo.commit_all("on feature").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("b.txt", "b\n");
        repo.commit_all("on main").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        assert_eq!(subjects(&checkout, HistoryQuery::default()).await, ["on main", "first"]);
        let all = checkout.read_history(HistoryQuery { all_branches: true, ..HistoryQuery::default() }).await.unwrap();
        let rows = all.all().await.unwrap();
        let shown: Vec<(&str, Vec<String>, bool)> = rows.iter().map(|row| (row.commit.subject.as_str(), row.branches.clone(), row.head)).collect();
        assert_eq!(shown.len(), 3);
        assert!(shown.contains(&("on main", vec!["main".to_string()], true)), "{shown:?}");
        assert!(shown.contains(&("on feature", vec!["feature".to_string()], false)));
        // The second tip's line bends into the lane already going down to the first commit.
        let graph = |subject: &str| rows.iter().find(|row| row.commit.subject == subject).unwrap().graph.clone().unwrap();
        let (newer, older, first) = (graph(&rows[0].commit.subject), graph(&rows[1].commit.subject), graph("first"));
        assert_eq!((newer.node, older.node), (0, 1));
        assert_eq!(older.down, [[0, 0, newer.color], [1, 0, newer.color]]);
        assert_eq!((first.node, first.up.len()), (0, 1));
        assert_eq!(all.rows(0, 10, WAIT).await.unwrap().lanes, 2);
    }

    #[tokio::test]
    async fn lists_another_branch_without_checking_it_out() {
        let repo = TestRepo::new().await;
        repo.write("a.txt", "a\n");
        repo.commit_all("first").await;
        repo.git(&["switch", "--quiet", "-c", "feature"]).await;
        repo.write("old.txt", "one\ntwo\nthree\n");
        repo.commit_all("on feature").await;
        repo.git(&["mv", "old.txt", "new.txt"]).await;
        repo.commit_all("rename on feature").await;
        repo.git(&["switch", "--quiet", "main"]).await;
        repo.write("b.txt", "b\n");
        repo.commit_all("on main").await;
        // A tag with the branch's name, which makes the short name ambiguous.
        repo.git(&["tag", "feature", "main"]).await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let feature = HistoryQuery { branch: Some("refs/heads/feature".to_string()), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, feature.clone()).await, ["rename on feature", "on feature", "first"]);
        let tag = HistoryQuery { branch: Some("refs/tags/feature".to_string()), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, tag).await, ["on main", "first"]);

        // The file is only on that branch, and still followed through its rename.
        let file = HistoryQuery { path: Some("new.txt".to_string()), ..feature.clone() };
        assert_eq!(subjects(&checkout, file).await, ["rename on feature", "on feature"]);

        repo.git(&["branch", "--quiet", "-D", "feature"]).await;
        assert!(checkout.read_history(feature).await.is_err());
    }

    #[tokio::test]
    async fn filters_cut_the_list_and_a_cut_list_has_no_graph() {
        let repo = TestRepo::new().await;
        repo.write("src/a.txt", "one\n");
        repo.commit_all("Add a").await;
        repo.write("docs/readme.md", "hello\n");
        repo.git(&["-c", "user.name=Zoë Müller", "-c", "user.email=zoe@example.org", "add", "--all"]).await;
        repo.git(&["-c", "user.name=Zoë Müller", "-c", "user.email=zoe@example.org", "commit", "--quiet", "-m", "Write the docs\n\nMentions the [parser] (once)."]).await;
        repo.write("src/a.txt", "one\nneedle here\n");
        repo.commit_all("Change a").await;
        repo.write("src/a.txt", "one\n");
        repo.commit_all("Take the needle out").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let path = HistoryQuery { path: Some("src".to_string()), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, path.clone()).await, ["Take the needle out", "Change a", "Add a"]);
        // A folder keeps its graph, with parents rewritten to the commits that touched it.
        let rows = checkout.read_history(path).await.unwrap().all().await.unwrap();
        assert!(rows.iter().all(|row| row.graph.is_some()));
        assert_eq!(rows[1].commit.parents, [rows[2].commit.id.clone()]);

        let author = HistoryQuery { author: Some("zoë".to_string()), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, author).await, ["Write the docs"]);
        // Plain text, so brackets and parentheses aren't a pattern.
        let message = HistoryQuery { message: Some("[PARSER] (once)".to_string()), ..HistoryQuery::default() };
        let rows = checkout.read_history(message).await.unwrap().all().await.unwrap();
        assert_eq!(rows.iter().map(|row| row.commit.subject.as_str()).collect::<Vec<_>>(), ["Write the docs"]);
        assert!(rows[0].graph.is_none());

        let added_or_removed = HistoryQuery { code: Some(CodeSearch { text: "needle".to_string(), regex: false }), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, added_or_removed).await, ["Take the needle out", "Change a"]);
        let pattern = HistoryQuery { code: Some(CodeSearch { text: "^hel*o$".to_string(), regex: true }), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, pattern).await, ["Write the docs"]);
        let broken = checkout.read_history(HistoryQuery { code: Some(CodeSearch { text: "(".to_string(), regex: true }), ..HistoryQuery::default() }).await.unwrap();
        assert!(broken.all().await.is_err());

        let dates = checkout.read_history(HistoryQuery::default()).await.unwrap().all().await.unwrap();
        let newest = dates[0].commit.authored_at;
        let until = HistoryQuery { until: Some(newest - 100_000), ..HistoryQuery::default() };
        assert!(subjects(&checkout, until).await.is_empty());
        let since = HistoryQuery { since: Some(newest - 100_000), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, since).await.len(), 4);
    }

    #[tokio::test]
    async fn a_file_is_followed_through_a_rename_and_lines_have_their_own_history() {
        let repo = TestRepo::new().await;
        repo.write("old.txt", "one\ntwo\nthree\nfour\nfive\n");
        repo.commit_all("Start").await;
        repo.write("old.txt", "one\nTWO\nthree\nfour\nfive\n");
        repo.commit_all("Shout two").await;
        repo.git(&["mv", "old.txt", "new.txt"]).await;
        repo.commit_all("Rename").await;
        repo.write("new.txt", "one\nTWO\nthree\nfour\nFIVE\n");
        repo.commit_all("Shout five").await;
        repo.write("other.txt", "x\n");
        repo.commit_all("Unrelated").await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();

        let file = HistoryQuery { path: Some("new.txt".to_string()), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, file).await, ["Shout five", "Rename", "Shout two", "Start"]);
        let head = checkout.log(None, 0, 1).await.unwrap()[0].id.clone();
        let lines = HistoryQuery { lines: Some(LineRange { path: "new.txt".to_string(), from: 2, to: 2, commit: head }), ..HistoryQuery::default() };
        assert_eq!(subjects(&checkout, lines).await, ["Shout two", "Start"]);
    }

    #[tokio::test]
    async fn rows_can_be_asked_for_before_git_is_done_and_stopping_keeps_them() {
        let repo = TestRepo::new().await;
        let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
        let empty = checkout.read_history(HistoryQuery::default()).await.unwrap();
        let page = empty.rows(0, 10, WAIT).await.unwrap();
        assert!(page.done && page.rows.is_empty());

        for number in 0..30 {
            repo.write("a.txt", &format!("{number}\n"));
            repo.commit_all(&format!("commit {number}")).await;
        }
        let reading = checkout.read_history(HistoryQuery::default()).await.unwrap();
        let first = reading.rows(0, 10, WAIT).await.unwrap();
        assert_eq!(first.rows.len(), 10);
        assert_eq!(first.rows[0].commit.subject, "commit 29");
        let rest = reading.rows(25, 10, WAIT).await.unwrap();
        assert_eq!(rest.rows.len(), 5);
        assert!(rest.done && !rest.stopped);
        reading.stop();
        assert!(!reading.rows(0, 1, WAIT).await.unwrap().stopped, "stopping a finished list changes nothing");
    }
}
