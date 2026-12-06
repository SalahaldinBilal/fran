//! The engine's speed limits, on a repository with 50,000 files, 1,000 of them changed, 1,000,000 changed lines.
//! `cargo test --release -p git-engine bench -- --ignored --nocapture`

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::diff::open::{Diffs, comparison};
use crate::diff::rows::{Mode, Options, View};
use crate::diff::sides::Comparison;
use crate::diff::text::Text;
use crate::diff::{Diff, Whitespace};
use crate::history::{RENAME_LIMIT, Renames, matching_commits};
use crate::reads::{GitProgramReads, GitReads};
use crate::status::{Section, Snapshot};
use crate::testing::TestRepo;
use crate::Checkout;

const FILES: usize = 50_000;
const CHANGED: usize = 1_000;
const LINES: usize = 1_000;

fn name(number: usize) -> String {
    format!("packages/module-{:02}/src/part-{:02}/component-{number}.ts", number % 50, number / 50 % 40)
}

async fn repository() -> TestRepo {
    let repo = TestRepo::new().await;
    for number in 0..FILES {
        let lines = if number < CHANGED { LINES } else { 20 };
        let text: String = (0..lines).map(|line| format!("export const value{line} = compute({number}, {line});\n")).collect();
        repo.write(&name(number), &text);
    }
    repo.write(".gitignore", "target/\nnode_modules/\n");
    repo.commit_all("everything").await;
    // Older than the index, so git can trust the times it noted.
    tokio::time::sleep(Duration::from_secs(2)).await;
    repo.git(&["update-index", "--refresh"]).await;
    for number in 0..CHANGED {
        let text: String = (0..LINES).map(|line| format!("export const value{line} = computeAgain({number}, {line});\n")).collect();
        repo.write(&name(number), &text);
    }
    repo
}

struct Report(Vec<String>);

impl Report {
    fn check(&mut self, what: &str, took: Duration, limit: u64) {
        let over = took > Duration::from_millis(limit);
        println!("{} {what}: {took:.1?} (limit {limit} ms)", if over { "OVER" } else { "ok  " });
        if over {
            self.0.push(what.to_string());
        }
    }
}

