//! Terminals a repository's folder opens in: the ones found on this computer and the ones added by hand. Which one is
//! used is kept in `git_local.json`, like the editor, since programs differ per computer.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::State;

use super::editors::{CUSTOM_PREFIX, app_folders, on_path, search_dirs, split_words};
use super::manager::GitManager;
use super::settings::folder_of;
use crate::error::{AppError, AppResult};
use crate::git_store::GitLocalStore;

/// What a terminal is started with. Every one also starts in the folder, so those with no way to name it still open
/// there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Launch {
    /// The program with these words, `{path}` filled in.
    Words(&'static [&'static str]),
    /// A macOS app through `open -a`, with the folder.
    MacApp,
    /// A macOS app through `open -na` with these words after `--args`.
    MacAppArgs(&'static [&'static str]),
}

struct Known {
    id: &'static str,
    name: &'static str,
    /// Under an environment variable's folder.
    windows: &'static [(&'static str, &'static str)],
    /// App bundles in /Applications, ~/Applications or /System/Applications.
    mac: &'static [&'static str],
    /// Looked for on PATH, with `.cmd` or `.exe` on Windows.
    names: &'static [&'static str],
    launch: Launch,
    /// A console program, which needs a console of its own on Windows.
    console: bool,
}

const NONE: Launch = Launch::Words(&[]);

const KNOWN: &[Known] = &[
    Known { id: "windows-terminal", name: "Windows Terminal", windows: &[("LOCALAPPDATA", r"Microsoft\WindowsApps\wt.exe")], mac: &[], names: &[], launch: Launch::Words(&["-d", "{path}"]), console: false },
    Known { id: "pwsh", name: "PowerShell", windows: &[("ProgramFiles", r"PowerShell\7\pwsh.exe")], mac: &[], names: &[], launch: NONE, console: true },
    Known { id: "windows-powershell", name: "Windows PowerShell", windows: &[("SystemRoot", r"System32\WindowsPowerShell\v1.0\powershell.exe")], mac: &[], names: &[], launch: NONE, console: true },
    Known { id: "cmd", name: "Command Prompt", windows: &[("SystemRoot", r"System32\cmd.exe")], mac: &[], names: &[], launch: NONE, console: true },
    Known {
        id: "git-bash",
        name: "Git Bash",
        windows: &[("ProgramFiles", r"Git\git-bash.exe"), ("LOCALAPPDATA", r"Programs\Git\git-bash.exe")],
        mac: &[],
        names: &[],
        launch: Launch::Words(&["--cd={path}"]),
        console: false,
    },
    Known { id: "terminal", name: "Terminal", windows: &[], mac: &["Utilities/Terminal.app"], names: &[], launch: Launch::MacApp, console: false },
    Known { id: "iterm", name: "iTerm", windows: &[], mac: &["iTerm.app"], names: &[], launch: Launch::MacApp, console: false },
    Known { id: "warp", name: "Warp", windows: &[], mac: &["Warp.app"], names: &[], launch: Launch::MacApp, console: false },
    Known { id: "ghostty", name: "Ghostty", windows: &[], mac: &["Ghostty.app"], names: &["ghostty"], launch: Launch::MacAppArgs(&["--working-directory={path}"]), console: false },
    // The desktop's own choice, through the spec's launcher or Debian's alternatives.
    Known { id: "desktop", name: "Default terminal", windows: &[], mac: &[], names: &["xdg-terminal-exec", "x-terminal-emulator"], launch: NONE, console: false },
    Known { id: "gnome-terminal", name: "GNOME Terminal", windows: &[], mac: &[], names: &["gnome-terminal"], launch: Launch::Words(&["--working-directory={path}"]), console: false },
    Known { id: "konsole", name: "Konsole", windows: &[], mac: &[], names: &["konsole", "org.kde.konsole"], launch: Launch::Words(&["--workdir", "{path}"]), console: false },
    Known { id: "ptyxis", name: "Ptyxis", windows: &[], mac: &[], names: &["ptyxis", "app.devsuite.Ptyxis"], launch: Launch::Words(&["--new-window", "--working-directory={path}"]), console: false },
    Known { id: "alacritty", name: "Alacritty", windows: &[], mac: &[], names: &["alacritty"], launch: Launch::Words(&["--working-directory", "{path}"]), console: false },
    Known { id: "kitty", name: "kitty", windows: &[], mac: &[], names: &["kitty"], launch: Launch::Words(&["--directory", "{path}"]), console: false },
    Known { id: "wezterm", name: "WezTerm", windows: &[], mac: &[], names: &["wezterm"], launch: Launch::Words(&["start", "--cwd", "{path}"]), console: false },
    Known { id: "xterm", name: "xterm", windows: &[], mac: &[], names: &["xterm"], launch: NONE, console: false },
];

