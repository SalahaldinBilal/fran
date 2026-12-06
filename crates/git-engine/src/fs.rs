//! Files of a checkout, on this computer or on an SSH host. A path under `fran-ssh://` goes to that host, any other to
//! `std::fs`. A host's calls wait on the thread they're made on, so they need Tokio's multi-thread runtime.

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use crate::remote::{FileKind, Metadata};
use crate::remote::{self, RemoteHost};

pub struct DirEntry {
    path: PathBuf,
    name: OsString,
    kind: FileKind,
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    pub fn file_name(&self) -> OsString {
        self.name.clone()
    }

    pub fn kind(&self) -> FileKind {
        self.kind
    }

    pub fn is_dir(&self) -> bool {
        self.kind == FileKind::Dir
    }
}

fn block<F: Future>(future: F) -> io::Result<F::Output> {
    let handle = tokio::runtime::Handle::try_current().map_err(|_| io::Error::other("files on an SSH host are only read inside Fran's runtime"))?;
    if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread {
        return Err(io::Error::other("files on an SSH host need the multi-thread runtime"));
    }
    Ok(tokio::task::block_in_place(|| handle.block_on(future)))
}

fn unknown(path: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, format!("{} is on an SSH host Fran isn't connected to", path.display()))
}

enum At {
    Here(PathBuf),
    There(Arc<dyn RemoteHost>, String),
}

fn at(path: &Path) -> io::Result<At> {
    if !remote::is_remote(path) {
        return Ok(At::Here(path.to_path_buf()));
    }
    match remote::find(path) {
        Some((host, inside)) => Ok(At::There(host, inside)),
        None => Err(unknown(path)),
    }
}

fn on_host<T, F: Future<Output = io::Result<T>>>(future: F) -> io::Result<T> {
    block(future)?
}

fn kind_of(kind: std::fs::FileType) -> FileKind {
    if kind.is_symlink() {
        FileKind::Link
    } else if kind.is_dir() {
        FileKind::Dir
    } else if kind.is_file() {
        FileKind::File
    } else {
        FileKind::Other
    }
}

fn local_metadata(found: std::fs::Metadata) -> Metadata {
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(found.permissions().mode())
    };
    #[cfg(not(unix))]
    let mode = None;
    Metadata { kind: kind_of(found.file_type()), len: found.len(), modified: found.modified().ok(), mode }
}

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    read_limited(path, u64::MAX)
}

/// Fails with `FileTooLarge` past `limit` bytes.
pub fn read_limited(path: impl AsRef<Path>, limit: u64) -> io::Result<Vec<u8>> {
    match at(path.as_ref())? {
        At::Here(path) => {
            if limit != u64::MAX && std::fs::metadata(&path)?.len() > limit {
                return Err(io::Error::new(io::ErrorKind::FileTooLarge, "too large"));
            }
            std::fs::read(path)
        }
        At::There(host, inside) => on_host(async move { host.read(&inside, limit).await }),
    }
}

pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8"))
}

pub fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::write(path, bytes),
        At::There(host, inside) => {
            let bytes = bytes.as_ref().to_vec();
            on_host(async move { host.write(&inside, bytes).await })
        }
    }
}

pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::metadata(path).map(local_metadata),
        At::There(host, inside) => on_host(async move { host.metadata(&inside, true).await }),
    }
}

pub fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::symlink_metadata(path).map(local_metadata),
        At::There(host, inside) => on_host(async move { host.metadata(&inside, false).await }),
    }
}

pub fn exists(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok()
}

pub fn is_dir(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|found| found.is_dir())
}

pub fn is_file(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|found| found.is_file())
}

/// Where a link points, as written in it, with `/` between the parts.
pub fn read_link(path: impl AsRef<Path>) -> io::Result<String> {
    match at(path.as_ref())? {
        At::Here(path) => {
            let target = std::fs::read_link(path)?.to_string_lossy().into_owned();
            Ok(if cfg!(windows) { target.replace('\\', "/") } else { target })
        }
        At::There(host, inside) => on_host(async move { host.read_link(&inside).await }),
    }
}

pub fn read_dir(path: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
    let path = path.as_ref();
    match at(path)? {
        At::Here(dir) => {
            let mut entries = Vec::new();
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let kind = entry.file_type().map(kind_of).unwrap_or(FileKind::Other);
                entries.push(DirEntry { path: entry.path(), name: entry.file_name(), kind });
            }
            Ok(entries)
        }
        At::There(host, inside) => {
            let names = on_host(async move { host.read_dir(&inside).await })?;
            Ok(names.into_iter().map(|(name, kind)| DirEntry { path: path.join(&name), name: name.into(), kind }).collect())
        }
    }
}

pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::create_dir(path),
        At::There(host, inside) => on_host(async move { host.create_dir(&inside).await }),
    }
}

pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::create_dir_all(path),
        At::There(host, inside) => on_host(async move {
            let mut made = String::new();
            for part in inside.split('/').filter(|part| !part.is_empty()) {
                made.push('/');
                made.push_str(part);
                match host.metadata(&made, true).await {
                    Ok(found) if found.is_dir() => continue,
                    Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{made} isn't a folder"))),
                    Err(_) => host.create_dir(&made).await?,
                }
            }
            Ok(())
        }),
    }
}

pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::remove_file(path),
        At::There(host, inside) => on_host(async move { host.remove_file(&inside).await }),
    }
}

/// Links inside are removed, never followed.
pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    match at(path.as_ref())? {
        At::Here(path) => std::fs::remove_dir_all(path),
        At::There(host, inside) => on_host(async move {
            let mut folders = vec![inside];
            let mut emptied = Vec::new();
            while let Some(folder) = folders.pop() {
                for (name, kind) in host.read_dir(&folder).await? {
                    let child = format!("{}/{name}", folder.trim_end_matches('/'));
                    if kind == FileKind::Dir {
                        folders.push(child);
                    } else {
                        host.remove_file(&child).await?;
                    }
                }
                emptied.push(folder);
            }
            for folder in emptied.into_iter().rev() {
                host.remove_dir(&folder).await?;
            }
            Ok(())
        }),
    }
}

pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    match (at(from.as_ref())?, at(to.as_ref())?) {
        (At::Here(from), At::Here(to)) => std::fs::rename(from, to),
        (At::There(host, from), At::There(other, to)) if host.id() == other.id() => on_host(async move { host.rename(&from, &to).await }),
        _ => Err(io::Error::other("a file can't be moved between computers")),
    }
}

/// Between computers too, as a read and a write.
pub fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    let (from, to) = (from.as_ref(), to.as_ref());
    if !remote::is_remote(from) && !remote::is_remote(to) {
        return std::fs::copy(from, to);
    }
    let bytes = read(from)?;
    let length = bytes.len() as u64;
    write(to, bytes)?;
    Ok(length)
}

/// A link to `points_to`, written with `/`. Where links can't be made, a file holding the target, like git does.
pub fn symlink(points_to: &str, link: impl AsRef<Path>) -> io::Result<()> {
    match at(link.as_ref())? {
        At::Here(link) => local_symlink(points_to, &link),
        At::There(host, inside) => {
            let points_to = points_to.to_string();
            on_host(async move { host.symlink(&points_to, &inside).await })
        }
    }
}

#[cfg(unix)]
fn local_symlink(points_to: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(points_to, link)
}

#[cfg(windows)]
fn local_symlink(points_to: &str, link: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(points_to.replace('/', "\\"), link).or_else(|_| std::fs::write(link, points_to))
}

pub fn set_mode(path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
    match at(path.as_ref())? {
        #[cfg(unix)]
        At::Here(path) => {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        }
        #[cfg(not(unix))]
        At::Here(_) => Ok(()),
        At::There(host, inside) => on_host(async move { host.set_mode(&inside, mode).await }),
    }
}

pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    match at(path)? {
        At::Here(path) => std::fs::canonicalize(path),
        At::There(host, inside) => {
            let id = host.id().to_string();
            let real = on_host(async move { host.canonicalize(&inside).await })?;
            Ok(remote::path_on(&id, &real))
        }
    }
}

/// The time on the computer `near` is on, to compare with the times of its files. An SSH host's clock can be off from
/// this one's.
pub fn now_at(near: impl AsRef<Path>) -> io::Result<std::time::SystemTime> {
    match at(near.as_ref())? {
        At::Here(_) => Ok(std::time::SystemTime::now()),
        At::There(host, _) => on_host(async move {
            let marker = format!("{}/clock", host.private_dir());
            host.write(&marker, Vec::new()).await?;
            host.metadata(&marker, false).await?.modified()
        }),
    }
}

/// A file or a whole folder.
pub fn remove_any(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    if symlink_metadata(path)?.is_dir() { remove_dir_all(path) } else { remove_file(path) }
}

/// Removes it without waiting, for `Drop`, where a host's call mustn't hold up the thread.
pub fn remove_soon(path: PathBuf) {
    if !remote::is_remote(&path) {
        let _ = remove_any(&path);
        return;
    }
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || {
            let _ = remove_any(&path);
        });
    }
}

/// For async code: the same calls, run where they don't hold up other work.
pub async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|_| io::Error::other("a file call stopped unexpectedly"))?
}
