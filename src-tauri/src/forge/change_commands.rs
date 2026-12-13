//! Change requests of a saved repository: lists, one change request's page, reviews, checks and the actions on them.

use std::sync::Arc;

use base64ct::{Base64, Encoding};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::accounts::AccountStore;
use super::changes::{ChangeEdit, ChangeFilter, ChangeRequest, ChangeRequestDetail, Check, CommentKind, ForgeComment, Label, MergeMethod, MergeRequest, NewChangeRequest, Rerun, ReviewDraft, ReviewThread};
use super::commands::{Forges, Target, change_target_of};
use super::notifications::{ForgeNotification, NotificationReason};
use super::{Capabilities, Forge};
use crate::error::{AppError, AppResult};
use crate::git::manager::GitManager;
use crate::git_store::{GitLocalStore, RepositoryStore, SavedReview};
use crate::vault::Vault;

const KEPT_PICTURES: usize = 300;

pub struct Opened {
    pub forge: Box<dyn Forge>,
    pub target: Target,
}

/// The forge a repository's change requests are on, signed in with its account. `place` is an `OpenRepo.place`, like
/// every `repository` the window sends here.
pub fn open(forges: &Forges, accounts: &AccountStore, repositories: &RepositoryStore, vault: &Vault, place: &str) -> AppResult<Opened> {
    let saved = forges.manager.repository_at(repositories, place)?;
    let target = accounts.read(|file| change_target_of(file, &saved))?.ok_or_else(|| AppError::general("This repository's remotes aren't on a forge Fran knows"))?;
    let account = target.account.clone().ok_or_else(|| AppError::general(format!("Sign in to {} first", target.host)))?;
    let forge = forges.forge(target.kind, &target.host, Some(&account), vault)?;
    Ok(Opened { forge, target })
}

/// What the window needs before showing the view: what the forge has. None without a forge or an account.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesInfo {
    kind: super::ForgeKind,
    capabilities: Capabilities,
    remote: String,
    owner: String,
    name: String,
    host: String,
}

#[tauri::command]
pub async fn forge_changes_info(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
) -> AppResult<Option<ChangesInfo>> {
    match open(&forges, &accounts, &repositories, &vault, &repository) {
        Ok(opened) if opened.forge.capabilities().change_requests => Ok(Some(ChangesInfo {
            kind: opened.target.kind,
            capabilities: opened.forge.capabilities(),
            remote: opened.target.remote,
            owner: opened.target.repo.owner,
            name: opened.target.repo.name,
            host: opened.target.host,
        })),
        _ => Ok(None),
    }
}

macro_rules! opened {
    ($forges:expr, $accounts:expr, $repositories:expr, $vault:expr, $repository:expr) => {
        open(&$forges, &$accounts, &$repositories, &$vault, &$repository)?
    };
}

#[tauri::command]
pub async fn forge_change_requests(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    filter: ChangeFilter,
    text: String,
) -> AppResult<Vec<ChangeRequest>> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.change_requests(&opened.target.repo, filter, text.trim()).await
}

/// The open change request of a branch whose upstream is `remote`/`branch`. None without a forge, an account or one.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_change_request_for_branch(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    remote: String,
    branch: String,
) -> AppResult<Option<ChangeRequest>> {
    let Ok(opened) = open(&forges, &accounts, &repositories, &vault, &repository) else { return Ok(None) };
    let saved = forges.manager.repository_at(&repositories, &repository)?;
    let Some(owner) = saved.remotes.iter().find(|known| known.name == remote).and_then(|known| super::repo_ref(&known.url)).map(|found| found.owner) else { return Ok(None) };
    opened.forge.change_request_for_branch(&opened.target.repo, &owner, &branch).await
}

#[tauri::command]
pub async fn forge_change_request(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
) -> AppResult<ChangeRequestDetail> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.change_request(&opened.target.repo, number).await
}

#[tauri::command]
pub async fn forge_review_threads(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
) -> AppResult<Vec<ReviewThread>> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.review_threads(&opened.target.repo, number).await
}

#[tauri::command]
pub async fn forge_checks(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    commit: String,
) -> AppResult<Vec<Check>> {
    if commit.len() < 7 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AppError::general("That isn't a commit id"));
    }
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.checks(&opened.target.repo, &commit).await
}

#[tauri::command]
pub async fn forge_check_log(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    job: u64,
) -> AppResult<String> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.check_log(&opened.target.repo, job).await
}