#[derive(Debug, Clone)]
struct Found {
    known: &'static Known,
    /// The program, or on macOS the app bundle.
    program: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomTerminal {
    pub id: String,
    pub name: String,
    pub program: String,
    /// Split at spaces, quotes keep spaces in. `{path}` is filled in.
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalView {
    pub id: String,
    pub name: String,
    pub program: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalList {
    pub found: Vec<TerminalView>,
    pub custom: Vec<CustomTerminal>,
    /// The one picked in Settings, even when it's gone. None opens the first one found.
    pub chosen: Option<String>,
    /// Each repository's own choice, by repository id.
    pub repositories: HashMap<String, String>,
}

impl std::fmt::Debug for Known {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.id)
    }
}

/// Windows' app aliases like `wt.exe` are links the file system can't read, so only their entry is checked.
fn there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn find_known(known: &'static Known, dirs: &[PathBuf]) -> Option<PathBuf> {
    if cfg!(windows) {
        let under = known.windows.iter().filter_map(|(variable, rest)| std::env::var_os(variable).map(|dir| PathBuf::from(dir).join(rest)));
        if let Some(path) = under.into_iter().find(|path| there(path)) {
            return Some(path);
        }
        if known.id == "pwsh" {
            return on_path(dirs, "pwsh");
        }
        return None;
    }
    if cfg!(target_os = "macos") {
        let mut folders = app_folders();
        folders.push(PathBuf::from("/System/Applications"));
        if let Some(path) = folders.iter().flat_map(|folder| known.mac.iter().map(move |bundle| folder.join(bundle))).find(|path| path.is_dir()) {
            return Some(path);
        }
        return None;
    }
    known.names.iter().find_map(|name| on_path(dirs, name))
}

fn find_all() -> Vec<Found> {
    let dirs = search_dirs();
    KNOWN.iter().filter_map(|known| find_known(known, &dirs).map(|program| Found { known, program })).collect()
}

/// Windows Terminal reads `;` as the start of another command.
fn path_word(id: &str, folder: &Path) -> String {
    let text = folder.to_string_lossy().into_owned();
    if id == "windows-terminal" { text.replace(';', "\\;") } else { text }
}

fn filled(words: &[&str], path: &str) -> Vec<OsString> {
    words.iter().map(|word| word.replace("{path}", path).into()).collect()
}

/// The program to start and its words.
fn command_for(found: &Found, folder: &Path) -> (PathBuf, Vec<OsString>, bool) {
    let path = path_word(found.known.id, folder);
    match found.known.launch {
        Launch::Words(words) => (found.program.clone(), filled(words, &path), found.known.console),
        Launch::MacApp => (PathBuf::from("/usr/bin/open"), vec!["-a".into(), found.program.clone().into(), folder.as_os_str().to_owned()], false),
        Launch::MacAppArgs(words) => {
            let mut arguments: Vec<OsString> = vec!["-na".into(), found.program.clone().into(), "--args".into()];
            arguments.extend(filled(words, &path));
            (PathBuf::from("/usr/bin/open"), arguments, false)
        }
    }
}

/// A custom terminal's words with `{path}` filled in. Nothing is added without it, since a terminal would take a
/// path at the end as a program to run.
fn custom_arguments(template: &str, folder: &Path) -> Vec<OsString> {
    let path = folder.to_string_lossy();
    split_words(template).into_iter().map(|word| word.replace("{path}", &path).into()).collect()
}

fn launch(program: &Path, arguments: Vec<OsString>, folder: &Path, console: bool) -> AppResult<()> {
    #[cfg(windows)]
    if console {
        return launch_console(program, folder);
    }
    #[cfg(not(windows))]
    let _ = console;
    let mut command = Command::new(program);
    command.args(arguments).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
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

/// A console program in a console of its own. Started without std's handles, since Fran has no console and a
/// program handed its empty streams exits at once.
#[cfg(windows)]
fn launch_console(program: &Path, folder: &Path) -> AppResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{CREATE_NEW_CONSOLE, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};
    use windows::core::{PCWSTR, PWSTR};

    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let application = wide(program.as_os_str());
    let mut line = wide(std::ffi::OsStr::new(&format!("\"{}\"", program.display())));
    let directory = wide(folder.as_os_str());
    let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: every pointer is to a NUL-ended buffer that lives until the call returns.
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE,
            None,
            PCWSTR(directory.as_ptr()),
            &startup,
            &mut started,
        )
    }
    .map_err(|error| AppError::general(format!("Couldn't start {}: {error}", program.display())))?;
    // SAFETY: both handles were just returned and are closed once.
    unsafe {
        let _ = CloseHandle(started.hThread);
        let _ = CloseHandle(started.hProcess);
    }
    Ok(())
}

