//! Sign-ins on forges and author profiles, in `git_accounts.json`, which syncs. Tokens are in the vault.

use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{ForgeKind, host_of};
use crate::connections::SecretOwner;
use crate::error::{AppError, AppResult, ErrorDetail};
use crate::git_store::Repository;
use crate::json_store::JsonStore;
use crate::vault::Vault;

const FILE_VERSION: u32 = 1;
pub const TOKEN_SLOT: &str = "token";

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
}

/// Who commits are made as, for the repositories it covers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitProfile {
    pub id: String,
    pub author_name: String,
    pub email: String,
    /// Remote hosts whose repositories use it, like `github.com`.
    pub hosts: Vec<String>,
    /// Repository groups that use it.
    pub groups: Vec<String>,
    /// A saved SSH key that signs its commits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountsFile {
    pub version: u32,
    pub accounts: Vec<ForgeAccount>,
    pub profiles: Vec<GitProfile>,
}

impl Default for AccountsFile {
    fn default() -> Self {
        Self { version: FILE_VERSION, accounts: Vec::new(), profiles: Vec::new() }
    }
}

impl AccountsFile {
    pub fn account(&self, id: &str) -> Option<&ForgeAccount> {
        self.accounts.iter().find(|account| account.id == id)
    }

    /// The profile picked for the repository, else one for its group, else one for a host of its remotes. `picked_only`
    /// leaves out the ones that only match, for a repository whose own config names an author.
    pub fn profile_for(&self, repository: &Repository, picked_only: bool) -> Option<&GitProfile> {
        if let Some(id) = &repository.profile {
            return self.profiles.iter().find(|profile| &profile.id == id);
        }
        if picked_only {
            return None;
        }
        let in_group = repository.group.as_ref().and_then(|group| self.profiles.iter().find(|profile| profile.groups.contains(group)));
        in_group.or_else(|| {
            let hosts: Vec<String> = repository.remotes.iter().filter_map(|remote| host_of(&remote.url)).collect();
            self.profiles.iter().find(|profile| profile.hosts.iter().any(|host| hosts.contains(&host.to_lowercase())))
        })
    }
}

pub type AccountStore = JsonStore<AccountsFile>;

static STORE: OnceLock<Arc<AccountStore>> = OnceLock::new();

/// Installed once at start, so the passwords page can name the account a token belongs to.
pub fn install(store: Arc<AccountStore>) {
    let _ = STORE.set(store);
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