#[tauri::command]
pub async fn forge_rerun(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    rerun: Rerun,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.rerun(&opened.target.repo, rerun).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeDraft {
    title: String,
    #[serde(default)]
    body: String,
    base: String,
    /// The branch's upstream, which the head is named from.
    remote: String,
    branch: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    reviewers: Vec<String>,
    #[serde(default)]
    labels: Vec<String>,
}

/// Makes the change request, then asks the reviewers and sets the labels. A head in a fork is named `owner:branch`.
#[tauri::command]
pub async fn forge_create_change_request(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    draft: ChangeDraft,
) -> AppResult<ChangeRequest> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    let saved = forges.manager.repository_at(&repositories, &repository)?;
    let owner = saved
        .remotes
        .iter()
        .find(|known| known.name == draft.remote)
        .and_then(|known| super::repo_ref(&known.url))
        .map(|found| found.owner)
        .ok_or_else(|| AppError::general(format!("The branch follows {}, which isn't on {}", draft.remote, opened.target.host)))?;
    let head = if owner.eq_ignore_ascii_case(&opened.target.repo.owner) { draft.branch.clone() } else { format!("{owner}:{}", draft.branch) };
    let new = NewChangeRequest { title: draft.title, body: draft.body, head, base: draft.base, draft: draft.draft };
    let made = opened.forge.create_change_request(&opened.target.repo, &new).await?;
    // The change request is made either way, so what fails here is said without undoing it.
    if !draft.reviewers.is_empty() {
        opened.forge.request_reviewers(&opened.target.repo, made.number, &draft.reviewers, &[]).await.map_err(|error| AppError::general(format!("#{} is made, but asking for reviews failed: {}", made.number, error.message)))?;
    }
    if !draft.labels.is_empty() {
        opened.forge.set_labels(&opened.target.repo, made.number, &draft.labels).await.map_err(|error| AppError::general(format!("#{} is made, but setting its labels failed: {}", made.number, error.message)))?;
    }
    Ok(made)
}

#[tauri::command]
pub async fn forge_edit_change_request(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    edit: ChangeEdit,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.edit_change_request(&opened.target.repo, number, &edit).await
}

#[tauri::command]
pub async fn forge_set_draft(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    id: String,
    draft: bool,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.set_draft(&id, draft).await
}

/// With `delete_branch`, the head branch is deleted on the forge after merging, when it's in the same repository.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_merge(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    merge: MergeRequest,
    delete_branch: Option<String>,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.merge(&opened.target.repo, number, &merge).await?;
    if let Some(branch) = delete_branch {
        opened.forge.delete_branch(&opened.target.repo, &branch).await.map_err(|error| AppError::general(format!("#{number} is merged, but deleting {branch} failed: {}", error.message)))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn forge_set_auto_merge(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    id: String,
    method: Option<MergeMethod>,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.set_auto_merge(&id, method).await
}

#[tauri::command]
pub async fn forge_update_branch(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    head: String,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.update_branch(&opened.target.repo, number, &head).await
}

#[tauri::command]
pub async fn forge_labels(forges: State<'_, Arc<Forges>>, accounts: State<'_, Arc<AccountStore>>, repositories: State<'_, Arc<RepositoryStore>>, vault: State<'_, Arc<Vault>>, repository: String) -> AppResult<Vec<Label>> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.labels(&opened.target.repo).await
}

#[tauri::command]
pub async fn forge_set_labels(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    labels: Vec<String>,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.set_labels(&opened.target.repo, number, &labels).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_request_reviewers(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    add: Vec<String>,
    remove: Vec<String>,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.request_reviewers(&opened.target.repo, number, &add, &remove).await
}

fn written(body: &str) -> AppResult<&str> {
    let body = body.trim();
    if body.is_empty() {
        return Err(AppError::general("Write something first"));
    }
    Ok(body)
}

#[tauri::command]
pub async fn forge_comment(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    body: String,
) -> AppResult<ForgeComment> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.comment(&opened.target.repo, number, written(&body)?).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_reply(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    to: u64,
    body: String,
) -> AppResult<ForgeComment> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.reply(&opened.target.repo, number, to, written(&body)?).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_edit_comment(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    kind: CommentKind,
    id: u64,
    body: String,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.edit_comment(&opened.target.repo, kind, id, written(&body)?).await
}

#[tauri::command]
pub async fn forge_delete_comment(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    kind: CommentKind,
    id: u64,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.delete_comment(&opened.target.repo, kind, id).await
}

#[tauri::command]
pub async fn forge_resolve_thread(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    id: String,
    resolved: bool,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.resolve_thread(&id, resolved).await
}

fn draft_key(repository: &str, number: u64) -> String {
    format!("{repository}#{number}")
}

/// Sends the review and forgets what was kept of it here.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_submit_review(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    local: State<'_, Arc<GitLocalStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    number: u64,
    review: ReviewDraft,
) -> AppResult<()> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    opened.forge.submit_review(&opened.target.repo, number, &review).await?;
    let key = draft_key(&repository, number);
    local.update(move |file| {
        file.review_drafts.remove(&key);
        Ok(())
    })
}