enum Picked {
    Found(Found),
    Custom(CustomTerminal),
}

/// The repository's own choice, then the one picked in Settings, then the first one found. A choice that's gone is
/// passed over.
fn pick(local: &GitLocalStore, repository: Option<&str>) -> AppResult<Picked> {
    let (chosen, custom, own) = local.read(|file| (file.terminal.clone(), file.custom_terminals.clone(), repository.and_then(|id| file.repository_terminals.get(id).cloned())))?;
    let found = find_all();
    let resolve = |id: &str| -> Option<Picked> {
        if id.starts_with(CUSTOM_PREFIX) {
            custom.iter().find(|terminal| terminal.id == id).cloned().map(Picked::Custom)
        } else {
            found.iter().find(|terminal| terminal.known.id == id).cloned().map(Picked::Found)
        }
    };
    own.as_deref()
        .and_then(resolve)
        .or_else(|| chosen.as_deref().and_then(resolve))
        .or_else(|| found.first().cloned().map(Picked::Found))
        .ok_or_else(|| AppError::not_found("No terminal was found on this computer. Add one in Settings > Git."))
}

fn exists(local: &GitLocalStore, id: &str) -> AppResult<bool> {
    if id.starts_with(CUSTOM_PREFIX) {
        return local.read(|file| file.custom_terminals.iter().any(|terminal| terminal.id == id));
    }
    Ok(find_all().iter().any(|terminal| terminal.known.id == id))
}

#[tauri::command]
pub async fn git_terminals(local: State<'_, Arc<GitLocalStore>>) -> AppResult<TerminalList> {
    let found = tauri::async_runtime::spawn_blocking(find_all).await.map_err(|error| AppError::general(error.to_string()))?;
    let found = found.into_iter().map(|terminal| TerminalView { id: terminal.known.id.to_string(), name: terminal.known.name.to_string(), program: terminal.program.to_string_lossy().into_owned() }).collect();
    local.read(|file| TerminalList { found, custom: file.custom_terminals.clone(), chosen: file.terminal.clone(), repositories: file.repository_terminals.clone() })
}

/// None goes back to the first one found.
#[tauri::command]
pub async fn git_set_terminal(local: State<'_, Arc<GitLocalStore>>, terminal: Option<String>) -> AppResult<()> {
    if let Some(id) = &terminal
        && !exists(&local, id)?
    {
        return Err(AppError::not_found("That terminal isn't on this computer anymore"));
    }
    local.update(move |file| {
        file.terminal = terminal;
        Ok(())
    })
}

