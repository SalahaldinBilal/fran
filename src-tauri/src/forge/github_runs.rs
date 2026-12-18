//! GitHub Actions: workflows, their runs, jobs, logs and artifacts, all through REST.

use std::collections::HashMap;
use std::path::Path;

use base64ct::{Base64, Encoding};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::RepoRef;
use super::github::{GitHub, segment, text, user_of};
use super::github_changes::{LOG_LIMIT, check_status, time};
use super::runs::{Artifact, RunDetail, RunFilter, RunJob, RunPage, RunState, RunStep, StepLog, Workflow, WorkflowFile, WorkflowRun, log_lines, read_workflow};
use crate::error::{AppError, AppResult};

const RUNS_PER_PAGE: u32 = 30;

fn list<'a>(value: &'a Value, field: &str) -> impl Iterator<Item = &'a Value> {
    value.get(field).and_then(Value::as_array).into_iter().flatten()
}

fn status_of(value: &Value) -> super::changes::CheckStatus {
    check_status(&text(value, "status").unwrap_or_default(), text(value, "conclusion").as_deref())
}

fn run_of(value: &Value) -> Option<WorkflowRun> {
    Some(WorkflowRun {
        id: value.get("id")?.as_u64()?,
        number: value.get("run_number").and_then(Value::as_u64).unwrap_or_default(),
        attempt: value.get("run_attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
        title: text(value, "display_title").or_else(|| text(value, "name")).unwrap_or_default(),
        workflow_id: value.get("workflow_id").and_then(Value::as_u64).unwrap_or_default(),
        workflow: text(value, "name").unwrap_or_default(),
        path: text(value, "path").map(|path| path.split('@').next().unwrap_or_default().to_string()).unwrap_or_default(),
        event: text(value, "event").unwrap_or_default(),
        branch: text(value, "head_branch"),
        commit: text(value, "head_sha").unwrap_or_default(),
        actor: value.get("triggering_actor").or_else(|| value.get("actor")).and_then(user_of),
        status: status_of(value),
        created_at: time(value, "created_at"),
        started_at: time(value, "run_started_at"),
        updated_at: time(value, "updated_at"),
        web_url: text(value, "html_url").unwrap_or_default(),
    })
}

fn job_of(value: &Value) -> Option<RunJob> {
    let labels: Vec<&str> = list(value, "labels").filter_map(Value::as_str).collect();
    Some(RunJob {
        id: value.get("id")?.as_u64()?,
        name: text(value, "name").unwrap_or_default(),
        status: status_of(value),
        started_at: time(value, "started_at"),
        finished_at: time(value, "completed_at"),
        runner: (!labels.is_empty()).then(|| labels.join(", ")),
        web_url: text(value, "html_url").unwrap_or_default(),
        steps: list(value, "steps")
            .filter_map(|step| {
                Some(RunStep {
                    number: step.get("number")?.as_u64()? as u32,
                    name: text(step, "name").unwrap_or_default(),
                    status: status_of(step),
                    started_at: time(step, "started_at"),
                    finished_at: time(step, "completed_at"),
                })
            })
            .collect(),
    })
}

fn artifact_of(value: &Value) -> Option<Artifact> {
    Some(Artifact {
        id: value.get("id")?.as_u64()?,
        name: text(value, "name").unwrap_or_default(),
        size: value.get("size_in_bytes").and_then(Value::as_u64).unwrap_or_default(),
        expired: value.get("expired").and_then(Value::as_bool).unwrap_or(false),
        expires_at: time(value, "expires_at"),
    })
}

fn query(filter: &RunFilter, page: u32) -> String {
    let mut url = reqwest::Url::parse("http://x/").expect("a fixed address");
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("per_page", &RUNS_PER_PAGE.to_string()).append_pair("page", &page.max(1).to_string());
        if let Some(branch) = filter.branch.as_deref().filter(|branch| !branch.is_empty()) {
            pairs.append_pair("branch", branch);
        }
        if let Some(event) = filter.event.as_deref().filter(|event| !event.is_empty()) {
            pairs.append_pair("event", event);
        }
        if let Some(state) = filter.state {
            pairs.append_pair("status", if state == RunState::Running { "in_progress" } else { "failure" });
        }
    }
    url.query().unwrap_or_default().to_string()
}

impl GitHub {
    pub(super) async fn list_workflows(&self, repo: &RepoRef) -> AppResult<Vec<Workflow>> {
        let found = self.get(&format!("{}/actions/workflows?per_page=100", Self::repo_path(repo))).await?;
        Ok(list(&found, "workflows")
            .filter(|workflow| text(workflow, "state").as_deref() == Some("active"))
            .filter_map(|workflow| Some(Workflow { id: workflow.get("id")?.as_u64()?, name: text(workflow, "name")?, path: text(workflow, "path").unwrap_or_default() }))
            .collect())
    }

