//! Editors a changed file opens in: the ones found on this computer and the ones added by hand. Which one is used is
//! kept in `git_local.json`, since programs differ per computer.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::State;

use super::files::inside;
use super::manager::GitManager;
use crate::error::{AppError, AppResult};
use crate::git_store::{GitLocalStore, path_of};

pub(super) const CUSTOM_PREFIX: &str = "custom-";
const NO_FOLDERS: [&str; 2] = ["gedit", "gnome-text-editor"];

/// How an editor is told the line to open at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    /// `--goto file:12`, the editors built on VS Code.
    Goto,
    /// `file:12`
    Colon,
    /// `--line 12 file`
    LineFlag,
    /// `+12 file`
    Plus,
    /// `-n12 file`
    NotepadPlusPlus,
}

struct Known {
    id: &'static str,
    name: &'static str,
    style: Style,
    /// Under an environment variable's folder.
    windows: &'static [(&'static str, &'static str)],
    /// Inside a bundle in /Applications or ~/Applications.
    mac: &'static [&'static str],
    /// Looked for on PATH, with `.cmd` or `.exe` on Windows.
    names: &'static [&'static str],
}

const KNOWN: &[Known] = &[
    Known {
        id: "vscode",
        name: "Visual Studio Code",
        style: Style::Goto,
        windows: &[("LOCALAPPDATA", r"Programs\Microsoft VS Code\bin\code.cmd"), ("ProgramFiles", r"Microsoft VS Code\bin\code.cmd")],
        mac: &["Visual Studio Code.app/Contents/Resources/app/bin/code"],
        names: &["code", "com.visualstudio.code"],
    },
    Known {
        id: "vscode-insiders",
        name: "Visual Studio Code Insiders",
        style: Style::Goto,
        windows: &[("LOCALAPPDATA", r"Programs\Microsoft VS Code Insiders\bin\code-insiders.cmd"), ("ProgramFiles", r"Microsoft VS Code Insiders\bin\code-insiders.cmd")],
        mac: &["Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders", "Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code"],
        names: &["code-insiders"],
    },
    Known {
        id: "cursor",
        name: "Cursor",
        style: Style::Goto,
        windows: &[("LOCALAPPDATA", r"Programs\cursor\resources\app\bin\cursor.cmd")],
        mac: &["Cursor.app/Contents/Resources/app/bin/cursor"],
        names: &["cursor"],
    },
    Known {
        id: "windsurf",
        name: "Windsurf",
        style: Style::Goto,
        windows: &[("LOCALAPPDATA", r"Programs\Windsurf\bin\windsurf.cmd")],
        mac: &["Windsurf.app/Contents/Resources/app/bin/windsurf"],
        names: &["windsurf"],
    },
    Known {
        id: "vscodium",
        name: "VSCodium",
        style: Style::Goto,
        windows: &[("LOCALAPPDATA", r"Programs\VSCodium\bin\codium.cmd"), ("ProgramFiles", r"VSCodium\bin\codium.cmd")],
        mac: &["VSCodium.app/Contents/Resources/app/bin/codium"],
        names: &["codium", "com.vscodium.codium"],
    },
    Known {
        id: "zed",
        name: "Zed",
        style: Style::Colon,
        windows: &[("LOCALAPPDATA", r"Programs\Zed\bin\zed.exe")],
        mac: &["Zed.app/Contents/MacOS/cli"],
        names: &["zed", "zeditor", "dev.zed.Zed"],
    },
    Known {
        id: "sublime",
        name: "Sublime Text",
        style: Style::Colon,
        windows: &[("ProgramFiles", r"Sublime Text\subl.exe"), ("ProgramFiles", r"Sublime Text 3\subl.exe")],
        mac: &["Sublime Text.app/Contents/SharedSupport/bin/subl"],
        names: &["subl"],
    },
    Known {
        id: "notepad-plus-plus",
        name: "Notepad++",
        style: Style::NotepadPlusPlus,
        windows: &[("ProgramFiles", r"Notepad++\notepad++.exe"), ("ProgramFiles(x86)", r"Notepad++\notepad++.exe")],
        mac: &[],
        names: &[],
    },
    Known { id: "bbedit", name: "BBEdit", style: Style::Plus, windows: &[], mac: &["BBEdit.app/Contents/Helpers/bbedit_tool"], names: &[] },
    Known { id: "textmate", name: "TextMate", style: Style::LineFlag, windows: &[], mac: &["TextMate.app/Contents/MacOS/mate"], names: &[] },
    Known { id: "kate", name: "Kate", style: Style::LineFlag, windows: &[("ProgramFiles", r"Kate\bin\kate.exe")], mac: &[], names: &["kate"] },
    Known { id: "gedit", name: "gedit", style: Style::Plus, windows: &[], mac: &[], names: &["gedit"] },
    Known { id: "gnome-text-editor", name: "Text Editor", style: Style::Plus, windows: &[], mac: &[], names: &["gnome-text-editor"] },
];