/// None follows the terminal picked in Settings.
#[tauri::command]
pub async fn git_set_repository_terminal(local: State<'_, Arc<GitLocalStore>>, repository: String, terminal: Option<String>) -> AppResult<()> {
    if let Some(id) = &terminal
        && !exists(&local, id)?
    {
        return Err(AppError::not_found("That terminal isn't on this computer anymore"));
    }
    local.update(move |file| {
        match terminal {
            Some(id) => file.repository_terminals.insert(repository, id),
            None => file.repository_terminals.remove(&repository),
        };
        Ok(())
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomTerminalDraft {
    /// None adds a new one.
    pub id: Option<String>,
    pub name: String,
    pub program: String,
    pub arguments: String,
}

#[tauri::command]
pub async fn git_save_custom_terminal(local: State<'_, Arc<GitLocalStore>>, terminal: CustomTerminalDraft) -> AppResult<CustomTerminal> {
    let name = terminal.name.trim().to_string();
    let program = terminal.program.trim().trim_matches('"').to_string();
    if name.is_empty() {
        return Err(AppError::general("Give the terminal a name"));
    }
    if !Path::new(&program).is_absolute() || !Path::new(&program).is_file() {
        return Err(AppError::not_found(format!("{program} isn't a program on this computer. Give its full path.")));
    }
    let saved = CustomTerminal { id: terminal.id.unwrap_or_else(|| format!("{CUSTOM_PREFIX}{}", uuid::Uuid::new_v4())), name, program, arguments: terminal.arguments.trim().to_string() };
    let kept = saved.clone();
    local.update(move |file| {
        match file.custom_terminals.iter_mut().find(|terminal| terminal.id == kept.id) {
            Some(existing) => *existing = kept,
            None => file.custom_terminals.push(kept),
        }
        Ok(())
    })?;
    Ok(saved)
}

/// Repositories that used it go back to the terminal picked in Settings.
#[tauri::command]
pub async fn git_remove_custom_terminal(local: State<'_, Arc<GitLocalStore>>, id: String) -> AppResult<()> {
    local.update(move |file| {
        file.custom_terminals.retain(|terminal| terminal.id != id);
        if file.terminal.as_deref() == Some(id.as_str()) {
            file.terminal = None;
        }
        file.repository_terminals.retain(|_, terminal| *terminal != id);
        Ok(())
    })
}

/// Opens a terminal in the folder the tab has open (a worktree or submodule too), else in the repository's own.
#[tauri::command]
pub async fn git_open_terminal(manager: State<'_, Arc<GitManager>>, local: State<'_, Arc<GitLocalStore>>, repository: String, checkout: Option<String>) -> AppResult<()> {
    let folder = folder_of(&manager, &local, &repository, checkout.as_deref())?;
    super::files::here_only(&folder)?;
    let local = local.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match pick(&local, Some(&repository))? {
        Picked::Found(terminal) => {
            let (program, arguments, console) = command_for(&terminal, &folder);
            launch(&program, arguments, &folder, console)
        }
        Picked::Custom(terminal) => launch(Path::new(&terminal.program), custom_arguments(&terminal.arguments, &folder), &folder, false),
    })
    .await
    .map_err(|error| AppError::general(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(id: &str) -> &'static Known {
        KNOWN.iter().find(|known| known.id == id).unwrap()
    }

    #[test]
    fn a_folder_with_a_semicolon_stays_one_folder_for_windows_terminal() {
        let found = Found { known: known("windows-terminal"), program: PathBuf::from(r"C:\wt.exe") };
        let (_, arguments, _) = command_for(&found, Path::new(r"C:\code\a;b"));
        assert_eq!(arguments, vec![OsString::from("-d"), OsString::from(r"C:\code\a\;b")]);
    }

    #[test]
    fn a_custom_terminal_gets_the_folder_only_where_its_arguments_name_it() {
        let folder = Path::new("/home/me/my app");
        assert_eq!(custom_arguments("--cwd {path} -e fish", folder), vec![OsString::from("--cwd"), OsString::from("/home/me/my app"), OsString::from("-e"), OsString::from("fish")]);
        assert!(custom_arguments("", folder).is_empty());
    }
}
