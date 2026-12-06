//! A forge's notifications, polled while Fran runs, as often as the forge allows.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::RepoRef;

/// Never asked more often than this, whatever the forge says.
pub const LEAST_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationReason {
    ReviewRequested,
    Mention,
    Comment,
    ChecksFailed,
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeNotification {
    pub id: String,
    pub reason: NotificationReason,
    pub title: String,
    pub repo: RepoRef,
    /// The change request it's about.
    pub number: Option<u64>,
    pub updated_at: Option<i64>,
}

pub struct NotificationPage {
    /// Nothing changed since the last page.
    pub unchanged: bool,
    pub items: Vec<ForgeNotification>,
    /// Given back with the next ask.
    pub since: Option<String>,
    pub wait: Duration,
}

struct Polled {
    since: Option<String>,
    next: Instant,
    /// Each notification's last update that was shown, so an unchanged one isn't shown twice.
    shown: HashMap<String, Option<i64>>,
    first: bool,
}

/// Per account: when to ask next and what was already shown.
#[derive(Default)]
pub struct Poller {
    accounts: Mutex<HashMap<String, Polled>>,
}

impl Poller {
    /// False while the forge asked to wait.
    pub fn due(&self, account: &str) -> bool {
        self.accounts.lock().map(|accounts| accounts.get(account).is_none_or(|polled| Instant::now() >= polled.next)).unwrap_or(false)
    }

    pub fn since(&self, account: &str) -> Option<String> {
        self.accounts.lock().ok().and_then(|accounts| accounts.get(account).and_then(|polled| polled.since.clone()))
    }

    /// The ones not shown yet. The first page after Fran starts shows nothing, so old notifications don't pop up at once.
    pub fn take_new(&self, account: &str, page: NotificationPage) -> Vec<ForgeNotification> {
        let Ok(mut accounts) = self.accounts.lock() else { return Vec::new() };
        let polled = accounts.entry(account.to_string()).or_insert_with(|| Polled { since: None, next: Instant::now(), shown: HashMap::new(), first: true });
        polled.next = Instant::now() + page.wait.max(LEAST_WAIT);
        if page.since.is_some() {
            polled.since = page.since;
        }
        if page.unchanged {
            return Vec::new();
        }
        let mut fresh = Vec::new();
        for item in page.items {
            let before = polled.shown.insert(item.id.clone(), item.updated_at);
            if before != Some(item.updated_at) && !polled.first {
                fresh.push(item);
            }
        }
        polled.first = false;
        fresh
    }

    /// Asked again after the least wait, keeping what was shown, so nothing that came meanwhile is taken for old.
    pub fn failed(&self, account: &str) {
        if let Ok(mut accounts) = self.accounts.lock() {
            let polled = accounts.entry(account.to_string()).or_insert_with(|| Polled { since: None, next: Instant::now(), shown: HashMap::new(), first: true });
            polled.next = Instant::now() + LEAST_WAIT;
        }
    }
}
