use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::engine::{Engine, Events, ProblemReason};
use super::items::{Stores, is_order};
use super::shared_routes::is_routes;
use super::providers::{CloudKind, Incoming, Opener, Outgoing, Provider, Pulled, Pushed};
use super::state::{Category, ReplacedReason, SyncStore, Target};
use crate::connections::{ConnectionProfile, ConnectionStore};
use crate::error::{AppError, AppResult};
use crate::forge::accounts::AccountStore;
use crate::git_store::{GitLocalStore, RepositoryStore};
use crate::saved_queries::SavedQueryStore;
use crate::secrets::SecretsStore;
use crate::settings::SettingsStore;
use crate::snippets::SnippetStore;
use crate::ssh::known_hosts::KnownHosts;
use crate::ssh_store::{SshHost, SshStore};
use crate::vault::Vault;
use crate::vpn_store::VpnStore;

/// A cloud in memory that keeps the server's rules: a push has to name the revision it's based on, and a pull returns what changed after a cursor.
#[derive(Default)]
struct MemoryCloud {
    log: Mutex<Vec<Incoming>>,
    only: Option<Category>,
    max_bytes: Option<usize>,
    down: Mutex<bool>,
}

impl MemoryCloud {
    fn latest(&self) -> BTreeMap<String, Incoming> {
        self.log.lock().unwrap().iter().map(|record| (record.key.clone(), record.clone())).collect()
    }

    /// Live items, without the list orders and shared defaults every computer keeps.
    fn live(&self) -> Vec<String> {
        let shared = |key: &str| is_order(key) || is_routes(key);
        self.latest().into_values().filter(|record| !record.deleted && !shared(&record.key)).map(|record| record.key).collect()
    }

    fn writes(&self, key: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|record| record.key == key).count()
    }

    fn holds_text(&self, text: &str) -> bool {
        self.log.lock().unwrap().iter().any(|record| record.content.to_string().contains(text))
    }

    fn set_down(&self, down: bool) {
        *self.down.lock().unwrap() = down;
    }

    fn check_up(&self) -> AppResult<()> {
        if *self.down.lock().unwrap() { Err(AppError::general("The cloud can't be reached")) } else { Ok(()) }
    }
}

struct MemoryProvider(Arc<MemoryCloud>);

#[async_trait]
impl Provider for MemoryProvider {
    fn accepts(&self, category: Category) -> bool {
        self.0.only.is_none_or(|only| only == category)
    }

    /// Like the server, only each record's latest copy, in the order of their last change.
    async fn pull(&self, cursor: u64) -> AppResult<Pulled> {
        self.0.check_up()?;
        let log = self.0.log.lock().unwrap();
        let newer: Vec<&Incoming> = log.iter().skip(cursor as usize).collect();
        let changes = newer.iter().enumerate().filter(|(at, record)| newer[at + 1..].iter().all(|later| later.key != record.key)).map(|(_, record)| (*record).clone()).collect();
        Ok(Pulled { changes, cursor: log.len() as u64, more: false, problems: Vec::new() })
    }

    async fn push(&self, changes: Vec<Outgoing>) -> AppResult<Vec<(String, Pushed)>> {
        self.0.check_up()?;
        let mut log = self.0.log.lock().unwrap();
        let mut answers = Vec::new();
        for change in changes {
            let current = log.iter().rev().find(|record| record.key == change.key).map(|record| record.revision).unwrap_or(0);
            let pushed = if self.0.max_bytes.is_some_and(|max| change.content.to_string().len() > max) {
                Pushed::TooLarge
            } else if current != change.base_revision {
                Pushed::Conflict
            } else {
                log.push(Incoming {
                    key: change.key.clone(),
                    revision: current + 1,
                    deleted: change.deleted,
                    moved_to: change.moved_to,
                    modified_at: change.modified_at,
                    refs: change.refs,
                    content: change.content,
                });
                Pushed::Accepted { revision: current + 1 }
            };
            answers.push((change.key, pushed));
        }
        Ok(answers)
    }
}

