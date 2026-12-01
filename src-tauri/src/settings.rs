use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

use crate::error::AppResult;
use crate::json_store::JsonStore;

/// Settings with a fixed set of parts. `homeLayout` isn't one, its parts depend on the panels in it.
const GROUPS: [&str; 4] = ["features", "format", "terminal", "vpn"];

/// App preferences. The shape belongs to the frontend, Rust only stores it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsFile {
    pub settings: Option<Value>,
}

impl SettingsFile {
    /// The frontend only sends settings it knows. One a newer Fran synced here is kept, or sync would take it as deleted.
    pub fn save(&mut self, mut settings: Value) {
        if let Some(current) = &self.settings {
            keep_unsent(current, &mut settings);
            for group in GROUPS {
                if let (Some(current), Some(sent)) = (current.get(group), settings.get_mut(group)) {
                    keep_unsent(current, sent);
                }
            }
        }
        self.settings = Some(settings);
    }
}

fn keep_unsent(current: &Value, sent: &mut Value) {
    let (Some(current), Some(sent)) = (current.as_object(), sent.as_object_mut()) else {
        return;
    };
    for (name, value) in current {
        if !sent.contains_key(name) {
            sent.insert(name.clone(), value.clone());
        }
    }
}

pub type SettingsStore = JsonStore<SettingsFile>;

#[tauri::command]
pub async fn get_settings(store: State<'_, Arc<SettingsStore>>) -> AppResult<Option<Value>> {
    store.read(|file| file.settings.clone())
}

#[tauri::command]
pub async fn set_settings(store: State<'_, Arc<SettingsStore>>, settings: Value) -> AppResult<()> {
    store.update(move |file| {
        file.save(settings);
        Ok(())
    })
}
