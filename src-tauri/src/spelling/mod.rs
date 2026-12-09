//! Spelling suggestions from the OS spell checker, the one the webview underlines words with.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;
#[cfg(windows)]
use windows as os;

const SHOWN: usize = 6;

/// None when the word is spelled right or there's no checker for the language.
#[tauri::command]
pub fn spelling_suggestions(word: String) -> Option<Vec<String>> {
    let mut found = os::suggestions(&word)?;
    found.truncate(SHOWN);
    Some(found)
}

#[tauri::command]
pub fn spelling_add(word: String) {
    os::add(&word);
}
