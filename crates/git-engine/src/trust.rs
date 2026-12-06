//! Git's ownership check, which refuses a repository another user owns until that folder is trusted.

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use crate::error::{GitResult, Problem};
use crate::program::Git;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UntrustedFolder {
    /// As git names it, which is what `safe.directory` has to say.
    pub folder: String,
    /// None when it can't be told.
    pub owner: Option<String>,
}

/// None when git opens the folder, or refuses it for another reason.
pub async fn untrusted(git: &Arc<Git>, path: &Path) -> GitResult<Option<UntrustedFolder>> {
    match git.command(path).args(["rev-parse", "--git-dir"]).background().text().await {
        Err(error) if error.problem == Problem::UntrustedFolder => {
            // The folder git names is only this computer's when git runs here.
            let local = *git.host() == crate::host::Host::Local;
            Ok(read_refusal(&error.message).map(|(folder, owner)| UntrustedFolder { owner: owner.or_else(|| if local { owner_of(Path::new(&folder)) } else { None }), folder }))
        }
        _ => Ok(None),
    }
}

/// Adds the folder to `safe.directory` in the user's own git config where git runs, the way git's message says to.
pub async fn trust(git: &Arc<Git>, folder: &UntrustedFolder) -> GitResult<()> {
    git.command(&git.host().scratch_dir()).args(["config", "--global", "--add", "safe.directory"]).arg(&folder.folder).text().await?;
    Ok(())
}

/// The folder from `safe.directory <folder>`, quoted the shell's way when it needs to be, and on Windows the owner
/// from the line after `is owned by:`.
fn read_refusal(message: &str) -> Option<(String, Option<String>)> {
    let mut lines = message.lines().map(str::trim);
    let mut owner = None;
    let mut folder = None;
    while let Some(line) = lines.next() {
        if line.ends_with("is owned by:") {
            owner = lines.next().map(|name| name.split(" (S-").next().unwrap_or(name).trim_matches('\'').to_string());
        } else if let Some(rest) = line.split("safe.directory ").nth(1) {
            folder = Some(unquote(rest.trim()));
        }
    }
    folder.filter(|folder| !folder.is_empty()).map(|folder| (folder, owner))
}

/// Undoes git's `sq_quote`: `'a b'`, with a quote inside written as `'\''`.
fn unquote(text: &str) -> String {
    if !text.starts_with('\'') {
        return text.to_string();
    }
    text.split("'\\''").map(|part| part.trim_matches('\'')).collect::<Vec<_>>().join("'")
}

#[cfg(unix)]
fn owner_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata(path).ok()?.uid();
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to memory that lives past the call, and the name is read before the buffer goes.
    unsafe {
        if libc::getpwuid_r(uid, &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) != 0 || found.is_null() {
            return Some(format!("user {uid}"));
        }
        Some(std::ffi::CStr::from_ptr(entry.pw_name).to_string_lossy().into_owned())
    }
}

#[cfg(windows)]
fn owner_of(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_and_owner_come_from_gits_refusal() {
        let windows = "fatal: detected dubious ownership in repository at 'D:/work/app'\n'D:/work/app' is owned by:\n\tBUILTIN/Administrators (S-1-5-32-544)\nbut the current user is:\n\tLAPTOP/sam (S-1-5-21-1-2-3-1001)\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory D:/work/app";
        assert_eq!(read_refusal(windows), Some(("D:/work/app".to_string(), Some("BUILTIN/Administrators".to_string()))));
        let unix = "fatal: detected dubious ownership in repository at '/srv/my repo'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory '/srv/my repo'";
        assert_eq!(read_refusal(unix), Some(("/srv/my repo".to_string(), None)));
        assert_eq!(unquote(r"'/srv/it'\''s'"), "/srv/it's");
    }
}