/// JetBrains IDEs, by launcher name. Their folders carry the version, so they're looked for by what's inside.
const JETBRAINS: &[(&str, &str)] = &[
    ("idea", "IntelliJ IDEA"),
    ("webstorm", "WebStorm"),
    ("pycharm", "PyCharm"),
    ("goland", "GoLand"),
    ("rider", "Rider"),
    ("clion", "CLion"),
    ("rustrover", "RustRover"),
    ("phpstorm", "PhpStorm"),
    ("rubymine", "RubyMine"),
];

#[derive(Debug, Clone)]
struct Found {
    id: String,
    name: String,
    program: PathBuf,
    style: Style,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEditor {
    pub id: String,
    pub name: String,
    pub program: String,
    /// Split at spaces, quotes keep spaces in. `{path}` and `{line}` are filled in.
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorView {
    pub id: String,
    pub name: String,
    /// Where it was found, for telling two apart.
    pub program: String,
    pub opens_folders: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorList {
    pub found: Vec<EditorView>,
    pub custom: Vec<CustomEditor>,
    /// The one picked in Settings, even when it's gone. None opens the first one found.
    pub chosen: Option<String>,
    /// Each repository's own choice, by repository id.
    pub repositories: HashMap<String, String>,
}

pub(super) fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).filter(|dir| dir.is_absolute()).collect()).unwrap_or_default();
    if cfg!(target_os = "linux") {
        dirs.push(PathBuf::from("/var/lib/flatpak/exports/bin"));
        dirs.push(PathBuf::from("/snap/bin"));
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/share/flatpak/exports/bin"));
            dirs.push(home.join(".local/share/JetBrains/Toolbox/scripts"));
        }
    }
    dirs
}

pub(super) fn on_path(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { vec![format!("{name}.cmd"), format!("{name}.exe")] } else { vec![name.to_string()] };
    dirs.iter().flat_map(|dir| names.iter().map(move |name| dir.join(name))).find(|path| path.is_file())
}

pub(super) fn app_folders() -> Vec<PathBuf> {
    let mut folders = vec![PathBuf::from("/Applications")];
    if let Some(home) = dirs::home_dir() {
        folders.push(home.join("Applications"));
    }
    folders
}

fn find_known(known: &Known, dirs: &[PathBuf]) -> Option<PathBuf> {
    if cfg!(windows) {
        let under = known.windows.iter().filter_map(|(variable, rest)| std::env::var_os(variable).map(|dir| PathBuf::from(dir).join(rest)));
        if let Some(path) = under.into_iter().find(|path| path.is_file()) {
            return Some(path);
        }
    }
    if cfg!(target_os = "macos")
        && let Some(path) = app_folders().iter().flat_map(|folder| known.mac.iter().map(move |inner| folder.join(inner))).find(|path| path.is_file())
    {
        return Some(path);
    }
    known.names.iter().find_map(|name| on_path(dirs, name))
}

/// The newest of each IDE, from the folders it installs to and PATH.
fn find_jetbrains(dirs: &[PathBuf]) -> Vec<Found> {
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        places.extend(std::env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("JetBrains")));
        places.extend(std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs")));
    }
    if cfg!(target_os = "macos") {
        places.extend(app_folders());
    }
    let mut folders: Vec<PathBuf> = places.iter().filter_map(|place| std::fs::read_dir(place).ok()).flatten().flatten().map(|entry| entry.path()).collect();
    folders.sort_by(|a, b| b.cmp(a));
    JETBRAINS
        .iter()
        .filter_map(|(launcher, name)| {
            let inside = |folder: &PathBuf| {
                if cfg!(windows) {
                    Some(folder.join("bin").join(format!("{launcher}64.exe")))
                } else if cfg!(target_os = "macos") {
                    Some(folder.join("Contents/MacOS").join(launcher))
                } else {
                    None
                }
            };
            let program = folders.iter().filter_map(inside).find(|path| path.is_file()).or_else(|| on_path(dirs, launcher))?;
            Some(Found { id: format!("jetbrains-{launcher}"), name: name.to_string(), program, style: Style::LineFlag })
        })
        .collect()
}

