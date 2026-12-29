//! Undo and Redo: steps that changed the repository, saved per checkout, and changes to what's checked, kept while
//! Fran runs like the checks themselves. Each takes whichever came last. Taking one puts its opposite on the other
//! side, and anything new clears Redo.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use git_engine::selection::Selection;
use git_engine::undo::{Step, Undone};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::commands::noting_submodules;
use super::manager::GitManager;
use crate::error::{AppError, AppResult};

const MOST_STEPS: usize = 200;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    order: u64,
    /// Milliseconds since 1970.
    at: u64,
    /// What the step was when it was first done, also once it's an opposite on the Redo side.
    label: String,
    step: Step,
}

struct Checks {
    order: u64,
    label: String,
    before: Selection,
}

pub enum Last {
    Step(Step),
    Checks(Selection),
}

/// One side, Undo or Redo.
#[derive(Default)]
struct Side {
    steps: Vec<Kept>,
    checks: Vec<Checks>,
}

impl Side {
    fn last_is_step(&self) -> Option<bool> {
        match (self.steps.last(), self.checks.last()) {
            (Some(step), Some(checks)) => Some(step.order > checks.order),
            (Some(_), None) => Some(true),
            (None, Some(_)) => Some(false),
            (None, None) => None,
        }
    }

    fn label(&self) -> Option<String> {
        match self.last_is_step()? {
            true => self.steps.last().map(|kept| kept.label.clone()),
            false => self.checks.last().map(|checks| checks.label.clone()),
        }
    }

    fn take(&mut self) -> Option<(u64, String, Last)> {
        if self.last_is_step()? {
            let kept = self.steps.pop()?;
            Some((kept.order, kept.label, Last::Step(kept.step)))
        } else {
            let checks = self.checks.pop()?;
            Some((checks.order, checks.label, Last::Checks(checks.before)))
        }
    }

    /// Keeps the order, so one put back after a failure is where it was.
    fn put(&mut self, order: u64, label: String, last: Last) {
        match last {
            Last::Step(step) => {
                let place = self.steps.iter().position(|kept| kept.order > order).unwrap_or(self.steps.len());
                self.steps.insert(place, Kept { order, at: now(), label, step });
                if self.steps.len() > MOST_STEPS {
                    self.steps.remove(0);
                }
            }
            Last::Checks(before) => {
                let place = self.checks.iter().position(|checks| checks.order > order).unwrap_or(self.checks.len());
                self.checks.insert(place, Checks { order, label, before });
                if self.checks.len() > MOST_STEPS {
                    self.checks.remove(0);
                }
            }
        }
    }

