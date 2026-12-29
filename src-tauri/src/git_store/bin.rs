//! Moving a folder to the Recycle Bin or Trash.

use std::path::Path;

/// `trash` errors print as debug output, so the text is taken out here.
fn problem(error: trash::Error) -> String {
    match error {
        trash::Error::Os { description, .. } | trash::Error::Unknown { description } => description.trim_start_matches("windows error: ").into(),
        #[cfg(target_os = "linux")]
        trash::Error::FileSystem { source, .. } => source.to_string(),
        _ => "it couldn't be reached".into(),
    }
}

#[cfg(not(windows))]
pub fn move_to_bin(folder: &Path) -> Result<(), String> {
    trash::delete(folder).map_err(problem)
}

/// Retries for 3 seconds, Fran's own git may still be closing. A failed try deletes nothing.
#[cfg(windows)]
pub fn move_to_bin(folder: &Path) -> Result<(), String> {
    const TRIES: u32 = 15;
    const BETWEEN_TRIES: std::time::Duration = std::time::Duration::from_millis(200);
    /// `COPYENGINE_E_ACCESS_DENIED_SRC`, `COPYENGINE_E_SHARING_VIOLATION_SRC` and `COPYENGINE_E_SHARING_VIOLATION_DEST`.
    const REFUSED: [u32; 3] = [0x8027_0021, 0x8027_0027, 0x8027_0028];

    for _ in 0..TRIES {
        match trash::delete(folder) {
            Err(trash::Error::Os { code, .. }) if REFUSED.contains(&(code as u32)) => std::thread::sleep(BETWEEN_TRIES),
            done => return done.map_err(problem),
        }
    }

    let programs = git_engine::in_use::programs_using(folder);
    if programs.is_empty() {
        return Err("it's in use or you don't have access to it".into());
    }
    Err(format!("it's open in {}", programs.join(", ")))
}
