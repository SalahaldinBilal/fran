//! Paths inside a repository are bytes with `/` between the parts, the way git stores them.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
pub fn to_os(path: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(path.to_vec())
}

#[cfg(not(unix))]
pub fn to_os(path: &[u8]) -> OsString {
    String::from_utf8_lossy(path).into_owned().into()
}

#[cfg(unix)]
fn part_bytes(part: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    part.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn part_bytes(part: &std::ffi::OsStr) -> Vec<u8> {
    part.to_string_lossy().into_owned().into_bytes()
}

/// None when `path` isn't below `root`, or is `root` itself.
pub fn relative(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for component in path.strip_prefix(root).ok()?.components() {
        let Component::Normal(part) = component else {
            return None;
        };
        if !out.is_empty() {
            out.push(b'/');
        }
        out.extend(part_bytes(part));
    }
    (!out.is_empty()).then_some(out)
}

pub fn absolute(root: &Path, path: &[u8]) -> PathBuf {
    root.join(to_os(path))
}

/// Whether `path` is `dir` or below it.
pub fn is_within(path: &[u8], dir: &[u8]) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
}

/// For `--pathspec-from-file=- --pathspec-file-nul` and other `-z` input.
pub fn nul_list<'a>(paths: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    for path in paths {
        out.extend_from_slice(path);
        out.push(0);
    }
    out
}