    fn clear(&mut self) {
        self.steps.clear();
        self.checks.clear();
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct JournalFile {
    steps: Vec<Kept>,
    redo: Vec<Kept>,
}

pub struct Journal {
    file: PathBuf,
    undo: Side,
    redo: Side,
    next: u64,
}

impl Journal {
    pub fn load(file: PathBuf) -> Self {
        let saved: JournalFile = std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let next = saved.steps.iter().chain(&saved.redo).map(|kept| kept.order + 1).max().unwrap_or(0);
        Self { file, undo: Side { steps: saved.steps, checks: Vec::new() }, redo: Side { steps: saved.redo, checks: Vec::new() }, next }
    }

    fn save(&self) {
        #[derive(Serialize)]
        struct Saving<'a> {
            steps: &'a [Kept],
            redo: &'a [Kept],
        }
        if let Ok(bytes) = serde_json::to_vec(&Saving { steps: &self.undo.steps, redo: &self.redo.steps }) {
            let _ = crate::json_store::write_atomic(&self.file, &bytes);
        }
    }

    fn order(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    fn side(&mut self, redo: bool) -> &mut Side {
        if redo { &mut self.redo } else { &mut self.undo }
    }

    pub fn push(&mut self, step: Step) {
        let order = self.order();
        self.undo.put(order, step.label(), Last::Step(step));
        self.redo.clear();
        self.save();
    }

    pub fn push_checks(&mut self, label: String, before: Selection) {
        let order = self.order();
        self.undo.put(order, label, Last::Checks(before));
        let saved_redo = !self.redo.steps.is_empty();
        self.redo.clear();
        if saved_redo {
            self.save();
        }
    }

    /// What Undo or Redo would take, for its label.
    pub fn label(&self, redo: bool) -> Option<String> {
        if redo { self.redo.label() } else { self.undo.label() }
    }

    pub fn last_undo_step(&self) -> Option<&Step> {
        self.undo.last_is_step()?.then(|| self.undo.steps.last().map(|kept| &kept.step)).flatten()
    }

    /// Takes the last entry off one side. One that fails goes back with `put_back`, one that's done hands its opposite
    /// to `taken`.
    pub fn take(&mut self, redo: bool) -> Option<(u64, String, Last)> {
        let taken = self.side(redo).take();
        self.save();
        taken
    }

    pub fn put_back(&mut self, redo: bool, order: u64, label: String, last: Last) {
        self.side(redo).put(order, label, last);
        self.save();
    }

    /// Puts the opposite of what was taken on the other side. Without one, the other side's older entries no longer
    /// start from where the repository is, so they go.
    pub fn taken(&mut self, redo: bool, label: String, back: Option<Last>) {
        match back {
            Some(back) => {
                let order = self.order();
                self.side(!redo).put(order, label, back);
            }
            None => self.side(!redo).clear(),
        }
        self.save();
    }
}

fn damaged() -> AppError {
    AppError::general("The list of things to undo is damaged")
}

/// A line to confirm first, when undoing doesn't take everything back.
#[tauri::command]
pub async fn git_undo_warning(manager: State<'_, Arc<GitManager>>, checkout: String) -> AppResult<Option<String>> {
    let repo = manager.get(&checkout)?;
    let step = repo.journal.lock().map_err(|_| damaged())?.last_undo_step().cloned();
    Ok(match step {
        Some(step) => repo.checkout().undo_warning(&step).await,
        None => None,
    })
}

/// False for commits and discards. Undoing those can put a submodule on another commit on purpose.
fn checks_out_a_commit(step: &Step) -> bool {
    matches!(step, Step::Switch { .. } | Step::Pull { .. } | Step::Moved { files: true, .. })
}

/// Takes the last change back, or with `redo` the last one taken back.
#[tauri::command]
pub async fn git_undo(manager: State<'_, Arc<GitManager>>, checkout: String, redo: bool) -> AppResult<Undone> {
    let repo = manager.get(&checkout)?;
    let taken = repo.journal.lock().map_err(|_| damaged())?.take(redo);
    let result = match taken {
        None => Err(AppError::general(if redo { "There's nothing to redo" } else { "There's nothing to undo" })),
        Some((_, label, Last::Checks(before))) => {
            let (_, snapshot) = repo.snapshot();
            let current = {
                let mut selection = repo.selection.lock().map_err(|_| AppError::general("The list of checked files is damaged"))?;
                let current = std::mem::replace(&mut *selection, before);
                selection.keep_only(&snapshot);
                current
            };
            repo.journal.lock().map_err(|_| damaged())?.taken(redo, label, Some(Last::Checks(current)));
            Ok(Undone::default())
        }
        Some((order, label, Last::Step(step))) => {
            let undoing = repo.checkout().undo(step.clone(), repo.discarded.clone());
            let undone = match checks_out_a_commit(&step) {
                true => noting_submodules(&repo, undoing).await,
                false => undoing.await,
            };

            match undone {
                Ok((undone, back)) => {
                    repo.journal.lock().map_err(|_| damaged())?.taken(redo, label, back.map(Last::Step));
                    Ok(undone)
                }
                Err(error) => {
                    repo.journal.lock().map_err(|_| damaged())?.put_back(redo, order, label, Last::Step(step));
                    Err(error.into())
                }
            }
        }
    };
    repo.undo_changed();
    result
}