fn find_all() -> Vec<Found> {
    let dirs = search_dirs();
    let mut found: Vec<Found> = KNOWN
        .iter()
        .filter_map(|known| find_known(known, &dirs).map(|program| Found { id: known.id.to_string(), name: known.name.to_string(), program, style: known.style }))
        .collect();
    found.extend(find_jetbrains(&dirs));
    found
}

fn arguments(style: Style, path: &Path, line: u32) -> Vec<OsString> {
    let path = path.as_os_str().to_owned();
    let with_line = |separator: &str| {
        let mut joined = path.clone();
        joined.push(format!("{separator}{line}"));
        joined
    };
    match style {
        Style::Goto => vec!["--goto".into(), with_line(":")],
        Style::Colon => vec![with_line(":")],
        Style::LineFlag => vec!["--line".into(), line.to_string().into(), path],
        Style::Plus => vec![format!("+{line}").into(), path],
        Style::NotepadPlusPlus => vec![format!("-n{line}").into(), path],
    }
}

/// Words split at spaces, with double quotes keeping spaces inside one.
pub(super) fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in text.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            space if space.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            other => {
                word.push(other);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// A custom editor's words with the file filled in. Without `{path}` the file goes last.
fn custom_arguments(template: &str, path: &Path, line: u32) -> Vec<OsString> {
    filled_words(split_words(template), path, line)
}

fn filled_words(words: Vec<String>, path: &Path, line: u32) -> Vec<OsString> {
    let path_text = path.to_string_lossy();
    let names_path = words.iter().any(|word| word.contains("{path}"));
    let mut filled: Vec<OsString> = words.iter().map(|word| word.replace("{path}", &path_text).replace("{line}", &line.to_string()).into()).collect();
    if !names_path {
        filled.push(path.as_os_str().to_owned());
    }
    filled
}

/// A custom editor's words for a folder: `{line}` goes, with what only makes sense with it (`--line`, `:` before it).
fn custom_folder_arguments(template: &str, path: &Path) -> Vec<OsString> {
    let words = split_words(template);
    let mut kept: Vec<String> = Vec::new();
    for word in words {
        if word.contains("{line}") && !word.contains("{path}") {
            if kept.last().is_some_and(|flag| flag.starts_with('-') && !flag.contains('{')) {
                kept.pop();
            }
            continue;
        }
        let without_line = ["{path}:{line}", "{path}#{line}", "{path}@{line}"].iter().fold(word, |word, joined| word.replace(joined, "{path}"));
        kept.push(without_line);
    }
    filled_words(kept, path, 1)
}

fn launch(program: &Path, arguments: Vec<OsString>) -> AppResult<()> {
    let mut command = Command::new(program);
    command.args(arguments).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Not the repository, whose files a launcher script could pick up.
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| AppError::general(format!("Couldn't start {}: {error}", program.display())))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

enum Picked {
    Found(Found),
    Custom(CustomEditor),
}

/// The repository's own choice, then the one picked in Settings, then the first one found. A choice that's gone is
/// passed over.
fn pick(local: &GitLocalStore, repository: Option<&str>) -> AppResult<Picked> {
    let (chosen, custom, own) = local.read(|file| (file.editor.clone(), file.custom_editors.clone(), repository.and_then(|id| file.repository_editors.get(id).cloned())))?;
    let found = find_all();
    let resolve = |id: &str| -> Option<Picked> {
        if id.starts_with(CUSTOM_PREFIX) {
            custom.iter().find(|editor| editor.id == id).cloned().map(Picked::Custom)
        } else {
            found.iter().find(|editor| editor.id == id).cloned().map(Picked::Found)
        }
    };
    own.as_deref()
        .and_then(resolve)
        .or_else(|| chosen.as_deref().and_then(resolve))
        .or_else(|| found.first().cloned().map(Picked::Found))
        .ok_or_else(|| AppError::not_found("No editor was found on this computer. Add one in Settings > Git."))
}

fn exists(local: &GitLocalStore, id: &str) -> AppResult<bool> {
    if id.starts_with(CUSTOM_PREFIX) {
        return local.read(|file| file.custom_editors.iter().any(|editor| editor.id == id));
    }
    Ok(find_all().iter().any(|editor| editor.id == id))
}

#[tauri::command]
pub async fn git_editors(local: State<'_, Arc<GitLocalStore>>) -> AppResult<EditorList> {
    let found = tauri::async_runtime::spawn_blocking(find_all).await.map_err(|error| AppError::general(error.to_string()))?;
    let found = found
        .into_iter()
        .map(|editor| EditorView { opens_folders: !NO_FOLDERS.contains(&editor.id.as_str()), id: editor.id, name: editor.name, program: editor.program.to_string_lossy().into_owned() })
        .collect();
    local.read(|file| EditorList { found, custom: file.custom_editors.clone(), chosen: file.editor.clone(), repositories: file.repository_editors.clone() })
}

/// None goes back to the first one found.
#[tauri::command]
pub async fn git_set_editor(local: State<'_, Arc<GitLocalStore>>, editor: Option<String>) -> AppResult<()> {
    if let Some(id) = &editor
        && !exists(&local, id)?
    {
        return Err(AppError::not_found("That editor isn't on this computer anymore"));
    }
    local.update(move |file| {
        file.editor = editor;
        Ok(())
    })
}

/// None follows the editor picked in Settings.
#[tauri::command]
pub async fn git_set_repository_editor(local: State<'_, Arc<GitLocalStore>>, repository: String, editor: Option<String>) -> AppResult<()> {
    if let Some(id) = &editor
        && !exists(&local, id)?
    {
        return Err(AppError::not_found("That editor isn't on this computer anymore"));
    }
    local.update(move |file| {
        match editor {
            Some(id) => file.repository_editors.insert(repository, id),
            None => file.repository_editors.remove(&repository),
        };
        Ok(())
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEditorDraft {
    /// None adds a new one.
    pub id: Option<String>,
    pub name: String,
    pub program: String,
    pub arguments: String,
}

#[tauri::command]
pub async fn git_save_custom_editor(local: State<'_, Arc<GitLocalStore>>, editor: CustomEditorDraft) -> AppResult<CustomEditor> {
    let name = editor.name.trim().to_string();
    let program = editor.program.trim().trim_matches('"').to_string();
    if name.is_empty() {
        return Err(AppError::general("Give the editor a name"));
    }
    if !Path::new(&program).is_absolute() || !Path::new(&program).is_file() {
        return Err(AppError::not_found(format!("{program} isn't a program on this computer. Give its full path.")));
    }
    let arguments = if editor.arguments.trim().is_empty() { "{path}".to_string() } else { editor.arguments.trim().to_string() };
    let saved = CustomEditor { id: editor.id.unwrap_or_else(|| format!("{CUSTOM_PREFIX}{}", uuid::Uuid::new_v4())), name, program, arguments };
    let kept = saved.clone();
    local.update(move |file| {
        match file.custom_editors.iter_mut().find(|editor| editor.id == kept.id) {
            Some(existing) => *existing = kept,
            None => file.custom_editors.push(kept),
        }
        Ok(())
    })?;
    Ok(saved)
}

/// Repositories that used it go back to the editor picked in Settings.
#[tauri::command]
pub async fn git_remove_custom_editor(local: State<'_, Arc<GitLocalStore>>, id: String) -> AppResult<()> {
    local.update(move |file| {
        file.custom_editors.retain(|editor| editor.id != id);
        if file.editor.as_deref() == Some(id.as_str()) {
            file.editor = None;
        }
        file.repository_editors.retain(|_, editor| *editor != id);
        Ok(())
    })
}

fn folder_arguments(style: Style, path: &Path) -> Vec<OsString> {
    match style {
        Style::NotepadPlusPlus => vec!["-openFoldersAsWorkspace".into(), path.as_os_str().to_owned()],
        _ => vec![path.as_os_str().to_owned()],
    }
}

async fn open_with_editor(local: Arc<GitLocalStore>, repository: Option<String>, full: PathBuf, line: u32) -> AppResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let folder = full.is_dir();
        match pick(&local, repository.as_deref())? {
            Picked::Found(editor) if folder && NO_FOLDERS.contains(&editor.id.as_str()) => Err(AppError::general(format!("{} can't open folders", editor.name))),
            Picked::Found(editor) if folder => launch(&editor.program, folder_arguments(editor.style, &full)),
            Picked::Found(editor) => launch(&editor.program, arguments(editor.style, &full, line)),
            Picked::Custom(editor) if folder => launch(Path::new(&editor.program), custom_folder_arguments(&editor.arguments, &full)),
            Picked::Custom(editor) => launch(Path::new(&editor.program), custom_arguments(&editor.arguments, &full, line)),
        }
    })
    .await
    .map_err(|error| AppError::general(error.to_string()))?
}

/// Opens a file or folder of the checkout, a file at `line` (counted from 1) or at its start. An empty path is the
/// checkout's own folder.
#[tauri::command]
pub async fn git_open_in_editor(
    manager: State<'_, Arc<GitManager>>,
    local: State<'_, Arc<GitLocalStore>>,
    checkout: String,
    repository: Option<String>,
    path: String,
    line: Option<u32>,
) -> AppResult<()> {
    let repo = manager.get(&checkout)?;
    let root = repo.checkout().root();
    super::files::here_only(root)?;
    let trimmed = path.trim_end_matches('/');
    // Rebuilt from its parts, so Windows gets backslashes all the way and not `C:\repo\src/main.rs`.
    let full: PathBuf = if trimmed.is_empty() { root.to_path_buf() } else { inside(root, trimmed)?.components().collect() };
    if !full.exists() {
        return Err(AppError::not_found(format!("{path} isn't in the folder anymore")));
    }
    open_with_editor(local.inner().clone(), repository, full, line.unwrap_or(1).max(1)).await
}

/// Opens a saved repository's folder, whether it's open in a tab or not.
#[tauri::command]
pub async fn git_open_repository_in_editor(local: State<'_, Arc<GitLocalStore>>, repository: String) -> AppResult<()> {
    let full = path_of(&local, &repository)?;
    super::files::here_only(&full)?;
    if !full.is_dir() {
        return Err(AppError::not_found(format!("{} isn't there anymore", full.display())));
    }
    open_with_editor(local.inner().clone(), Some(repository), full, 1).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_keep_a_program_path_with_spaces_in_one_word() {
        let words = split_words(r#"-w "C:\Program Files\Tool\x.exe" {path}"#);
        assert_eq!(words, vec!["-w", r"C:\Program Files\Tool\x.exe", "{path}"]);
    }

    #[test]
    fn a_custom_editor_gets_the_file_and_line_where_its_arguments_say() {
        let path = Path::new("/repo/src/main file.rs");
        assert_eq!(custom_arguments("+{line} {path}", path, 12), vec![OsString::from("+12"), OsString::from("/repo/src/main file.rs")]);
        assert_eq!(custom_arguments("--goto {path}:{line}", path, 3), vec![OsString::from("--goto"), OsString::from("/repo/src/main file.rs:3")]);
    }

    #[test]
    fn a_folder_gets_a_custom_editors_words_without_the_line() {
        let folder = Path::new("/repo/src");
        assert_eq!(custom_folder_arguments("--goto {path}:{line}", folder), vec![OsString::from("--goto"), OsString::from("/repo/src")]);
        assert_eq!(custom_folder_arguments("\"C:\\Tools\\open.js\" --line {line} {path}", folder), vec![OsString::from("C:\\Tools\\open.js"), OsString::from("/repo/src")]);
        assert_eq!(custom_folder_arguments("+{line} {path}", folder), vec![OsString::from("/repo/src")]);
    }

    #[test]
    fn arguments_without_the_path_still_open_the_file() {
        let path = Path::new("/repo/a.txt");
        assert_eq!(custom_arguments("--new-window", path, 1), vec![OsString::from("--new-window"), OsString::from("/repo/a.txt")]);
    }
}