async fn median<F: Future>(mut run: impl FnMut() -> F) -> Duration {
    let mut times = Vec::new();
    for _ in 0..7 {
        let start = Instant::now();
        run().await;
        times.push(start.elapsed());
    }
    times.sort();
    times[3]
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes a large repository and measures"]
async fn bench_status_and_reads() {
    let repo = repository().await;
    let mut report = Report(Vec::new());

    let plain = median(|| async { repo.command().args(["status", "--porcelain=v2", "-z"]).run().await.unwrap() }).await;
    println!("     git status without any config: {plain:.1?}");
    let configured = median(|| async { repo.program().command(repo.dir()).args(["status", "--porcelain=v2", "-z"]).run().await.unwrap() }).await;
    println!("     the same with this computer's git config: {configured:.1?}");

    let opened = median(|| async { Checkout::open(repo.program(), repo.dir()).await.unwrap() }).await;
    report.check("open a checkout", opened, 150);
    let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
    let start = Instant::now();
    checkout.refresh().await.unwrap();
    println!("     first refresh: {:.1?}", start.elapsed());
    report.check("whole refresh", median(|| async { checkout.refresh().await.unwrap() }).await, 400);
    assert_eq!(checkout.snapshot().section_len(Section::Changes), CHANGED);

    let one: BTreeSet<Vec<u8>> = BTreeSet::from([name(30_000).into_bytes()]);
    report.check("refresh one path", median(|| async { checkout.refresh_paths(one.clone()).await.unwrap() }).await, 150);

    let watching = checkout.watch(|error| panic!("{error:?}")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut snapshots = checkout.snapshots();
    let start = Instant::now();
    repo.write(&name(40_000), "changed\n");
    snapshots.wait_for(|snapshot| snapshot.section_len(Section::Changes) == CHANGED + 1).await.unwrap();
    report.check("save to list, in a folder not seen before", start.elapsed(), 150);
    let start = Instant::now();
    repo.write(&name(42_000), "changed\n");
    snapshots.wait_for(|snapshot| snapshot.section_len(Section::Changes) == CHANGED + 2).await.unwrap();
    report.check("save to list", start.elapsed(), 150);

    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = *checkout.edits().borrow();
    let start = Instant::now();
    for number in 0..5_000 {
        repo.write(&format!("target/debug/deps/{number}.o"), "x");
    }
    println!("     writing 5,000 ignored files: {:.1?}", start.elapsed());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(before, *checkout.edits().borrow());
    drop(watching);

    let saved = checkout.snapshot().to_porcelain();
    report.check("read a saved list of 1,000", median(|| async { Snapshot::parse(&saved).unwrap() }).await, 5);

    let reads = checkout.reads();
    reads.info(b"HEAD").await.unwrap();
    let spec = format!("HEAD:{}", name(5));
    report.check("one committed file", median(|| async { reads.object(spec.as_bytes(), u64::MAX).await.unwrap().unwrap() }).await, 10);
    let spawned = median(|| async { repo.command().args(["cat-file", "blob", &spec]).run().await.unwrap() }).await;
    println!("     the same with a new git process: {spawned:.1?}");
    // By the id the list has. By name, git walks down the folders first.
    let start = Instant::now();
    for number in 0..CHANGED {
        let oid = checkout.snapshot().find(name(number).as_bytes()).unwrap().index.oid;
        reads.object(oid.to_string().as_bytes(), u64::MAX).await.unwrap().unwrap();
        std::fs::read(repo.dir().join(name(number))).unwrap();
    }
    report.check("both sides of 1,000 changed files", start.elapsed(), 1_500);

    let diffs = Diffs::new(checkout.clone());
    diffs.warm_up().await;
    let snapshot = checkout.snapshot();
    let comparisons: Vec<Comparison> = snapshot.rows(Section::Changes, 0, CHANGED).map(|entry| comparison(&entry, Section::Changes)).collect();
    let start = Instant::now();
    diffs.open(&comparisons[500], Whitespace::Show, OPTIONS).await.unwrap().view.unwrap().1.lock().unwrap().rows(0, 200);
    report.check("the very first diff", start.elapsed(), 50);
    let mut next = 0;
    let opened = median(|| {
        next += 1;
        let (diffs, comparison) = (&diffs, &comparisons[next]);
        async move { diffs.open(comparison, Whitespace::Show, OPTIONS).await.unwrap().view.unwrap().1.lock().unwrap().rows(0, 200).len() }
    });
    report.check("click a file, to its first rows", opened.await, 30);
    let start = Instant::now();
    let counts = diffs.counts(comparisons.clone(), Whitespace::Show).await;
    report.check("count the lines of all 1,000 files", start.elapsed(), 2_000);
    println!("     added in total: {}", counts.iter().flatten().map(|counts| counts.added).sum::<u32>());
    let start = Instant::now();
    diffs.counts(comparisons, Whitespace::Show).await;
    report.check("count them again", start.elapsed(), 300);

    let cold = GitProgramReads::new(repo.program(), repo.dir().to_path_buf());
    let start = Instant::now();
    cold.object(spec.as_bytes(), u64::MAX).await.unwrap();
    println!("     first read of a newly opened repository: {:.1?}", start.elapsed());
    assert!(report.0.is_empty(), "over their limit: {:?}", report.0);
}

const OPTIONS: Options = Options { mode: Mode::Unified, context: 3, tab: 4, wrap: None };

#[tokio::test]
#[ignore = "measures"]
async fn bench_large_diffs() {
    let mut report = Report(Vec::new());
    let line = |number: usize, word: &str| format!("export const value{number} = {word}({number}, \"some text to make it a usual length\");\n");
    let text = |word: &str, lines: usize| Text::new((0..lines).map(|number| line(number, word)).collect::<String>().into_bytes());
    let bytes = |text: &Text| text.bytes().to_vec();

    let (old, new) = (bytes(&text("compute", 1_000_000)), bytes(&text("computeAgain", 1_000_000)));
    println!("     {} MB on each side", old.len() / 1024 / 1024);
    let start = Instant::now();
    let diff = Arc::new(Diff::compute(Text::new(old.clone()), Text::new(new), Whitespace::Show));
    report.check("compare 1,000,000 changed lines", start.elapsed(), 1_000);
    assert_eq!((diff.added, diff.removed), (1_000_000, 1_000_000));
    println!("     it takes {} MB of memory", diff.memory() / 1024 / 1024);

    let start = Instant::now();
    let mut view = View::new(diff.clone(), OPTIONS);
    report.check("lay it out", start.elapsed(), 250);
    report.check("200 rows in the middle", median(|| async { view.rows(999_900, 1_000_100).len() }).await, 5);
    let start = Instant::now();
    view.set_options(Options { mode: Mode::Split, wrap: Some(60), ..OPTIONS });
    report.check("lay it out again, wrapped and side by side", start.elapsed(), 500);
    report.check("200 rows of that", median(|| async { view.rows(500_000, 500_200).len() }).await, 5);

    // Every line is one of a few, so there are a great many ways to line them up.
    let mut seed = 1u64;
    let mut repeating = |lines: usize| {
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % 50
        };
        (0..lines).map(|_| format!("}} // {}\n", next())).collect::<String>().into_bytes()
    };
    let (a, b) = (repeating(1_000_000), repeating(1_000_000));
    let start = Instant::now();
    Diff::compute(Text::new(a), Text::new(b), Whitespace::Show);
    report.check("compare 1,000,000 lines that repeat and don't match", start.elapsed(), 10_000);

    // What a reformatted or generated source file looks like: most lines changed, closing braces and empty lines didn't.
    let code = |word: &str| {
        let line = |number: usize| match number % 7 {
            5 => "}\n".to_string(),
            6 => "\n".to_string(),
            _ => line(number, word),
        };
        Text::new((0..1_000_000).map(line).collect::<String>().into_bytes())
    };
    let (a, b) = (code("compute"), code("computeAgain"));
    let start = Instant::now();
    let found = Diff::compute(a, b, Whitespace::Show);
    report.check("compare 1,000,000 lines of code, most of them changed", start.elapsed(), 1_000);
    println!("     {} changes", found.changes.len());

    let mut one_edit = old.clone();
    let middle = one_edit.len() / 2;
    one_edit[middle] = b'#';
    let start = Instant::now();
    let small = Diff::compute(Text::new(old), Text::new(one_edit), Whitespace::Show);
    report.check("one change in 1,000,000 lines", start.elapsed(), 200);
    assert_eq!(small.changes.len(), 1);

    let (old, new) = (bytes(&text("compute", 130_000)), bytes(&text("computeAgain", 130_000)));
    println!("     {} MB on each side", old.len() / 1024 / 1024);
    let start = Instant::now();
    let diff = Arc::new(Diff::compute(Text::new(old), Text::new(new), Whitespace::Show));
    View::new(diff, OPTIONS).rows(0, 200);
    report.check("10 MB, to the first rows", start.elapsed(), 200);
    let (old, new) = (bytes(&text("compute", 12_000)), bytes(&text("computeAgain", 12_000)));
    let start = Instant::now();
    let diff = Arc::new(Diff::compute(Text::new(old), Text::new(new), Whitespace::Show));
    View::new(diff, OPTIONS).rows(0, 200);
    report.check("under 1 MB, to the first rows", start.elapsed(), 30);

    // The second half of a file moved above the first, the most moved lines looked at: 100,000 changed ones.
    let lines: Vec<String> = (0..100_000).map(|number| line(number, "compute")).collect();
    let (first, second) = lines.split_at(50_000);
    let (old, new) = (lines.concat().into_bytes(), [second, first].concat().concat().into_bytes());
    let diff = Arc::new(Diff::compute(Text::new(old), Text::new(new), Whitespace::Show));
    let start = Instant::now();
    View::new(diff.clone(), OPTIONS).rows(0, 200);
    report.check("100,000 lines, half moved, finding the moves and the first rows", start.elapsed(), 200);
    assert_eq!(diff.moved().new.iter().map(|range| range.len()).sum::<usize>(), (diff.added) as usize);

    // Unique lines with changes between them, which histogram takes the square of the lines for when it's whole.
    let every_third = |lines: usize| {
        let old = (0..lines).map(|number| line(number, "compute")).collect::<String>().into_bytes();
        let new = (0..lines).map(|number| line(number, if number % 3 == 0 { "computeAgain" } else { "compute" })).collect::<String>().into_bytes();
        (Text::new(old), Text::new(new))
    };
    let (old, new) = every_third(30_000);
    let start = Instant::now();
    let diff = Arc::new(Diff::compute(old, new, Whitespace::Show));
    View::new(diff.clone(), OPTIONS).rows(0, 200);
    report.check("30,000 lines, every third one changed, to the first rows", start.elapsed(), 30);
    assert_eq!(diff.changes.len(), 10_000);
    let (old, new) = every_third(1_000_000);
    let start = Instant::now();
    Diff::compute(old, new, Whitespace::Show);
    report.check("1,000,000 lines, every third one changed", start.elapsed(), 1_000);
    assert!(report.0.is_empty(), "over their limit: {:?}", report.0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes a repository with 100,000 commits and measures"]
async fn bench_searching_100_000_commits() {
    const COMMITS: usize = 100_000;
    const WORDS: [&str; 8] = ["Fix", "Add", "Update", "Remove", "Refactor", "Rename", "Speed up", "Document"];
    let repo = TestRepo::new().await;
    let mut stream = String::new();
    for number in 1..=COMMITS {
        let subject = format!("{} the {} handling in module-{}", WORDS[number % WORDS.len()], ["login", "cache", "upload", "theme", "search"][number % 5], number % 97);
        let parent = if number > 1 { format!("from :{}\n", number - 1) } else { String::new() };
        stream.push_str(&format!(
            "commit refs/heads/main\nmark :{number}\nauthor Person {} <person{}@example.org> {} +0000\ncommitter Person {} <person{}@example.org> {} +0000\ndata {}\n{subject}\n{parent}\n",
            number % 40, number % 40, 1_600_000_000 + number, number % 40, number % 40, 1_600_000_000 + number, subject.len(),
        ));
    }
    repo.command().args(["fast-import", "--quiet"]).stdin(stream.into_bytes()).run().await.unwrap();
    let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
    let mut report = Report(Vec::new());

    let start = Instant::now();
    let all = checkout.log_all("main").await.unwrap();
    report.check("read every commit of the branch", start.elapsed(), 1_500);
    assert_eq!(all.len(), COMMITS);
    report.check("search, many matches", median(|| async { matching_commits(&all, "fix cache") }).await, 100);
    report.check("search, a few matches", median(|| async { matching_commits(&all, "speed upload module-96") }).await, 100);
    report.check("search, the start of an id", median(|| async { matching_commits(&all, &all[77_777].id[..7]) }).await, 100);
    report.check("search, a letter that's nearly everywhere", median(|| async { matching_commits(&all, "e") }).await, 150);
    println!("     \"fix cache\" finds {}", matching_commits(&all, "fix cache").newest.len());

    // History's list, streamed in git's own order.
    let start = Instant::now();
    let reading = checkout.read_history(crate::log::HistoryQuery::default()).await.unwrap();
    let first = reading.rows(0, 200, std::time::Duration::from_secs(60)).await.unwrap();
    report.check("history list, the first 200 rows with their graph", start.elapsed(), 100);
    assert_eq!(first.rows.len(), 200);
    assert!(first.rows.iter().all(|row| row.graph.is_some()));
    let whole = reading.all().await.unwrap();
    report.check("history list, all of it", start.elapsed(), 2_000);
    assert_eq!(whole.len(), COMMITS);
    assert!(report.0.is_empty(), "over their limit: {:?}", report.0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes a commit that moves 20,000 files and measures"]
async fn bench_a_commit_moving_20_000_files() {
    const FILES: usize = 20_000;
    let repo = TestRepo::new().await;
    let file = |path: String, number: usize, changed: bool| {
        let text = format!("file {number}\nsome lines that make it look like code\nfn handle_{number}() {{}}\n{}", if changed { "changed\n" } else { "" });
        format!("M 100644 inline {path}\ndata {}\n{text}\n", text.len())
    };
    let commit = |branch: &str, mark: u32, from: Option<u32>| {
        let from = from.map_or(String::new(), |from| format!("from :{from}\ndeleteall\n"));
        format!("commit refs/heads/{branch}\nmark :{mark}\ncommitter Person <person@example.org> 1600000000 +0000\ndata 4\nmove\n{from}")
    };
    let mut stream = commit("main", 1, None);
    stream.extend((0..FILES).map(|number| file(format!("old/file-{number}.txt"), number, false)));
    // A folder moved and every file in it edited: git pairs files by name before it looks at the limit.
    stream.push_str(&commit("same-names", 2, Some(1)));
    stream.extend((0..FILES).map(|number| file(format!("new/file-{number}.txt"), number, true)));
    // The same with new names, which only the comparison the limit is for could pair.
    stream.push_str(&commit("new-names", 3, Some(1)));
    stream.extend((0..FILES).map(|number| file(format!("new/moved-{number}.txt"), number, true)));
    repo.command().args(["fast-import", "--quiet"]).stdin(stream.into_bytes()).run().await.unwrap();
    let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
    let tip = async |branch: &str| checkout.log(Some(branch), 0, 1).await.unwrap()[0].id.clone();
    let (same_names, new_names) = (tip("same-names").await, tip("new-names").await);
    let mut report = Report(Vec::new());

    let start = Instant::now();
    let quick = checkout.commit_files(&new_names, Renames::No).await.unwrap();
    report.check("list without renames, shown first", start.elapsed(), 200);
    assert_eq!(quick.files.len(), 2 * FILES);
    let start = Instant::now();
    let limited = checkout.commit_files(&new_names, Renames::UpTo(RENAME_LIMIT)).await.unwrap();
    report.check("new names, within git's rename limit", start.elapsed(), 200);
    assert!(limited.renames_skipped);
    assert_eq!(limited.files.len(), 2 * FILES);

    let start = Instant::now();
    let paired = checkout.commit_files(&same_names, Renames::UpTo(RENAME_LIMIT)).await.unwrap();
    println!("     same names, paired by name: {:?}, {} renames", start.elapsed(), paired.files.iter().filter(|file| file.status == b'R').count());
    assert!(!paired.renames_skipped);
    assert_eq!(paired.files.len(), FILES);
    assert!(report.0.is_empty(), "over their limit: {:?}", report.0);
}

#[tokio::test]
#[ignore = "measures"]
async fn bench_a_list_of_100_000() {
    let oid = "a".repeat(40);
    let output: Vec<u8> = (0..100_000).flat_map(|number| format!("1 .M N... 100644 100644 100644 {oid} {oid} {}\0", name(number)).into_bytes()).collect();
    let mut report = Report(Vec::new());
    report.check("read 100,000 rows", median(|| async { Snapshot::parse(&output).unwrap() }).await, 100);
    let snapshot = Snapshot::parse(&output).unwrap();
    let one = BTreeSet::from([name(70_000).into_bytes()]);
    let fresh = Snapshot::default();
    report.check("replace one row", median(|| async { snapshot.replacing(&snapshot.to_ask(&one), &fresh) }).await, 50);
    report.check("rows on screen", median(|| async { snapshot.rows(Section::Changes, 80_000, 60).count() }).await, 1);
    report.check("filter", median(|| async { snapshot.matching(Section::Changes, "Component-777") }).await, 50);
    assert!(report.0.is_empty(), "over their limit: {:?}", report.0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "measures"]
async fn bench_files_through_filters_and_text_converters() {
    const EACH: usize = 21;
    let mut report = Report(Vec::new());
    let repo = TestRepo::new().await;
    repo.write(".gitattributes", "*.up filter=upper\n*.big filter=lfs diff=lfs merge=lfs -text\n*.doc diff=doc\n");
    for (name, value) in [("filter.upper.clean", "tr a-z A-Z"), ("filter.lfs.process", "git-lfs filter-process"), ("filter.lfs.clean", "git-lfs clean -- %f"), ("filter.lfs.smudge", "git-lfs smudge -- %f"), ("filter.lfs.required", "true"), ("diff.doc.textconv", "sed s/^/converted:/")] {
        repo.git(&["config", name, value]).await;
    }
    for kind in ["up", "big", "doc"] {
        for number in 0..EACH {
            repo.write(&format!("{kind}/{number}.{kind}"), "first line\nsecond line\n");
        }
    }
    repo.commit_all("first").await;
    for kind in ["up", "big", "doc"] {
        for number in 0..EACH {
            repo.write(&format!("{kind}/{number}.{kind}"), "first line\nsecond line changed\n");
        }
    }
    let checkout = Checkout::open(repo.program(), repo.dir()).await.unwrap();
    checkout.refresh().await.unwrap();
    let diffs = Diffs::new(checkout.clone());
    let snapshot = checkout.snapshot();
    for (kind, what) in [("up", "a file through a clean filter"), ("big", "a file through a filter process (LFS)"), ("doc", "a file through textconv")] {
        let mut times = Vec::new();
        for entry in snapshot.rows(Section::Changes, 0, usize::MAX).filter(|entry| entry.path.ends_with(kind.as_bytes())) {
            let start = Instant::now();
            diffs.compare(&comparison(&entry, Section::Changes), Whitespace::Show).await.unwrap();
            times.push(start.elapsed());
        }
        println!("     first {what}: {:.1?}", times[0]);
        let mut rest = times[1..].to_vec();
        rest.sort();
        report.check(what, rest[rest.len() / 2], 50);
    }
    assert!(report.0.is_empty(), "over the limit: {:?}", report.0);
}
