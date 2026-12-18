//! Workflow runs in words no forge owns: GitHub Actions runs, pipelines elsewhere.

use serde::{Deserialize, Serialize};
use yaml_rust2::{Yaml, YamlLoader};

use super::ForgeUser;
use super::changes::CheckStatus;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub id: u64,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    Running,
    Failed,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunFilter {
    #[serde(default)]
    pub workflow: Option<u64>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub state: Option<RunState>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRun {
    pub id: u64,
    pub number: u64,
    pub attempt: u32,
    pub title: String,
    pub workflow_id: u64,
    pub workflow: String,
    /// The workflow's file, like `.github/workflows/ci.yml`.
    pub path: String,
    pub event: String,
    pub branch: Option<String>,
    pub commit: String,
    pub actor: Option<ForgeUser>,
    pub status: CheckStatus,
    pub created_at: Option<i64>,
    pub started_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub web_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunPage {
    pub runs: Vec<WorkflowRun>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStep {
    pub number: u32,
    pub name: String,
    pub status: CheckStatus,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunJob {
    pub id: u64,
    pub name: String,
    pub status: CheckStatus,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// The labels it asked a runner for, like `windows-latest`.
    pub runner: Option<String>,
    pub web_url: String,
    pub steps: Vec<RunStep>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub expired: bool,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDetail {
    pub run: WorkflowRun,
    pub jobs: Vec<RunJob>,
    pub artifacts: Vec<Artifact>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    Plain,
    /// Opens a fold, up to the next `EndGroup`.
    Group,
    EndGroup,
    Error,
    Warning,
    Notice,
    Command,
    Debug,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub text: String,
    pub kind: LineKind,
    pub at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepLog {
    pub lines: Vec<LogLine>,
    /// The start was left out, since the log is too long.
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InputKind {
    Text,
    Boolean,
    Choice,
    Number,
    Environment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowInput {
    pub name: String,
    pub description: Option<String>,
    pub required: bool,
    pub default: Option<String>,
    pub kind: InputKind,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowJob {
    pub id: String,
    /// As written, `${{ matrix.os }}` and all.
    pub name: Option<String>,
    pub needs: Vec<String>,
    pub matrix: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowFile {
    /// Whether it can be started by hand.
    pub dispatch: bool,
    pub inputs: Vec<WorkflowInput>,
    pub jobs: Vec<WorkflowJob>,
}

fn scalar(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(text) | Yaml::Real(text) => Some(text.clone()),
        Yaml::Integer(number) => Some(number.to_string()),
        Yaml::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn names(value: &Yaml) -> Vec<String> {
    match value {
        Yaml::Array(items) => items.iter().filter_map(scalar).collect(),
        other => scalar(other).into_iter().collect(),
    }
}

/// What Fran needs of a workflow file. A file that doesn't parse gives an empty one.
pub fn read_workflow(text: &str) -> WorkflowFile {
    let Some(doc) = YamlLoader::load_from_str(text).ok().and_then(|docs| docs.into_iter().next()) else { return WorkflowFile::default() };
    let on = &doc["on"];
    let dispatch = match on {
        Yaml::String(event) => event == "workflow_dispatch",
        Yaml::Array(events) => events.iter().any(|event| event.as_str() == Some("workflow_dispatch")),
        Yaml::Hash(events) => events.contains_key(&Yaml::String("workflow_dispatch".into())),
        _ => false,
    };
    let inputs = on["workflow_dispatch"]["inputs"]
        .as_hash()
        .into_iter()
        .flatten()
        .filter_map(|(name, input)| {
            let kind = match input["type"].as_str() {
                Some("boolean") => InputKind::Boolean,
                Some("choice") => InputKind::Choice,
                Some("number") => InputKind::Number,
                Some("environment") => InputKind::Environment,
                _ => InputKind::Text,
            };
            Some(WorkflowInput {
                name: scalar(name)?,
                description: input["description"].as_str().map(str::to_string),
                required: input["required"].as_bool().unwrap_or(false),
                default: scalar(&input["default"]),
                kind,
                options: names(&input["options"]),
            })
        })
        .collect();
    let jobs = doc["jobs"]
        .as_hash()
        .into_iter()
        .flatten()
        .filter_map(|(id, job)| {
            Some(WorkflowJob {
                id: scalar(id)?,
                name: job["name"].as_str().map(str::to_string),
                needs: names(&job["needs"]),
                matrix: !job["strategy"]["matrix"].is_badvalue(),
            })
        })
        .collect();
    WorkflowFile { dispatch, inputs, jobs }
}

pub(super) fn without_colors(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for code in chars.by_ref() {
                if code.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(character);
    }
    out
}

const MARKS: [(&str, LineKind); 8] = [
    ("##[group]", LineKind::Group),
    ("##[endgroup]", LineKind::EndGroup),
    ("##[error]", LineKind::Error),
    ("##[warning]", LineKind::Warning),
    ("##[notice]", LineKind::Notice),
    ("##[command]", LineKind::Command),
    ("[command]", LineKind::Command),
    ("##[debug]", LineKind::Debug),
];

fn is_stamp(text: &str) -> bool {
    text.len() >= 20 && text.ends_with('Z') && text.as_bytes().get(4) == Some(&b'-') && text.contains('T')
}

/// The time GitHub puts in front of each log line, and the rest.
pub(super) fn split_stamp(line: &str) -> (Option<&str>, &str) {
    let line = line.trim_start_matches('\u{feff}');
    match line.split_once(' ') {
        Some((stamp, rest)) if is_stamp(stamp) => (Some(stamp), rest),
        None if is_stamp(line) => (Some(line), ""),
        _ => (None, line),
    }
}

/// An Actions log in lines: the time on each kept apart, color codes gone, and its `##[...]` marks read.
pub fn log_lines(raw: &str) -> Vec<LogLine> {
    raw.lines()
        .map(|line| {
            let (stamp, rest) = split_stamp(line);
            let at = stamp.and_then(super::github::iso_millis);
            let rest = without_colors(rest);
            let (kind, text) = MARKS.iter().find_map(|(mark, kind)| rest.strip_prefix(mark).map(|text| (*kind, text.to_string()))).unwrap_or((LineKind::Plain, rest));
            LogLine { text, kind, at }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = r#"
name: Release
on:
  push:
    tags: ["v*"]
  workflow_dispatch:
    inputs:
      version:
        description: The version to publish
        required: true
      environment:
        type: choice
        options: [staging, production]
        default: staging
      dry_run:
        type: boolean
        default: false
      retries:
        type: number
        default: 2
jobs:
  check:
    name: Check version
    runs-on: ubuntu-latest
  build:
    name: Build (${{ matrix.os }})
    needs: check
    strategy:
      matrix:
        os: [linux, macos, windows]
  deploy:
    needs: [build]
  stable:
    name: Move stable branch
    needs: [deploy, build]
"#;

    #[test]
    fn a_workflow_file_gives_its_inputs_and_what_each_job_needs() {
        let file = read_workflow(RELEASE);
        assert!(file.dispatch);
        let input = |name: &str| file.inputs.iter().find(|input| input.name == name).unwrap().clone();
        assert!(input("version").required);
        assert_eq!(input("version").kind, InputKind::Text);
        assert_eq!(input("environment").kind, InputKind::Choice);
        assert_eq!(input("environment").options, ["staging", "production"]);
        assert_eq!(input("environment").default.as_deref(), Some("staging"));
        assert_eq!(input("dry_run").kind, InputKind::Boolean);
        assert_eq!(input("dry_run").default.as_deref(), Some("false"));
        assert_eq!(input("retries").default.as_deref(), Some("2"));
        let job = |id: &str| file.jobs.iter().find(|job| job.id == id).unwrap().clone();
        assert_eq!(job("build").name.as_deref(), Some("Build (${{ matrix.os }})"));
        assert!(job("build").matrix);
        assert_eq!(job("build").needs, ["check"]);
        assert_eq!(job("stable").needs, ["deploy", "build"]);
        assert!(!job("deploy").matrix);
    }

    #[test]
    fn a_workflow_without_dispatch_has_no_inputs() {
        let file = read_workflow("on: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n");
        assert!(!file.dispatch);
        assert!(file.inputs.is_empty());
        assert_eq!(file.jobs.len(), 1);
        assert!(read_workflow("on: workflow_dispatch\n").dispatch);
    }

    #[test]
    fn a_log_keeps_times_apart_and_reads_its_marks() {
        let raw = "\u{feff}2026-12-13T10:00:00.1234567Z ##[group]Run cargo test\n2026-12-13T10:00:01.0000000Z \u{1b}[36;1mcargo test\u{1b}[0m\n2026-12-13T10:00:02.0000000Z ##[endgroup]\n2026-12-13T10:00:03.0000000Z ##[error]Process completed with exit code 101.\n2026-12-13T10:00:04.0000000Z\n";
        let lines = log_lines(raw);
        assert_eq!(lines.iter().map(|line| line.kind).collect::<Vec<_>>(), [LineKind::Group, LineKind::Plain, LineKind::EndGroup, LineKind::Error, LineKind::Plain]);
        assert_eq!(lines[0].text, "Run cargo test");
        assert_eq!(lines[1].text, "cargo test");
        assert_eq!(lines[3].text, "Process completed with exit code 101.");
        assert_eq!(lines[4].text, "");
        assert_eq!(lines[1].at.unwrap() - lines[0].at.unwrap(), 1000);
    }
}