#[tauri::command]
pub async fn forge_review_draft(local: State<'_, Arc<GitLocalStore>>, repository: String, number: u64) -> AppResult<SavedReview> {
    let key = draft_key(&repository, number);
    Ok(local.read(|file| file.review_drafts.get(&key).cloned())?.unwrap_or_default())
}

/// An empty one is forgotten.
#[tauri::command]
pub async fn forge_save_review_draft(local: State<'_, Arc<GitLocalStore>>, repository: String, number: u64, draft: SavedReview) -> AppResult<()> {
    let key = draft_key(&repository, number);
    local.update(move |file| {
        if draft.body.trim().is_empty() && draft.comments.is_empty() {
            file.review_drafts.remove(&key);
        } else {
            file.review_drafts.insert(key, draft);
        }
        Ok(())
    })
}

/// A picture a description or comment shows, as a data address. None when the forge doesn't serve it or it isn't a
/// picture, so the window shows the address as a link instead.
#[tauri::command]
pub async fn forge_picture(
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    url: String,
) -> AppResult<Option<String>> {
    if let Some(known) = forges.pictures.lock().ok().and_then(|kept| kept.get(&url).cloned()) {
        return Ok(known);
    }
    let opened = opened!(forges, accounts, repositories, vault, repository);
    let found = opened.forge.picture(&url).await?.map(|(kind, bytes)| format!("data:{kind};base64,{}", Base64::encode_string(&bytes)));
    if let Ok(mut kept) = forges.pictures.lock() {
        if kept.len() >= KEPT_PICTURES {
            kept.clear();
        }
        kept.insert(url, found.clone());
    }
    Ok(found)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationView {
    #[serde(flatten)]
    item: ForgeNotification,
    account: String,
    /// The saved repository it's about, when there is one.
    repository: Option<String>,
}

/// New notifications of every signed-in account whose forge allows asking again. With the window not in front, the
/// ones whose reason is in `show` pop up from the OS too.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_notifications(
    app: tauri::AppHandle,
    forges: State<'_, Arc<Forges>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    show: Vec<NotificationReason>,
    focused: bool,
) -> AppResult<Vec<NotificationView>> {
    use tauri_plugin_notification::NotificationExt;
    let file = accounts.read(Clone::clone)?;
    let saved = repositories.read(|list| list.repositories.clone())?;
    let mut fresh = Vec::new();
    for account in &file.accounts {
        if !forges.poller.due(&account.id) {
            continue;
        }
        // Signed out here: the token is on another computer, or was turned down.
        let Ok(forge) = forges.forge(account.kind, &account.host, Some(account), &vault) else { continue };
        let page = match forge.notifications(forges.poller.since(&account.id).as_deref()).await {
            Ok(page) => page,
            Err(_) => {
                forges.poller.failed(&account.id);
                continue;
            }
        };
        for item in forges.poller.take_new(&account.id, page) {
            let repository = saved
                .iter()
                .find(|repository| change_target_of(&file, repository).is_some_and(|target| target.host == account.host && target.repo.owner.eq_ignore_ascii_case(&item.repo.owner) && target.repo.name.eq_ignore_ascii_case(&item.repo.name)))
                .map(|repository| repository.id.clone());
            if !focused && show.contains(&item.reason) {
                let title = format!("{}/{}{}", item.repo.owner, item.repo.name, item.number.map(|number| format!(" #{number}")).unwrap_or_default());
                let _ = app.notification().builder().title(title).body(&item.title).show();
            }
            fresh.push(NotificationView { item, account: account.id.clone(), repository });
        }
    }
    Ok(fresh)
}

/// The description a new change request starts with, from the repository's template on disk.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn forge_change_template(
    forges: State<'_, Arc<Forges>>,
    manager: State<'_, Arc<GitManager>>,
    accounts: State<'_, Arc<AccountStore>>,
    repositories: State<'_, Arc<RepositoryStore>>,
    vault: State<'_, Arc<Vault>>,
    repository: String,
    checkout: String,
) -> AppResult<Option<String>> {
    let opened = opened!(forges, accounts, repositories, vault, repository);
    let root = manager.get(&checkout)?.checkout().root().to_path_buf();
    for path in opened.forge.template_paths() {
        let file = root.join(path);
        // A link could point outside the repository.
        if std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file())
            && let Ok(text) = std::fs::read_to_string(&file)
        {
            return Ok(Some(text));
        }
    }
    Ok(None)
}