    pub(super) async fn list_runs(&self, repo: &RepoRef, filter: &RunFilter, page: u32) -> AppResult<RunPage> {
        let base = Self::repo_path(repo);
        let path = match filter.workflow {
            Some(workflow) => format!("{base}/actions/workflows/{workflow}/runs?{}", query(filter, page)),
            None => format!("{base}/actions/runs?{}", query(filter, page)),
        };
        let found = self.get(&path).await?;
        Ok(RunPage { runs: list(&found, "workflow_runs").filter_map(run_of).collect(), total: found.get("total_count").and_then(Value::as_u64).unwrap_or_default() })
    }

    pub(super) async fn run_detail(&self, repo: &RepoRef, id: u64) -> AppResult<RunDetail> {
        let base = format!("{}/actions/runs/{id}", Self::repo_path(repo));
        let run = run_of(&self.get(&base).await?).ok_or_else(|| AppError::general("GitHub's answer for this run couldn't be read"))?;
        let jobs = self.get(&format!("{base}/jobs?filter=latest&per_page=100")).await?;
        let artifacts = self.get(&format!("{base}/artifacts?per_page=100")).await.unwrap_or(Value::Null);
        Ok(RunDetail { run, jobs: list(&jobs, "jobs").filter_map(job_of).collect(), artifacts: list(&artifacts, "artifacts").filter_map(artifact_of).collect() })
    }

    pub(super) async fn read_step_log(&self, repo: &RepoRef, job: u64, step: u32) -> AppResult<StepLog> {
        let url = self.api(&format!("{}/actions/jobs/{job}/steps/{step}/logs", Self::repo_path(repo)));
        let (raw, cut) = self.client.text(&url, LOG_LIMIT).await.map_err(|failure| self.failed(failure))?;
        Ok(StepLog { lines: log_lines(&raw), cut })
    }

    pub(super) async fn run_action(&self, repo: &RepoRef, id: u64, action: &str) -> AppResult<()> {
        self.call(Method::POST, &format!("{}/actions/runs/{id}/{action}", Self::repo_path(repo)), Some(&json!({}))).await.map(|_| ())
    }

    pub(super) async fn read_workflow_file(&self, repo: &RepoRef, path: &str, reference: &str) -> AppResult<WorkflowFile> {
        let encoded = path.split('/').map(segment).collect::<Vec<_>>().join("/");
        let found = self.get(&format!("{}/contents/{encoded}?ref={}", Self::repo_path(repo), segment(reference))).await?;
        let packed: String = text(&found, "content").unwrap_or_default().chars().filter(|character| !character.is_whitespace()).collect();
        let bytes = Base64::decode_vec(&packed).map_err(|_| AppError::general("GitHub's copy of the workflow file couldn't be read"))?;
        Ok(read_workflow(&String::from_utf8_lossy(&bytes)))
    }

    pub(super) async fn dispatch(&self, repo: &RepoRef, workflow: u64, reference: &str, inputs: &HashMap<String, String>) -> AppResult<()> {
        let path = format!("{}/actions/workflows/{workflow}/dispatches", Self::repo_path(repo));
        self.call(Method::POST, &path, Some(&json!({ "ref": reference, "inputs": inputs }))).await.map(|_| ())
    }

    /// Writes the artifact's zip to `to` as it comes, and removes what was written when it fails.
    pub(super) async fn download_artifact(&self, repo: &RepoRef, id: u64, to: &Path) -> AppResult<()> {
        let url = self.api(&format!("{}/actions/artifacts/{id}/zip", Self::repo_path(repo)));
        let mut response = self.client.stream(&url).await.map_err(|failure| self.failed(failure))?;
        let mut file = tokio::fs::File::create(to).await.map_err(|error| AppError::general(format!("Couldn't write {}: {error}", to.display())))?;
        let written: AppResult<()> = async {
            while let Some(chunk) = response.chunk().await.map_err(|error| AppError::general(format!("The download stopped: {}", error.without_url())))? {
                file.write_all(&chunk).await.map_err(|error| AppError::general(format!("Couldn't write {}: {error}", to.display())))?;
            }
            file.flush().await.map_err(|error| AppError::general(format!("Couldn't write {}: {error}", to.display())))
        }
        .await;
        if written.is_err() {
            drop(file);
            let _ = tokio::fs::remove_file(to).await;
        }
        written
    }
}
