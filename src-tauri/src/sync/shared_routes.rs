//! The category defaults as synced items, with clouds named by identity. The settings route stays per computer.
//! Categories added after 0.4.1 go in `routes:git`, since 0.4.1 drops names it doesn't know from `routes:categories`
//! and the next change there would stop them syncing everywhere.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::items::Item;
use super::state::{Category, SyncFile, Target};

pub const KEY: &str = "routes:categories";
pub const GIT_KEY: &str = "routes:git";

pub fn is_routes(key: &str) -> bool {
    key == KEY || key == GIT_KEY
}

fn in_git_item(category: Category) -> bool {
    matches!(category, Category::Repositories | Category::GitAccounts)
}

fn shared_in(key: &str, category: Category) -> bool {
    category != Category::Settings && (key == GIT_KEY) == in_git_item(category)
}

fn name(category: Category) -> Option<String> {
    serde_json::to_value(category).ok()?.as_str().map(str::to_string)
}

fn unknown(file: &SyncFile, key: &str) -> BTreeMap<String, Value> {
    if key == GIT_KEY { file.unknown_git_routes.clone() } else { file.unknown_routes.clone() }
}

fn set_unknown(file: &mut SyncFile, key: &str, names: BTreeMap<String, Value>) {
    if key == GIT_KEY {
        file.unknown_git_routes = names;
    } else {
        file.unknown_routes = names;
    }
}

fn routes_item(file: &SyncFile, key: &str, label: &str) -> Item {
    let mut content: Map<String, Value> = unknown(file, key).into_iter().collect();
    for category in Category::ALL.into_iter().filter(|category| shared_in(key, *category)) {
        let value = match file.routes.categories.get(&category) {
            Some(Target::Cloud(id)) => file.cloud(id).map(|cloud| json!({ "cloud": cloud.identity })),
            Some(Target::WithItem) => Some(json!("withItem")),
            Some(Target::Local) | None => None,
        };
        let value = value.or_else(|| file.waiting_routes.get(&category).map(|identity| json!({ "cloud": identity })));
        if let (Some(name), Some(value)) = (name(category), value) {
            content.insert(name, value);
        }
    }
    Item {
        key: key.to_string(),
        category: Category::Settings,
        group: None,
        owner: None,
        pinned: None,
        label: label.to_string(),
        content: Value::Object(content),
    }
}

pub fn items(file: &SyncFile) -> [Item; 2] {
    [routes_item(file, KEY, "Where things sync"), routes_item(file, GIT_KEY, "Where git things sync")]
}

/// Takes the defaults from another computer. A category the item holds and doesn't name stops syncing here too.
pub fn apply(file: &mut SyncFile, key: &str, content: &Value) {
    for category in Category::ALL.into_iter().filter(|category| shared_in(key, *category)) {
        file.routes.categories.remove(&category);
        file.waiting_routes.remove(&category);
        if let Some(value) = name(category).and_then(|name| content.get(&name)) {
            set(file, category, value);
        }
    }
    let names = content.as_object().into_iter().flatten();
    let unknown = names.filter(|(name, _)| named(name).is_none()).map(|(name, value)| (name.clone(), value.clone())).collect();
    set_unknown(file, key, unknown);
}

fn named(name: &str) -> Option<Category> {
    serde_json::from_value(Value::String(name.to_string())).ok()
}

fn set(file: &mut SyncFile, category: Category, value: &Value) {
    if value.as_str() == Some("withItem") {
        if category.is_secret() {
            file.routes.categories.insert(category, Target::WithItem);
        }
        return;
    }
    let Some(identity) = value.get("cloud").and_then(Value::as_str) else {
        return;
    };
    match file.cloud_by_identity(identity).map(|cloud| cloud.id.clone()) {
        Some(id) => {
            file.routes.categories.insert(category, Target::Cloud(id));
        }
        None => {
            file.waiting_routes.insert(category, identity.to_string());
        }
    }
}

/// After an update: defaults that waited for a version that knows their category.
pub fn learn(file: &mut SyncFile) {
    for key in [KEY, GIT_KEY] {
        let mut kept = BTreeMap::new();
        for (name, value) in unknown(file, key) {
            match named(&name) {
                Some(category) if shared_in(key, category) => set(file, category, &value),
                Some(_) => {}
                None => {
                    kept.insert(name, value);
                }
            }
        }
        set_unknown(file, key, kept);
    }
}

/// A cloud signed into here picks up the defaults that were waiting for it.
pub fn resolve_waiting(file: &mut SyncFile) {
    let waiting = std::mem::take(&mut file.waiting_routes);
    for (category, identity) in waiting {
        match file.cloud_by_identity(&identity).map(|cloud| cloud.id.clone()) {
            Some(id) => {
                file.routes.categories.insert(category, Target::Cloud(id));
            }
            None => {
                file.waiting_routes.insert(category, identity);
            }
        }
    }
}

/// Removing a cloud here keeps the defaults that point at it, so other computers keep using them.
pub fn keep_waiting(file: &mut SyncFile, cloud_id: &str) {
    let Some(identity) = file.cloud(cloud_id).map(|cloud| cloud.identity.clone()) else {
        return;
    };
    let target = Target::Cloud(cloud_id.to_string());
    for (category, _) in file.routes.categories.iter().filter(|(category, route)| **route == target && **category != Category::Settings) {
        file.waiting_routes.insert(*category, identity.clone());
    }
}