struct Computer {
    dir: PathBuf,
    engine: Arc<Engine>,
    clouds: Arc<Mutex<HashMap<String, Arc<MemoryCloud>>>>,
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A computer's data folder with nothing in it yet.
pub(crate) fn new_folder() -> (PathBuf, Stores) {
    let dir = std::env::temp_dir().join(format!("fran-sync-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let stores = Stores {
        connections: Arc::new(ConnectionStore::load(dir.join("connections.json"))),
        ssh: Arc::new(SshStore::load(dir.join("ssh.json"))),
        vpn: Arc::new(VpnStore::load(dir.join("vpn.json"))),
        secrets: Arc::new(SecretsStore::load(dir.join("secrets.json"))),
        saved_queries: Arc::new(SavedQueryStore::load(dir.join("saved_queries.json"))),
        snippets: Arc::new(SnippetStore::load(dir.join("snippets.json"))),
        known_hosts: Arc::new(KnownHosts::load(dir.join("known_hosts.json"))),
        settings: Arc::new(SettingsStore::load(dir.join("settings.json"))),
        repositories: Arc::new(RepositoryStore::load(dir.join("repositories.json"))),
        git_local: Arc::new(GitLocalStore::load(dir.join("git_local.json"))),
        accounts: Arc::new(AccountStore::load(dir.join("git_accounts.json"))),
        vault: Arc::new(Vault::for_tests(dir.join("secrets.vault"))),
    };
    (dir, stores)
}

pub(crate) struct Quiet;

impl Events for Quiet {
    fn changed(&self) {}
    fn applied(&self, _kinds: &[String]) {}
}

impl Computer {
    fn new() -> Self {
        let (dir, stores) = new_folder();
        let clouds: Arc<Mutex<HashMap<String, Arc<MemoryCloud>>>> = Arc::default();
        let engine = Self::start(&dir, stores, &clouds);
        Self { dir, engine, clouds }
    }

    fn start(dir: &Path, stores: Stores, clouds: &Arc<Mutex<HashMap<String, Arc<MemoryCloud>>>>) -> Arc<Engine> {
        let known = clouds.clone();
        let opener: Opener = Arc::new(move |cloud| {
            let found = known.lock().unwrap().get(&cloud.identity).cloned().ok_or_else(|| AppError::general("No such cloud"))?;
            Ok(Arc::new(MemoryProvider(found)) as Arc<dyn Provider>)
        });
        Engine::new(stores, Arc::new(SyncStore::load(dir.join("sync.json"))), opener, Arc::new(Quiet))
    }

    /// Closes Fran, changes sync.json the way another version would have left it, and starts Fran again.
    fn restart_with(&mut self, change: impl FnOnce(&mut Value)) {
        let path = self.dir.join("sync.json");
        let mut file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        change(&mut file);
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        let stores = self.stores();
        let stores = Stores {
            connections: stores.connections.clone(),
            ssh: stores.ssh.clone(),
            vpn: stores.vpn.clone(),
            secrets: stores.secrets.clone(),
            saved_queries: stores.saved_queries.clone(),
            snippets: stores.snippets.clone(),
            known_hosts: stores.known_hosts.clone(),
            settings: stores.settings.clone(),
            repositories: stores.repositories.clone(),
            git_local: stores.git_local.clone(),
            accounts: stores.accounts.clone(),
            vault: stores.vault.clone(),
        };
        self.engine = Self::start(&self.dir, stores, &self.clouds);
    }

    /// Signs into a cloud and returns its id on this computer.
    async fn join(&self, identity: &str, cloud: &Arc<MemoryCloud>) -> String {
        self.clouds.lock().unwrap().insert(identity.to_string(), cloud.clone());
        self.engine.register_cloud(CloudKind::FranServer, identity, identity.to_string(), Value::Null, |_| Ok(())).await.unwrap()
    }

    fn stores(&self) -> &Stores {
        self.engine.stores()
    }

    /// What the change hook does right after a save, plus a pause so the next edit anywhere is later than this one.
    async fn noticed(&self) {
        self.engine.mark_dirty().await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    async fn save_connection(&self, id: &str, name: &str, group: Option<&str>) {
        let profile: ConnectionProfile =
            serde_json::from_value(json!({ "id": id, "name": name, "group": group, "kind": "sqlite", "options": { "path": format!("/data/{id}.db") } })).unwrap();
        self.stores()
            .connections
            .update(|file| {
                file.connections.retain(|existing| existing.id != id);
                file.connections.push(profile);
                Ok(())
            })
            .unwrap();
        self.noticed().await;
    }

    async fn delete_connection(&self, id: &str) {
        self.stores()
            .connections
            .update(|file| {
                file.connections.retain(|existing| existing.id != id);
                Ok(())
            })
            .unwrap();
        self.noticed().await;
    }

    async fn save_host(&self, id: &str, label: &str, identity_id: Option<&str>) {
        let host = SshHost { id: id.to_string(), label: label.to_string(), host: format!("{label}.example.com"), identity_id: identity_id.map(str::to_string), ..SshHost::default() };
        self.stores()
            .ssh
            .update(|file| {
                file.hosts.retain(|existing| existing.id != id);
                file.hosts.push(host);
                Ok(())
            })
            .unwrap();
        self.noticed().await;
    }

    async fn save_identity(&self, id: &str, label: &str) {
        let identity = serde_json::from_value(json!({ "id": id, "label": label, "user": "deploy", "auth": { "kind": "password" } })).unwrap();
        self.stores()
            .ssh
            .update(|file| {
                file.identities.push(identity);
                Ok(())
            })
            .unwrap();
        self.noticed().await;
    }

    async fn set_password(&self, vault_id: &str, value: &str) {
        self.stores().vault.set(vault_id, value).unwrap();
        self.noticed().await;
    }

    fn connection_ids(&self) -> Vec<String> {
        self.stores().connections.read(|file| file.connections.iter().map(|profile| profile.id.clone()).collect()).unwrap()
    }

    /// What dragging in Home does.
    async fn reorder_connections(&self, ids: &[&str]) {
        self.stores()
            .connections
            .update(|file| {
                file.connections.sort_by_key(|profile| ids.iter().position(|id| *id == profile.id).unwrap_or(usize::MAX));
                Ok(())
            })
            .unwrap();
        self.noticed().await;
    }

    fn connection_name(&self, id: &str) -> Option<String> {
        self.stores().connections.read(|file| file.connections.iter().find(|profile| profile.id == id).map(|profile| profile.name.clone())).unwrap()
    }

    fn host_label(&self, id: &str) -> Option<String> {
        self.stores().ssh.read(|file| file.host(id).map(|host| host.label.clone())).unwrap()
    }

    fn password(&self, vault_id: &str) -> Option<String> {
        self.stores().vault.get(vault_id).unwrap().map(|value| value.to_string())
    }

    async fn route(&self, category: Category, cloud_id: &str) {
        self.engine.set_category_route(category, Some(Target::Cloud(cloud_id.to_string()))).await.unwrap();
        self.noticed().await;
    }

    async fn sync(&self) {
        self.engine.sync_all().await.unwrap();
    }

    fn home(&self, key: &str) -> Option<String> {
        self.engine.view().unwrap().homes.get(key).cloned()
    }
}

struct Pair {
    cloud: Arc<MemoryCloud>,
    laptop: Computer,
    desktop: Computer,
    laptop_cloud: String,
}

/// Two computers signed into one cloud, with connections routed to it on the laptop only.
async fn pair() -> Pair {
    let cloud = Arc::new(MemoryCloud::default());
    let (laptop, desktop) = (Computer::new(), Computer::new());
    let laptop_cloud = laptop.join("home", &cloud).await;
    desktop.join("home", &cloud).await;
    laptop.route(Category::Connections, &laptop_cloud).await;
    Pair { cloud, laptop, desktop, laptop_cloud }
}

#[tokio::test]
async fn a_saved_connection_reaches_the_other_computer_and_edits_come_back() {
    let Pair { laptop, desktop, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Prod"));

    // The desktop never routed connections anywhere, but this one came from the cloud, so its edits go back there.
    desktop.save_connection("c1", "Prod (EU)", None).await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Prod (EU)"));
    assert!(laptop.engine.view().unwrap().replaced.is_empty());
}

#[tokio::test]
async fn a_reorder_reaches_the_other_computer_and_does_not_bounce_back() {
    let Pair { cloud, laptop, desktop, .. } = pair().await;
    laptop.save_connection("a", "A", None).await;
    laptop.save_connection("b", "B", None).await;
    laptop.sync().await;

    // The desktop joins with a connection of its own, first in its list. The order the cloud has wins over the desktop's.
    desktop.save_connection("mine", "Mine", None).await;
    desktop.engine.set_item_routes(vec!["connection:mine".into()], Some(Target::Local)).await.unwrap();
    desktop.sync().await;
    assert_eq!(desktop.connection_ids(), ["a", "b", "mine"]);
    assert_eq!(laptop.connection_ids(), ["a", "b"]);

    laptop.reorder_connections(&["b", "a"]).await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.connection_ids(), ["b", "a", "mine"]);

    // Each computer's list differs by the one only the desktop has. That must not keep sending the order.
    let writes = cloud.writes("order:connections");
    for _ in 0..3 {
        laptop.sync().await;
        desktop.sync().await;
    }
    assert_eq!(cloud.writes("order:connections"), writes);
    assert_eq!(laptop.connection_ids(), ["b", "a"]);
    assert!(desktop.engine.view().unwrap().replaced.is_empty());
}

#[tokio::test]
async fn a_connection_made_on_a_computer_that_syncs_nothing_stays_there() {
    let Pair { cloud, laptop, desktop, .. } = pair().await;
    desktop.save_connection("private", "Scratch", None).await;
    desktop.sync().await;
    laptop.sync().await;
    assert!(cloud.live().is_empty());
    assert_eq!(laptop.connection_name("private"), None);
}

#[tokio::test]
async fn a_delete_reaches_the_other_computer_and_can_be_undone_there() {
    let Pair { cloud, laptop, desktop, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;

    laptop.delete_connection("c1").await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.connection_name("c1"), None);
    assert!(cloud.live().is_empty());

    let replaced = desktop.engine.view().unwrap().replaced;
    assert_eq!(replaced.len(), 1);
    assert_eq!((replaced[0].label.as_str(), replaced[0].reason), ("Prod", ReplacedReason::Deleted));

    desktop.engine.restore_replaced(&replaced[0].id).await.unwrap();
    desktop.noticed().await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Prod"));
}

#[tokio::test]
async fn when_both_edit_offline_the_later_edit_wins_everywhere_and_the_other_is_kept() {
    let Pair { laptop, desktop, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;

    desktop.save_connection("c1", "Desktop's name", None).await;
    laptop.save_connection("c1", "Laptop's name", None).await;

    // The earlier edit reaches the cloud first. The later one still has to win.
    desktop.sync().await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Laptop's name"));
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Laptop's name"));

    let lost = laptop.engine.view().unwrap().replaced;
    assert_eq!(lost.len(), 1);
    assert_eq!((lost[0].label.as_str(), lost[0].reason), ("Desktop's name", ReplacedReason::Overwritten));
    assert!(desktop.engine.view().unwrap().replaced.is_empty());
}

#[tokio::test]
async fn the_later_edit_also_wins_when_it_reaches_the_cloud_first() {
    let Pair { laptop, desktop, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;

    desktop.save_connection("c1", "Desktop's name", None).await;
    laptop.save_connection("c1", "Laptop's name", None).await;

    laptop.sync().await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Laptop's name"));
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Laptop's name"));

    let lost = desktop.engine.view().unwrap().replaced;
    assert_eq!(lost.len(), 1);
    assert_eq!((lost[0].label.as_str(), lost[0].reason), ("Desktop's name", ReplacedReason::Replaced));
}

#[tokio::test]
async fn an_edit_made_while_the_cloud_was_down_goes_up_once_it_is_back() {
    let Pair { cloud, laptop, desktop, .. } = pair().await;
    cloud.set_down(true);
    laptop.save_connection("c1", "Prod", None).await;
    assert!(laptop.engine.sync_all().await.is_err());
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Prod"));

    cloud.set_down(false);
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Prod"));
}

#[tokio::test]
async fn passwords_stay_put_until_they_are_told_to_follow_their_item() {
    let Pair { cloud, laptop, desktop, laptop_cloud, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.set_password("connection:c1:password", "hunter2-prod").await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Prod"));
    assert_eq!(desktop.password("connection:c1:password"), None);
    assert!(!cloud.holds_text("hunter2-prod"));

    laptop.engine.set_category_route(Category::Passwords, Some(Target::WithItem)).await.unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.password("connection:c1:password").as_deref(), Some("hunter2-prod"));
    assert_eq!(laptop.home("vault:connection:c1:password"), Some(laptop_cloud));

    // The hash kept next to the routes must not be a plain digest of the password.
    let state = std::fs::read_to_string(laptop.dir.join("sync.json")).unwrap();
    let plain = hex::encode(ring::digest::digest(&ring::digest::SHA256, b"hunter2-prod"));
    assert!(!state.contains("hunter2-prod") && !state.contains(&plain));
}

#[tokio::test]
async fn a_replaced_password_is_kept_in_the_vault_and_never_in_the_state_file() {
    let Pair { laptop, desktop, .. } = pair().await;
    laptop.engine.set_category_route(Category::Passwords, Some(Target::WithItem)).await.unwrap();
    laptop.save_connection("c1", "Prod", None).await;
    laptop.set_password("connection:c1:password", "first-password").await;
    laptop.sync().await;
    desktop.sync().await;

    desktop.set_password("connection:c1:password", "desktop-password").await;
    laptop.set_password("connection:c1:password", "laptop-password").await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.password("connection:c1:password").as_deref(), Some("laptop-password"));

    let state = std::fs::read_to_string(desktop.dir.join("sync.json")).unwrap();
    assert!(!state.contains("desktop-password") && !state.contains("laptop-password"));
    let replaced = desktop.engine.view().unwrap().replaced;
    assert_eq!(replaced.len(), 1);
    assert_eq!(replaced[0].label, "Prod");

    desktop.engine.restore_replaced(&replaced[0].id).await.unwrap();
    assert_eq!(desktop.password("connection:c1:password").as_deref(), Some("desktop-password"));
}

#[tokio::test]
async fn keep_on_this_computer_holds_against_the_category_and_against_incoming_changes() {
    let Pair { cloud, laptop, desktop, .. } = pair().await;
    laptop.save_connection("shared", "Shared", None).await;
    laptop.save_connection("mine", "Mine", None).await;
    laptop.engine.set_item_routes(vec!["connection:mine".into()], Some(Target::Local)).await.unwrap();
    laptop.sync().await;
    assert_eq!(cloud.live(), ["connection:shared"]);

    // The desktop stops following the shared one. The laptop's later edits must not touch its copy.
    desktop.sync().await;
    desktop.engine.set_item_routes(vec!["connection:shared".into()], Some(Target::Local)).await.unwrap();
    desktop.save_connection("shared", "My own copy", None).await;
    laptop.save_connection("shared", "Shared v2", None).await;
    laptop.sync().await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(desktop.connection_name("shared").as_deref(), Some("My own copy"));
    assert_eq!(laptop.connection_name("shared").as_deref(), Some("Shared v2"));
}

#[tokio::test]
async fn a_group_can_go_to_another_cloud_than_the_rest() {
    let (home, work) = (Arc::new(MemoryCloud::default()), Arc::new(MemoryCloud::default()));
    let laptop = Computer::new();
    let home_id = laptop.join("home", &home).await;
    let work_id = laptop.join("work", &work).await;
    laptop.route(Category::Connections, &home_id).await;
    laptop.engine.set_group_route("connection:Acme".into(), Some(Target::Cloud(work_id))).await.unwrap();

    laptop.save_connection("blog", "Blog", None).await;
    laptop.save_connection("acme-db", "Acme DB", Some("Acme")).await;
    laptop.sync().await;
    assert_eq!(home.live(), ["connection:blog"]);
    assert_eq!(work.live(), ["connection:acme-db"]);
    assert!(!home.holds_text("Acme DB"));
}

#[tokio::test]
async fn a_move_between_clouds_ends_the_same_on_every_computer() {
    let (home, work) = (Arc::new(MemoryCloud::default()), Arc::new(MemoryCloud::default()));
    let (laptop, desktop, phone) = (Computer::new(), Computer::new(), Computer::new());
    let laptop_home = laptop.join("home", &home).await;
    let laptop_work = laptop.join("work", &work).await;
    let desktop_home = desktop.join("home", &home).await;
    let desktop_work = desktop.join("work", &work).await;
    // The third computer only knows the first cloud.
    phone.join("home", &home).await;

    laptop.route(Category::Connections, &laptop_home).await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;
    phone.sync().await;
    assert_eq!(desktop.home("connection:c1"), Some(desktop_home));

    laptop.engine.set_item_routes(vec!["connection:c1".into()], Some(Target::Cloud(laptop_work.clone()))).await.unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    assert!(home.live().is_empty());
    assert_eq!(work.live(), ["connection:c1"]);
    assert_eq!(home.latest()["connection:c1"].moved_to.as_deref(), Some("work"));

    desktop.sync().await;
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Prod"));
    assert_eq!(desktop.home("connection:c1"), Some(desktop_work));
    assert!(desktop.engine.view().unwrap().replaced.is_empty());

    // An edit on the desktop now travels through the new cloud only.
    desktop.save_connection("c1", "Prod (moved)", None).await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Prod (moved)"));
    assert!(home.live().is_empty());

    // The computer that isn't signed into the new cloud keeps its copy, local only, and knows where the item went.
    phone.sync().await;
    assert_eq!(phone.connection_name("c1").as_deref(), Some("Prod"));
    assert_eq!(phone.home("connection:c1"), None);
    assert_eq!(phone.engine.view().unwrap().moved.get("connection:c1").map(String::as_str), Some("work"));
}

#[tokio::test]
async fn a_computer_on_one_cloud_still_gets_items_that_point_into_another() {
    let (home, work) = (Arc::new(MemoryCloud::default()), Arc::new(MemoryCloud::default()));
    let (laptop, desktop) = (Computer::new(), Computer::new());
    let laptop_home = laptop.join("home", &home).await;
    let laptop_work = laptop.join("work", &work).await;
    desktop.join("home", &home).await;

    laptop.route(Category::SshHosts, &laptop_home).await;
    laptop.route(Category::Identities, &laptop_work).await;
    laptop.save_identity("i1", "Deploy key").await;
    laptop.save_host("h1", "bastion", Some("i1")).await;
    laptop.sync().await;

    desktop.sync().await;
    assert_eq!(desktop.host_label("h1").as_deref(), Some("bastion"));
    let missing = desktop.engine.view().unwrap().missing;
    assert_eq!(missing.len(), 1);
    assert_eq!((missing[0].item.as_str(), missing[0].target.as_str(), &missing[0].cloud), ("sshHost:h1", "identity:i1", &None));

    // Once it signs into the other cloud the identity arrives and nothing is missing.
    desktop.join("work", &work).await;
    desktop.sync().await;
    assert!(desktop.engine.view().unwrap().missing.is_empty());

    let offered = laptop.engine.move_candidates("sshHost:h1", &laptop_home).unwrap();
    assert_eq!(offered.iter().map(|candidate| candidate.key.as_str()).collect::<Vec<_>>(), ["identity:i1"]);
}

#[tokio::test]
async fn a_cloud_that_only_takes_secrets_is_refused_for_anything_else() {
    let secrets_only = Arc::new(MemoryCloud { only: Some(Category::Secrets), ..MemoryCloud::default() });
    let laptop = Computer::new();
    let id = laptop.join("secrets", &secrets_only).await;

    let refused = laptop.engine.set_category_route(Category::Connections, Some(Target::Cloud(id.clone()))).await;
    assert!(refused.is_err());
    laptop.save_connection("c1", "Prod", None).await;
    assert!(laptop.engine.set_item_routes(vec!["connection:c1".into()], Some(Target::Cloud(id.clone()))).await.is_err());

    // "Use for everything" skips what the cloud can't hold instead of failing.
    laptop.engine.use_for_everything(&id).await.unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    assert!(secrets_only.live().is_empty());
}

#[tokio::test]
async fn an_item_the_cloud_refuses_is_reported_and_the_rest_still_syncs() {
    let small = Arc::new(MemoryCloud { max_bytes: Some(400), ..MemoryCloud::default() });
    let laptop = Computer::new();
    let id = laptop.join("small", &small).await;
    laptop.route(Category::Connections, &id).await;
    laptop.save_connection("big", &"x".repeat(1000), None).await;
    laptop.save_connection("ok", "Fits", None).await;
    laptop.sync().await;
    assert_eq!(small.live(), ["connection:ok"]);

    // The worker sets the status. Here only what the push recorded is checked.
    laptop.sync().await;
    let view = laptop.engine.view().unwrap();
    let problems = &view.clouds[0].status.problems;
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].key.as_str(), problems[0].reason), ("connection:big", ProblemReason::TooLarge));

    laptop.save_connection("big", "Now it fits", None).await;
    laptop.sync().await;
    assert_eq!(small.live().len(), 2);
    assert!(laptop.engine.view().unwrap().clouds[0].status.problems.is_empty());
}

#[tokio::test]
async fn removing_a_cloud_keeps_everything_here_and_adding_it_back_merges_by_id() {
    let Pair { cloud, laptop, desktop, laptop_cloud, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;

    laptop.engine.remove_cloud(&laptop_cloud).await.unwrap();
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Prod"));
    assert_eq!(laptop.home("connection:c1"), None);
    desktop.sync().await;
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Prod"));

    let again = laptop.join("home", &cloud).await;
    laptop.sync().await;
    assert_eq!(laptop.stores().connections.read(|file| file.connections.len()).unwrap(), 1);
    assert_eq!(laptop.home("connection:c1"), Some(again));
    assert!(laptop.engine.view().unwrap().replaced.is_empty());
}

#[tokio::test]
async fn an_identity_made_on_both_computers_is_offered_as_one_and_merging_repoints_its_hosts() {
    let cloud = Arc::new(MemoryCloud::default());
    let (laptop, desktop) = (Computer::new(), Computer::new());
    let laptop_cloud = laptop.join("home", &cloud).await;
    laptop.route(Category::Identities, &laptop_cloud).await;
    laptop.save_identity("i1", "Deploy key").await;
    laptop.sync().await;

    // The desktop had the same login set up on its own before it ever synced.
    desktop.save_identity("i-desk", "Deploy key").await;
    desktop.save_host("h-desk", "bastion", Some("i-desk")).await;
    desktop.set_password("identity:i-desk:password", "typed-on-desktop").await;
    let desktop_cloud = desktop.join("home", &cloud).await;
    desktop.route(Category::Identities, &desktop_cloud).await;
    desktop.sync().await;

    let found = desktop.engine.view().unwrap().duplicates;
    let pairs: Vec<(&str, &str)> = found.iter().map(|duplicate| (duplicate.local.as_str(), duplicate.remote.as_str())).collect();
    assert_eq!(pairs, [("identity:i-desk", "identity:i1")]);
    assert_eq!(cloud.live(), ["identity:i1"], "the desktop's copy waits until the user decides");

    desktop.engine.settle_duplicates(None, true).await.unwrap();
    desktop.sync().await;
    let ssh = desktop.stores().ssh.snapshot().unwrap();
    assert_eq!(ssh.identities.iter().map(|identity| identity.id.as_str()).collect::<Vec<_>>(), ["i1"]);
    assert_eq!(ssh.host("h-desk").unwrap().identity_id.as_deref(), Some("i1"));
    assert_eq!(desktop.password("identity:i1:password").as_deref(), Some("typed-on-desktop"));
    assert_eq!(desktop.password("identity:i-desk:password"), None);
    assert_eq!(cloud.live(), ["identity:i1"]);
    assert!(desktop.engine.view().unwrap().duplicates.is_empty());
}

#[tokio::test]
async fn category_defaults_reach_the_other_computer_and_wait_for_a_cloud_it_lacks() {
    let (home, work) = (Arc::new(MemoryCloud::default()), Arc::new(MemoryCloud::default()));
    let (laptop, desktop) = (Computer::new(), Computer::new());
    let laptop_home = laptop.join("home", &home).await;
    let laptop_work = laptop.join("work", &work).await;
    laptop.route(Category::Settings, &laptop_home).await;
    laptop.route(Category::Connections, &laptop_home).await;
    laptop.route(Category::Snippets, &laptop_work).await;
    laptop.sync().await;

    let desktop_home = desktop.join("home", &home).await;
    desktop.sync().await;
    let view = desktop.engine.view().unwrap();
    assert_eq!(view.routes.categories.get(&Category::Connections), Some(&Target::Cloud(desktop_home)));
    assert_eq!(view.routes.categories.get(&Category::Settings), None, "which cloud holds settings is up to each computer");
    assert_eq!(view.waiting_routes.get(&Category::Snippets).map(String::as_str), Some("work"));

    // Nothing was set on the desktop, and its new connection still goes up.
    desktop.save_connection("c1", "Prod", None).await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Prod"));

    let desktop_work = desktop.join("work", &work).await;
    let view = desktop.engine.view().unwrap();
    assert_eq!(view.routes.categories.get(&Category::Snippets), Some(&Target::Cloud(desktop_work.clone())));
    assert!(view.waiting_routes.is_empty());

    // Signing out of a cloud on one computer doesn't stop the others from using it.
    desktop.engine.remove_cloud(&desktop_work).await.unwrap();
    desktop.noticed().await;
    desktop.sync().await;
    laptop.sync().await;
    assert_eq!(laptop.engine.view().unwrap().routes.categories.get(&Category::Snippets), Some(&Target::Cloud(laptop_work)));
}

#[tokio::test]
async fn two_computers_changing_different_parts_of_one_setting_keep_both() {
    let Pair { laptop, desktop, laptop_cloud, .. } = pair().await;
    laptop.route(Category::Settings, &laptop_cloud).await;
    let set = |computer: &Computer, format: Value| {
        computer.stores().settings.update(|file| {
            file.settings = Some(json!({ "format": format }));
            Ok(())
        }).unwrap();
    };
    set(&laptop, json!({ "dateStyle": "iso", "nullText": "NULL" }));
    laptop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;

    // Both edit offline, each a different part.
    set(&laptop, json!({ "dateStyle": "local", "nullText": "NULL" }));
    laptop.noticed().await;
    set(&desktop, json!({ "dateStyle": "iso", "nullText": "(null)" }));
    desktop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;
    laptop.sync().await;

    let format = |computer: &Computer| computer.stores().settings.read(|file| file.settings.clone()).unwrap().unwrap()["format"].clone();
    assert_eq!(format(&laptop), json!({ "dateStyle": "local", "nullText": "(null)" }));
    assert_eq!(format(&desktop), json!({ "dateStyle": "local", "nullText": "(null)" }));
    assert!(desktop.engine.view().unwrap().replaced.is_empty());
}

/// Adds a record the way a newer Fran would have pushed it.
fn push_from_newer(cloud: &MemoryCloud, key: &str, content: Value) {
    let revision = cloud.latest().get(key).map(|record| record.revision).unwrap_or(0) + 1;
    let modified_at = crate::ssh_store::now_millis();
    cloud.log.lock().unwrap().push(Incoming { key: key.to_string(), revision, deleted: false, moved_to: None, modified_at, refs: BTreeMap::new(), content });
}

#[tokio::test]
async fn an_item_the_version_before_could_not_read_arrives_after_the_update() {
    // 0.4.1 left no mark on such a record. Versions after it do.
    for marked in [false, true] {
        let Pair { laptop, mut desktop, .. } = pair().await;
        laptop.save_connection("c1", "Prod", None).await;
        laptop.save_connection("mine", "Not here", None).await;
        laptop.sync().await;
        desktop.sync().await;
        desktop.engine.set_item_routes(vec!["connection:mine".into()], Some(Target::Local)).await.unwrap();
        desktop.delete_connection("mine").await;
        laptop.save_connection("mine", "Still not here", None).await;
        laptop.sync().await;
        desktop.sync().await;

        desktop.stores().connections.update(|file| {
            file.connections.clear();
            Ok(())
        }).unwrap();
        desktop.restart_with(|file| {
            let record = &mut file["clouds"][0]["records"]["connection:c1"];
            record["hash"] = json!("");
            if marked {
                record["unread"] = json!(true);
                file["appVersion"] = json!("0.0.1");
            } else {
                file.as_object_mut().unwrap().remove("appVersion");
            }
        });
        desktop.sync().await;
        assert_eq!(desktop.connection_name("c1").as_deref(), Some("Prod"), "marked: {marked}");
        assert_eq!(desktop.connection_name("mine"), None, "what was kept off this computer stays off");

        laptop.sync().await;
        assert_eq!(laptop.connection_name("mine").as_deref(), Some("Still not here"));
        assert!(desktop.engine.view().unwrap().duplicates.is_empty());
    }
}

#[tokio::test]
async fn a_newer_version_of_an_item_this_one_cannot_read_is_not_overwritten() {
    let Pair { cloud, laptop, desktop, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;

    push_from_newer(&cloud, "connection:c1", json!({ "id": "c1", "name": "Prod", "kind": "aDatabaseFromTheFuture", "options": {} }));
    desktop.sync().await;
    desktop.save_connection("c1", "Renamed here", None).await;
    desktop.sync().await;
    assert_eq!(cloud.latest()["connection:c1"].content["kind"], "aDatabaseFromTheFuture");
    assert_eq!(desktop.connection_name("c1").as_deref(), Some("Renamed here"));
}

#[tokio::test]
async fn a_category_default_this_version_does_not_know_survives_a_change_made_here() {
    let Pair { cloud, laptop, desktop, laptop_cloud } = pair().await;
    laptop.route(Category::Settings, &laptop_cloud).await;
    laptop.sync().await;
    let mut routes = cloud.latest()["routes:categories"].content.clone();
    routes["aCategoryFromTheFuture"] = json!({ "cloud": "home" });
    push_from_newer(&cloud, "routes:categories", routes);

    desktop.sync().await;
    let desktop_cloud = desktop.engine.view().unwrap().clouds[0].id.clone();
    desktop.route(Category::Snippets, &desktop_cloud).await;
    desktop.sync().await;
    let sent = cloud.latest()["routes:categories"].content.clone();
    assert_eq!(sent["snippets"], json!({ "cloud": "home" }));
    assert_eq!(sent["aCategoryFromTheFuture"], json!({ "cloud": "home" }));
}

#[tokio::test]
async fn a_category_default_takes_effect_once_an_update_knows_its_category() {
    let Pair { laptop, mut desktop, laptop_cloud, .. } = pair().await;
    laptop.route(Category::Settings, &laptop_cloud).await;
    laptop.sync().await;
    desktop.sync().await;
    desktop.restart_with(|file| {
        file["unknownRoutes"] = json!({ "snippets": { "cloud": "home" }, "aCategoryFromTheFuture": { "cloud": "home" } });
        file["appVersion"] = json!("0.0.1");
    });
    desktop.sync().await;
    let view = desktop.engine.view().unwrap();
    assert_eq!(view.routes.categories.get(&Category::Snippets), Some(&Target::Cloud(view.clouds[0].id.clone())));
    assert!(std::fs::read_to_string(desktop.dir.join("sync.json")).unwrap().contains("aCategoryFromTheFuture"));
}

#[tokio::test]
async fn a_settings_save_does_not_delete_what_a_newer_version_synced() {
    let Pair { cloud, laptop, desktop, laptop_cloud, .. } = pair().await;
    laptop.route(Category::Settings, &laptop_cloud).await;
    laptop.stores().settings.update(|file| {
        file.save(json!({ "colorFill": true, "fromTheFuture": { "a": 1 }, "terminal": { "fontSize": 13, "fromTheFuture": "x" } }));
        Ok(())
    }).unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;

    // The desktop's window knows neither the new setting nor the new part of the terminal's.
    desktop.stores().settings.update(|file| {
        file.save(json!({ "colorFill": false, "terminal": { "fontSize": 15 } }));
        Ok(())
    }).unwrap();
    desktop.noticed().await;
    desktop.sync().await;
    laptop.sync().await;

    assert!(!cloud.latest()["setting:fromTheFuture"].deleted);
    let settings = laptop.stores().settings.read(|file| file.settings.clone()).unwrap().unwrap();
    assert_eq!(settings, json!({ "colorFill": false, "fromTheFuture": { "a": 1 }, "terminal": { "fontSize": 15, "fromTheFuture": "x" } }));
}

#[tokio::test]
async fn settings_sync_without_the_ones_that_describe_one_computer() {
    let Pair { laptop, desktop, laptop_cloud, .. } = pair().await;
    laptop.route(Category::Settings, &laptop_cloud).await;
    let laptop_settings = json!({ "defaultRowLimit": 500, "features": { "database": true, "ssh": true, "vpn": false }, "vpn": { "program": "C:/vpn.exe", "idleCloseSecs": 120 } });
    laptop.stores().settings.update(|file| {
        file.settings = Some(laptop_settings);
        Ok(())
    }).unwrap();
    desktop.stores().settings.update(|file| {
        file.settings = Some(json!({ "features": { "database": true, "ssh": false, "vpn": false }, "vpn": { "program": "/usr/sbin/openvpn", "idleCloseSecs": 30 } }));
        Ok(())
    }).unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;

    let settings = desktop.stores().settings.read(|file| file.settings.clone()).unwrap().unwrap();
    assert_eq!(settings["defaultRowLimit"], 500);
    assert_eq!(settings["features"]["ssh"], false);
    assert_eq!(settings["vpn"], json!({ "program": "/usr/sbin/openvpn", "idleCloseSecs": 120 }));
}

/// One item of every kind this version stores through a type of its own, with fields only a newer Fran knows.
fn items_from_a_newer_version() -> Vec<(&'static str, Value)> {
    let future = json!({ "a": 1 });
    let mut items = vec![
        ("connection:c1", json!({ "id": "c1", "name": "Prod", "kind": "sqlite", "options": { "path": "/data/prod.db", "fromTheFuture": true } })),
        ("sshHost:h1", json!({ "id": "h1", "label": "bastion", "host": "bastion.example.com", "port": 22 })),
        ("identity:i1", json!({ "id": "i1", "label": "Deploy", "user": "deploy", "auth": { "kind": "password", "fromTheFuture": true } })),
        ("key:k1", json!({ "id": "k1", "label": "Laptop key", "algorithm": "ssh-ed25519", "publicKey": "ssh-ed25519 AAAA", "fingerprint": "SHA256:abc", "storage": { "kind": "vault" }, "created": 1 })),
        ("proxy:p1", json!({ "id": "p1", "label": "Office", "kind": "socks5", "host": "proxy.example.com", "port": 1080 })),
        ("forward:f1", json!({ "id": "f1", "label": "Postgres", "kind": "local", "hostId": "h1", "listenPort": 15432, "targetHost": "db", "targetPort": 5432 })),
        ("vpn:v1", json!({ "id": "v1", "label": "Office VPN", "remotes": [{ "host": "vpn.example.com", "port": 1194, "fromTheFuture": true }] })),
        ("savedQuery:q1", json!({ "id": "q1", "name": "Users", "sql": "select * from users", "connectionId": null, "database": null })),
        ("snippet:s1", json!({ "id": "s1", "label": "Logs", "command": "journalctl -f" })),
        ("knownHost:bastion.example.com:22", json!({ "host": "bastion.example.com", "port": 22, "algorithm": "ssh-ed25519", "fingerprint": "SHA256:old" })),
        ("secret:x1", json!({ "id": "x1", "name": "DB password", "note": "" })),
        ("repository:r1", json!({ "id": "r1", "name": "app", "remotes": [{ "name": "origin", "url": "https://github.com/fran/app" }] })),
        ("forgeAccount:a1", json!({ "id": "a1", "kind": "github", "host": "github.com", "login": "fran", "name": "Fran", "tokenKind": "device" })),
        ("gitProfile:g1", json!({ "id": "g1", "authorName": "Fran", "email": "fran@example.com", "hosts": ["github.com"], "groups": [] })),
    ];
    for (_, content) in &mut items {
        content["fromTheFuture"] = future.clone();
    }
    items
}

#[tokio::test]
async fn an_edit_made_here_keeps_the_fields_a_newer_version_added_to_every_kind_of_item() {
    let Pair { cloud, desktop, .. } = pair().await;
    for (key, content) in items_from_a_newer_version() {
        push_from_newer(&cloud, key, content);
    }
    desktop.sync().await;

    // What a save in the window does: the item as this version knows it, with one field changed.
    let here = desktop.stores().collect().unwrap();
    for (key, _) in items_from_a_newer_version() {
        let mut content = here[key].content.clone();
        let field = ["name", "label", "authorName"].into_iter().find(|field| content.get(field).is_some()).unwrap_or("fingerprint");
        content[field] = json!("Edited here");
        desktop.stores().write(key, &content).unwrap();
    }
    desktop.noticed().await;
    desktop.sync().await;

    let latest = cloud.latest();
    for (key, sent) in items_from_a_newer_version() {
        let content = &latest[key].content;
        assert!(["name", "label", "authorName", "fingerprint"].iter().any(|field| content[field] == "Edited here"), "{key} wasn't sent: {content}");
        assert_eq!(content["fromTheFuture"], json!({ "a": 1 }), "{key}");
        for (path, part) in [("options", "fromTheFuture"), ("auth", "fromTheFuture")] {
            if sent[path].get(part).is_some() {
                assert_eq!(content[path][part], true, "{key}");
            }
        }
    }
    assert_eq!(latest["vpn:v1"].content["remotes"][0]["fromTheFuture"], true);
}

/// What Fran up to 0.4.1 sends after any change: the category defaults it knows, rebuilt, with everything else dropped.
fn push_from_041(cloud: &MemoryCloud) {
    let mut routes = cloud.latest().get("routes:categories").map(|record| record.content.clone()).unwrap_or(json!({}));
    let known = ["connections", "sshHosts", "identities", "proxies", "vpnProfiles", "savedQueries", "snippets", "forwards", "knownHosts", "secrets", "passwords", "privateKeys"];
    routes.as_object_mut().unwrap().retain(|name, _| known.contains(&name.as_str()));
    push_from_newer(cloud, "routes:categories", routes);
}

#[tokio::test]
async fn fran_0_4_1_on_the_same_cloud_leaves_repositories_and_git_settings_alone() {
    let Pair { cloud, laptop, desktop, laptop_cloud } = pair().await;
    laptop.route(Category::Settings, &laptop_cloud).await;
    laptop.route(Category::Repositories, &laptop_cloud).await;
    laptop.stores().settings.update(|file| {
        file.save(json!({ "git": { "autoFetchMinutes": 15, "cloneFolder": "D:/code" } }));
        Ok(())
    }).unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    assert!(!cloud.latest()["routes:categories"].content.as_object().unwrap().contains_key("repositories"));
    assert!(!cloud.latest().contains_key("setting:git"), "0.4.1 deletes setting: items it doesn't know");

    push_from_041(&cloud);
    desktop.sync().await;
    let view = desktop.engine.view().unwrap();
    assert_eq!(view.routes.categories.get(&Category::Repositories), Some(&Target::Cloud(view.clouds[0].id.clone())));
    let settings = desktop.stores().settings.read(|file| file.settings.clone()).unwrap().unwrap();
    assert_eq!(settings["git"], json!({ "autoFetchMinutes": 15 }), "the clone folder stays on the laptop");

    laptop.sync().await;
    let view = laptop.engine.view().unwrap();
    assert_eq!(view.routes.categories.get(&Category::Repositories), Some(&Target::Cloud(laptop_cloud)));
}

#[tokio::test]
async fn an_edit_made_while_only_a_newer_version_could_read_the_item_is_merged_after_the_update() {
    let Pair { cloud, laptop, mut desktop, .. } = pair().await;
    laptop.save_connection("c1", "Prod", None).await;
    laptop.sync().await;
    desktop.sync().await;

    push_from_newer(&cloud, "connection:c1", json!({ "id": "c1", "name": "Prod", "kind": "aDatabaseFromTheFuture", "options": {} }));
    desktop.sync().await;
    // Renamed and colored here while the cloud's copy can't be read. The newer Fran then moves the file and colors it too.
    desktop.stores().connections.update(|file| {
        let profile = file.connections.iter_mut().find(|profile| profile.id == "c1").unwrap();
        profile.name = "Renamed here".into();
        profile.color = Some("red".into());
        Ok(())
    }).unwrap();
    desktop.noticed().await;
    desktop.sync().await;
    push_from_newer(&cloud, "connection:c1", json!({ "id": "c1", "name": "Prod", "color": "blue", "kind": "sqlite", "options": { "path": "/data/moved.db" } }));

    desktop.restart_with(|file| file["appVersion"] = json!("0.0.1"));
    desktop.sync().await;
    let profile = desktop.stores().connections.read(|file| file.connections[0].clone()).unwrap();
    let profile = serde_json::to_value(profile).unwrap();
    assert_eq!(profile["name"], "Renamed here");
    assert_eq!(profile["options"]["path"], "/data/moved.db");
    assert_eq!(profile["color"], "blue", "both changed the color, so the cloud's copy keeps it");
    let replaced = desktop.engine.view().unwrap().replaced;
    assert_eq!(replaced.iter().map(|entry| (entry.key.as_str(), entry.reason)).collect::<Vec<_>>(), [("connection:c1", ReplacedReason::Replaced)]);

    laptop.sync().await;
    assert_eq!(laptop.connection_name("c1").as_deref(), Some("Renamed here"));
}

impl Computer {
    async fn save_repository(&self, id: &str, name: &str, url: &str, path: &str) {
        let repository = serde_json::from_value(json!({ "id": id, "name": name, "remotes": [{ "name": "origin", "url": url }] })).unwrap();
        self.stores().repositories.update(|file| {
            file.repositories.push(repository);
            Ok(())
        }).unwrap();
        self.stores().git_local.update(|file| {
            file.paths.insert(id.to_string(), path.to_string());
            Ok(())
        }).unwrap();
        self.noticed().await;
    }

    fn repository_path(&self, id: &str) -> Option<String> {
        self.stores().git_local.read(|file| file.paths.get(id).cloned()).unwrap()
    }

    /// What signing in to GitHub saves: the account, and its token in the vault.
    async fn sign_in(&self, id: &str, login: &str, token: &str) {
        let account = serde_json::from_value(json!({ "id": id, "kind": "github", "host": "github.com", "login": login, "tokenKind": "device" })).unwrap();
        self.stores().accounts.update(|file| {
            file.accounts.push(account);
            Ok(())
        }).unwrap();
        self.stores().vault.set(&format!("forgeAccount:{id}:token"), token).unwrap();
        self.noticed().await;
    }

    fn token_of(&self, id: &str) -> Option<String> {
        self.stores().vault.get(&format!("forgeAccount:{id}:token")).unwrap().map(|token| token.to_string())
    }
}

#[tokio::test]
async fn a_github_account_reaches_the_other_computer_and_one_signed_in_there_too_is_merged_with_its_repositories() {
    let Pair { cloud, laptop, desktop, laptop_cloud } = pair().await;
    laptop.route(Category::GitAccounts, &laptop_cloud).await;
    laptop.route(Category::Passwords, &laptop_cloud).await;
    laptop.sign_in("a1", "fran", "gho_laptop").await;
    laptop.sync().await;
    assert!(cloud.latest().contains_key("forgeAccount:a1"));
    assert!(cloud.latest().contains_key("vault:forgeAccount:a1:token"));

    // The desktop signed in as the same user on its own, and a repository there uses that account.
    desktop.sign_in("mine", "Fran", "gho_desktop").await;
    desktop.save_repository("r1", "app", "https://github.com/fran/app", "/home/desk/app").await;
    desktop.stores().repositories.update(|file| {
        file.repositories[0].account = Some("mine".into());
        Ok(())
    }).unwrap();
    desktop.noticed().await;
    desktop.sync().await;
    let pairs: Vec<(String, String)> = desktop.engine.view().unwrap().duplicates.into_iter().map(|duplicate| (duplicate.local, duplicate.remote)).collect();
    assert_eq!(pairs, [("forgeAccount:mine".to_string(), "forgeAccount:a1".to_string())]);

    desktop.engine.settle_duplicates(None, true).await.unwrap();
    desktop.sync().await;
    let accounts = desktop.stores().accounts.read(|file| file.accounts.iter().map(|account| account.id.clone()).collect::<Vec<_>>()).unwrap();
    assert_eq!(accounts, ["a1"]);
    let picked = desktop.stores().repositories.read(|file| file.repositories[0].account.clone()).unwrap();
    assert_eq!(picked.as_deref(), Some("a1"), "the repository follows its account to the kept copy");
    assert_eq!(desktop.token_of("a1").as_deref(), Some("gho_laptop"));
    assert_eq!(desktop.token_of("mine"), None);

    // Signing out on one computer signs out everywhere.
    laptop.stores().accounts.update(|file| {
        file.accounts.clear();
        Ok(())
    }).unwrap();
    laptop.stores().vault.remove_prefix("forgeAccount:a1:").unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;
    assert!(desktop.stores().accounts.read(|file| file.accounts.is_empty()).unwrap());
    assert_eq!(desktop.token_of("a1"), None);
}

#[tokio::test]
async fn a_repository_reaches_the_other_computer_without_its_folder_and_one_cloned_there_too_is_merged() {
    let Pair { cloud, laptop, desktop, laptop_cloud } = pair().await;
    laptop.route(Category::Repositories, &laptop_cloud).await;
    laptop.save_repository("r1", "app", "git@github.com:fran/app.git", "C:/Users/laptop/code/app").await;
    laptop.save_repository("r2", "site", "https://github.com/fran/site", "C:/Users/laptop/code/site").await;
    laptop.sync().await;
    assert!(!cloud.holds_text("C:/Users/laptop"), "folders never leave the computer");

    // The desktop already had a clone of one of them, under another name.
    desktop.save_repository("mine", "my-app", "https://github.com/Fran/app", "/home/desk/app").await;
    desktop.sync().await;
    let names = desktop.stores().repositories.read(|file| file.repositories.iter().map(|repository| repository.name.clone()).collect::<Vec<_>>()).unwrap();
    assert_eq!(names, ["app", "site", "my-app"]);
    assert_eq!(desktop.repository_path("r2"), None, "not on this computer");
    let pairs: Vec<(String, String)> = desktop.engine.view().unwrap().duplicates.into_iter().map(|duplicate| (duplicate.local, duplicate.remote)).collect();
    assert_eq!(pairs, [("repository:mine".to_string(), "repository:r1".to_string())]);

    desktop.engine.settle_duplicates(None, true).await.unwrap();
    desktop.sync().await;
    assert_eq!(desktop.repository_path("r1").as_deref(), Some("/home/desk/app"));
    assert_eq!(desktop.repository_path("mine"), None);
    assert_eq!(cloud.live(), ["repository:r1", "repository:r2"]);

    // Removed on one computer, only the record goes on the other.
    laptop.stores().repositories.update(|file| {
        file.repositories.retain(|repository| repository.id != "r1");
        Ok(())
    }).unwrap();
    laptop.noticed().await;
    laptop.sync().await;
    desktop.sync().await;
    assert_eq!(desktop.repository_path("r1"), None);
    assert!(desktop.stores().repositories.read(|file| file.repositories.iter().all(|repository| repository.id != "r1")).unwrap());
}
