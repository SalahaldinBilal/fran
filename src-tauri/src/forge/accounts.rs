//! Sign-ins on forges, who commits are made as and which keys sign them, in `git_accounts.json`, which syncs. Tokens
//! are in the vault.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::github::{self, Endpoints, Grant};
use super::{ForgeKind, host_of};
use crate::connections::SecretOwner;
use crate::error::{AppError, AppResult, ErrorDetail};
use crate::git_store::Repository;
use crate::json_store::JsonStore;
use crate::vault::Vault;

const FILE_VERSION: u32 = 1;
pub const TOKEN_SLOT: &str = "token";
pub const REFRESH_SLOT: &str = "refresh";
const REFRESH_AHEAD_SECS: i64 = 15 * 60;
const REFRESH_CHECK: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TokenKind {
    /// From signing in through the browser.
    Device,
    /// A personal access token typed in.
    Pasted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeAccount {
    pub id: String,
    pub kind: ForgeKind,
    /// Lower case, without a port.
    pub host: String,
    pub login: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub token_kind: TokenKind,
    /// Unix seconds, for a token GitHub said expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expires_at: Option<i64>,
    /// What its commits are made with, from the forge when it signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// A saved SSH key that signs its commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
}

impl ForgeAccount {
    pub fn author_name(&self) -> String {
        self.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(|| self.login.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyUse {
    /// Signs where the account has no key, or there's no account.
    #[default]
    Backup,
    /// Signs instead of the account's key.
    Override,
}

/// A saved SSH key that signs commits apart from the accounts' own keys.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SigningRule {
    pub id: String,
    pub key: String,
    #[serde(rename = "use")]
    pub use_as: KeyUse,
    /// Repository groups it's for. None for every repository.
    pub groups: Vec<String>,
}

/// An author profile from before accounts carried the author. Only its key is kept.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OldProfile {
    pub id: String,
    pub hosts: Vec<String>,
    pub groups: Vec<String>,
    pub signing_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountsFile {
    pub version: u32,
    pub accounts: Vec<ForgeAccount>,
    pub signing_keys: Vec<SigningRule>,
    #[serde(skip_serializing)]
    pub profiles: Vec<OldProfile>,
}

impl Default for AccountsFile {
    fn default() -> Self {
        Self { version: FILE_VERSION, accounts: Vec::new(), signing_keys: Vec::new(), profiles: Vec::new() }
    }
}

impl AccountsFile {
    pub fn account(&self, id: &str) -> Option<&ForgeAccount> {
        self.accounts.iter().find(|account| account.id == id)
    }

    /// The account the repository's commits are made as: its picked one, else the first for a host of its remotes.
    pub fn account_of(&self, repository: &Repository) -> Option<&ForgeAccount> {
        repository.remotes.iter().filter_map(|remote| host_of(&remote.url)).find_map(|host| super::account_for(self, &host, repository.account.as_deref()))
    }

    /// An override, else the account's own key, else a backup. Of each, one naming the repository's group comes before
    /// one for every repository.
    pub fn signing_key_for(&self, repository: &Repository, account: Option<&ForgeAccount>) -> Option<String> {
        let rule = |use_as: KeyUse| {
            let fitting = || self.signing_keys.iter().filter(move |rule| rule.use_as == use_as);
            let in_group = repository.group.as_ref().and_then(|group| fitting().find(|rule| rule.groups.contains(group)));
            in_group.or_else(|| fitting().find(|rule| rule.groups.is_empty())).map(|rule| rule.key.clone())
        };
        rule(KeyUse::Override).or_else(|| account.and_then(|account| account.signing_key.clone())).or_else(|| rule(KeyUse::Backup))
    }

    /// Moves the keys of old author profiles: to the account on one of its hosts when it named no group and that account
    /// has no key yet, else to a key of its own, an override for its groups or a backup.
    pub fn take_old_profiles(&mut self) {
        for profile in std::mem::take(&mut self.profiles) {
            let Some(key) = profile.signing_key.filter(|key| !key.is_empty()) else { continue };
            let hosts: Vec<String> = profile.hosts.iter().map(|host| host.to_lowercase()).collect();
            let account = profile.groups.is_empty().then(|| self.accounts.iter_mut().find(|account| hosts.contains(&account.host) && account.signing_key.is_none())).flatten();
            match account {
                Some(account) => account.signing_key = Some(key),
                None => {
                    let use_as = if profile.groups.is_empty() { KeyUse::Backup } else { KeyUse::Override };
                    self.signing_keys.push(SigningRule { id: profile.id, key, use_as, groups: profile.groups });
                }
            }
        }
    }
}

pub type AccountStore = JsonStore<AccountsFile>;

static STORE: OnceLock<Arc<AccountStore>> = OnceLock::new();
static VAULT: OnceLock<Arc<Vault>> = OnceLock::new();
static REFRESHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Refresh tokens GitHub turned down, so they aren't sent again every minute.
static REFUSED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Installed once at start, so the passwords page can name the account a token belongs to and tokens can be refreshed.
pub fn install(store: Arc<AccountStore>, vault: Arc<Vault>) {
    if store.read(|file| !file.profiles.is_empty()).unwrap_or(false) {
        let _ = store.update(|file| {
            file.take_old_profiles();
            Ok(())
        });
    }
    let _ = STORE.set(store);
    let _ = VAULT.set(vault);
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or_default()
}

/// Puts a sign-in's tokens in the vault and gives when its token expires.
pub fn save_grant(vault: &Vault, id: &str, grant: &Grant) -> AppResult<Option<i64>> {
    vault.set(&owner(id).secret_id(TOKEN_SLOT), &grant.token)?;
    match &grant.refresh {
        Some(refresh) => vault.set(&owner(id).secret_id(REFRESH_SLOT), refresh)?,
        None => vault.remove(&owner(id).secret_id(REFRESH_SLOT))?,
    }
    Ok(grant.expires_in.map(|seconds| now_seconds() + seconds as i64))
}

/// The account's token after `used` stopped working: one refreshed meanwhile, else a new one from its refresh token.
pub async fn refreshed(account_id: &str, used: &str) -> Option<Zeroizing<String>> {
    let (store, vault) = (STORE.get()?, VAULT.get()?);
    let _turn = REFRESHING.lock().await;
    let account = store.read(|file| file.account(account_id).cloned()).ok()??;
    let current = token(vault, &account).ok()?;
    if current.as_str() != used {
        return Some(current);
    }
    let refresh = vault.get(&owner(account_id).secret_id(REFRESH_SLOT)).ok()??;
    if REFUSED.lock().ok()?.as_ref().is_some_and(|refused| refused.contains(refresh.as_str())) {
        return None;
    }
    let Some(grant) = github::refresh(&Endpoints::for_host(&account.host).web, github::CLIENT_ID, &refresh).await.ok()? else {
        REFUSED.lock().ok()?.get_or_insert_with(HashSet::new).insert(refresh.to_string());
        return None;
    };
    let expires = save_grant(vault, account_id, &grant).ok()?;
    store
        .update(|file| {
            if let Some(saved) = file.accounts.iter_mut().find(|saved| saved.id == account_id) {
                saved.token_expires_at = expires;
            }
            Ok(())
        })
        .ok()?;
    Some(grant.token)
}

/// Refreshes tokens shortly before they expire, so git and everything else always find a working one.
pub async fn keep_fresh() {
    loop {
        let due = STORE.get().and_then(|store| {
            store.read(|file| file.accounts.iter().filter(|account| account.token_expires_at.is_some_and(|at| at - now_seconds() < REFRESH_AHEAD_SECS)).cloned().collect::<Vec<_>>()).ok()
        });
        for account in due.unwrap_or_default() {
            if let Some(current) = VAULT.get().and_then(|vault| token(vault, &account).ok()) {
                refreshed(&account.id, &current).await;
            }
        }
        tokio::time::sleep(REFRESH_CHECK).await;
    }
}

pub fn snapshot() -> AppResult<AccountsFile> {
    match STORE.get() {
        Some(store) => store.read(Clone::clone),
        None => Ok(AccountsFile::default()),
    }
}

pub fn owner(id: &str) -> SecretOwner {
    SecretOwner::ForgeAccount(id.to_string())
}

pub fn signed_out(account: &ForgeAccount) -> AppError {
    AppError::new(format!("Sign in to {} again as {}", account.host, account.login), ErrorDetail::ForgeSignedOut { account: account.id.clone() })
}

/// The account's token, or a sign-in error when it has none, as on a computer the token didn't sync to.
pub fn token(vault: &Vault, account: &ForgeAccount) -> AppResult<Zeroizing<String>> {
    vault.get(&owner(&account.id).secret_id(TOKEN_SLOT))?.filter(|token| !token.is_empty()).ok_or_else(|| signed_out(account))
}

/// What git gets when it asks for a password for `host`.
pub struct Login {
    pub host: String,
    pub username: String,
    pub token: Zeroizing<String>,
}

/// The saved account an https address signs in with, when there is one with a token here.
pub fn login_for(accounts: &AccountsFile, vault: &Vault, url: &str, picked: Option<&str>) -> Option<Login> {
    let lower = url.trim().to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return None;
    }
    let host = host_of(url)?;
    let account = super::account_for(accounts, &host, picked)?;
    let token = token(vault, account).ok()?;
    Some(Login { host, username: account.login.clone(), token })
}

/// Git's host field, which keeps the port, against an account's host.
pub fn same_host(asked: &str, host: &str) -> bool {
    let asked = asked.rsplit_once('@').map_or(asked, |(_, host)| host);
    let asked = asked.split_once(':').map_or(asked, |(host, _)| host);
    asked.eq_ignore_ascii_case(host)
}
