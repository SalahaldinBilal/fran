//! Reading the two versions of a file, the one on disk the way git would store it.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::attributes::{Attribute, PathAttributes};
use crate::checkout::Checkout;
use crate::config::Config;
use crate::error::{GitError, GitResult, Problem};
use crate::oid::Oid;
use crate::paths::{absolute, to_os};

const LARGEST: u64 = 100 * 1024 * 1024;
/// How far git looks for a NUL byte to call a file binary.
const BINARY_SEARCH: usize = 8000;
const LFS_POINTER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

pub const SYMLINK: u32 = 0o120000;
pub const SUBMODULE: u32 = 0o160000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The file doesn't exist on this side.
    Nothing,
    Object { oid: Oid, mode: u32 },
    /// On disk, under the path of the comparison.
    Worktree,
}

/// Two versions of a file to compare.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Comparison {
    pub path: Vec<u8>,
    pub old: Side,
    pub new: Side,
}

/// What a file on disk is known by. A later edit changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stamp {
    Fixed(Side),
    OnDisk { size: u64, modified: u128, attributes: u64 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Content {
    Text(Vec<u8>),
    /// Was UTF-16 and is shown as UTF-8, so lines can't be staged from it.
    Recoded(Vec<u8>),
    Binary { size: u64 },
    TooLarge { size: u64 },
    Submodule(Oid),
}

impl Checkout {
    /// Whether git may store other bytes for a file than it has on disk.
    pub(crate) async fn converts(&self, path: &[u8]) -> bool {
        let config = self.config();
        self.attributes().of(path).await.is_ok_and(|attributes| needs_git(&attributes, &config) || endings(&attributes, &config) != Endings::Keep)
    }

    pub(super) async fn stamp(&self, path: &[u8], side: Side) -> Stamp {
        match side {
            Side::Worktree => self.stamps(&[path]).await.pop().unwrap_or(Stamp::Fixed(side)),
            _ => Stamp::Fixed(side),
        }
    }

    /// Of the files on disk, looked at in one go.
    pub(crate) async fn stamps(&self, paths: &[&[u8]]) -> Vec<Stamp> {
        let files: Vec<PathBuf> = paths.iter().map(|path| absolute(self.root(), path)).collect();
        let attributes = self.attributes().generation();
        let stamp = move |file: &PathBuf| match crate::fs::symlink_metadata(file) {
            Ok(found) => {
                let modified = found.modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |time| time.as_nanos());
                Stamp::OnDisk { size: found.len, modified, attributes }
            }
            Err(_) => Stamp::Fixed(Side::Worktree),
        };
        crate::fs::off_thread(move || Ok(files.iter().map(stamp).collect())).await.unwrap_or_else(|_| vec![Stamp::Fixed(Side::Worktree); paths.len()])
    }

    /// The stored bytes of a side, as they are. For pictures and other files that aren't compared by line.
    pub async fn side_bytes(&self, path: &[u8], side: Side, limit: u64) -> GitResult<Vec<u8>> {
        match side {
            Side::Nothing => Ok(Vec::new()),
            Side::Object { oid, .. } => Ok(self.reads().object(oid.to_string().as_bytes(), limit).await?.map(|(_, bytes)| bytes).unwrap_or_default()),
            Side::Worktree => read_file(absolute(self.root(), path), limit).await,
        }
    }

    /// A side as it would be checked out, so a picture kept in LFS is the picture and not its pointer.
    pub async fn checked_out_bytes(&self, path: &[u8], side: Side, limit: u64) -> GitResult<Vec<u8>> {
        let bytes = self.side_bytes(path, side, limit).await?;
        let Side::Object { oid, .. } = side else {
            return Ok(bytes);
        };
        if !bytes.starts_with(LFS_POINTER) {
            return Ok(bytes);
        }
        let mut flag = std::ffi::OsString::from("--path=");
        flag.push(to_os(path));
        let smudged = self.command().arg("cat-file").arg("--filters").arg(flag).arg(oid.to_string()).background().run().await?.stdout;
        if smudged.len() as u64 > limit {
            return Err(GitError::new(Problem::TooLarge, "This file is too large to show"));
        }
        Ok(smudged)
    }

    /// Whether a file is shown through a text converter, which doesn't care about line endings.
    pub(super) async fn converts_text(&self, path: &[u8]) -> bool {
        self.attributes().of(path).await.is_ok_and(|attributes| has_textconv(&attributes, &self.config()))
    }

    /// `stored` is the version in the index, which decides whether git would change line endings.
    pub(super) async fn content(&self, path: &[u8], side: Side, stored: Option<&[u8]>) -> GitResult<Content> {
        if let Side::Object { oid, mode: SUBMODULE } = side {
            return Ok(Content::Submodule(oid));
        }
        let attributes = self.attributes().of(path).await?;
        let config = self.config();
        let bytes = match self.side_bytes(path, side, LARGEST).await {
            Ok(bytes) => bytes,
            Err(error) if error.problem == Problem::TooLarge => return Ok(Content::TooLarge { size: self.size_of(path, side).await }),
            Err(error) => return Err(error),
        };
        let link = matches!(side, Side::Object { mode: SYMLINK, .. }) || side == Side::Worktree && is_link(self.root(), path).await;
        if link {
            return Ok(Content::Text(bytes));
        }
        let textconv = has_textconv(&attributes, &config);
        if textconv && side != Side::Nothing {
            let oid = match side {
                Side::Object { oid, .. } => Some(oid.to_string().into_bytes()),
                _ => None,
            };
            if let Some(converted) = self.converters().text(self, path, oid.as_deref(), bytes.len() as u64).await {
                return Ok(Content::Recoded(converted));
            }
        }
        let mut bytes = match side {
            Side::Worktree if needs_git(&attributes, &config) => self.as_git_stores(path, bytes).await?,
            Side::Worktree => with_stored_endings(bytes, &attributes, &config, stored),
            _ => bytes,
        };
        if textconv && side != Side::Nothing {
            bytes = self.textconv(path, bytes).await?;
            return Ok(Content::Recoded(bytes));
        }
        Ok(classify(bytes, &attributes))
    }

    #[cfg(test)]
    pub(super) async fn side_as_stored(&self, path: &[u8], stored: &[u8]) -> Vec<u8> {
        let bytes = self.side_bytes(path, Side::Worktree, LARGEST).await.unwrap();
        with_stored_endings(bytes, &self.attributes().of(path).await.unwrap(), &self.config(), Some(stored))
    }

    async fn size_of(&self, path: &[u8], side: Side) -> u64 {
        match side {
            Side::Nothing => 0,
            Side::Object { oid, .. } => self.reads().info(oid.to_string().as_bytes()).await.ok().flatten().map_or(0, |info| info.size),
            Side::Worktree => {
                let file = absolute(self.root(), path);
                crate::fs::off_thread(move || crate::fs::metadata(file)).await.map_or(0, |found| found.len)
            }
        }
    }

    /// Runs the file through git's own filters, without leaving an object behind in the repository.
    async fn as_git_stores(&self, path: &[u8], bytes: Vec<u8>) -> GitResult<Vec<u8>> {
        if let Some(stored) = self.converters().stored(self, path, bytes.len() as u64).await {
            return Ok(stored);
        }
        let scratch = Scratch::new(self).await?;
        let oid = self.store(&scratch, &["--path"], path, bytes).await?;
        let stored = self.command().args(["cat-file", "blob", &oid]).path_env("GIT_OBJECT_DIRECTORY", &scratch.0).background().run().await?;
        Ok(stored.stdout)
    }

    async fn textconv(&self, path: &[u8], bytes: Vec<u8>) -> GitResult<Vec<u8>> {
        let scratch = Scratch::new(self).await?;
        let oid = self.store(&scratch, &[], path, bytes).await?;
        let mut path_option = std::ffi::OsString::from("--path=");
        path_option.push(to_os(path));
        let shown = self.command().args(["cat-file", "--textconv"]).arg(path_option).arg(oid).path_env("GIT_OBJECT_DIRECTORY", &scratch.0).background().run().await?;
        Ok(shown.stdout)
    }

    async fn store(&self, scratch: &Scratch, options: &[&str], path: &[u8], bytes: Vec<u8>) -> GitResult<String> {
        let mut command = self.command().args(["hash-object", "-w", "--stdin"]);
        if options.is_empty() {
            command = command.arg("--no-filters");
        } else {
            command = command.args(options).arg(to_os(path));
        }
        Ok(command.stdin(bytes).path_env("GIT_OBJECT_DIRECTORY", &scratch.0).background().text().await?.trim().to_string())
    }
}

/// A folder for objects that are only needed for a moment.
pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    /// Where git runs, so on an SSH host it's on the host.
    pub(super) async fn new(checkout: &Checkout) -> GitResult<Self> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|error| GitError::general(error.to_string()))?;
        let dir = checkout.git().host().scratch_dir().join(format!("fran-git-objects-{}", hex::encode(random)));
        let made = dir.clone();
        crate::fs::off_thread(move || crate::fs::create_dir(made)).await?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        crate::fs::remove_soon(self.0.clone());
    }
}

async fn is_link(root: &Path, path: &[u8]) -> bool {
    let file = absolute(root, path);
    crate::fs::off_thread(move || crate::fs::symlink_metadata(file)).await.is_ok_and(|found| found.is_symlink())
}

async fn read_file(file: PathBuf, limit: u64) -> GitResult<Vec<u8>> {
    let read = move || -> GitResult<Vec<u8>> {
        let found = crate::fs::symlink_metadata(&file)?;
        if found.is_symlink() {
            return Ok(crate::fs::read_link(&file)?.into_bytes());
        }
        if !found.is_file() {
            return Err(GitError::general(format!("{} isn't a file", file.display())));
        }
        if found.len() > limit {
            return Err(GitError::new(Problem::TooLarge, "This file is too large to show"));
        }
        Ok(crate::fs::read(&file)?)
    };
    match tokio::task::spawn_blocking(read).await {
        Ok(result) => result,
        Err(_) => Err(GitError::general("Reading the file failed")),
    }
}

fn has_textconv(attributes: &PathAttributes, config: &Config) -> bool {
    attributes.diff.value().is_some_and(|driver| config.text(&format!("diff.{driver}.textconv")).is_some())
}

/// Things only git can do right: filter programs, other encodings and `$Id$`.
fn needs_git(attributes: &PathAttributes, config: &Config) -> bool {
    let filter = attributes.filter.value().is_some_and(|name| ["clean", "process"].iter().any(|kind| config.text(&format!("filter.{name}.{kind}")).is_some_and(|program| !program.is_empty())));
    filter || attributes.ident == Attribute::Set || attributes.encoding.value().is_some_and(|encoding| !encoding.eq_ignore_ascii_case("utf-8"))
}

#[derive(PartialEq)]
enum Endings {
    Keep,
    Convert,
    /// Only if it looks like text and the stored version doesn't have Windows line endings already.
    Guess,
}

fn endings(attributes: &PathAttributes, config: &Config) -> Endings {
    let eol = attributes.eol.value().is_some_and(|eol| eol == "lf" || eol == "crlf");
    match &attributes.text {
        Attribute::Set => Endings::Convert,
        Attribute::Unset => Endings::Keep,
        Attribute::Value(value) if value == "auto" => Endings::Guess,
        _ if eol => Endings::Convert,
        _ => {
            let autocrlf = config.text("core.autocrlf").is_some_and(|value| value.eq_ignore_ascii_case("input")) || config.bool("core.autocrlf") == Some(true);
            if autocrlf { Endings::Guess } else { Endings::Keep }
        }
    }
}

fn with_stored_endings(bytes: Vec<u8>, attributes: &PathAttributes, config: &Config, stored: Option<&[u8]>) -> Vec<u8> {
    if memchr::memchr(b'\r', &bytes).is_none() {
        return bytes;
    }
    let convert = match endings(attributes, config) {
        Endings::Keep => false,
        Endings::Convert => true,
        Endings::Guess => !looks_binary(&bytes) && !stored.is_some_and(|stored| memchr::memmem::find(stored, b"\r\n").is_some() && !looks_binary(stored)),
    };
    if !convert {
        return bytes;
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = &bytes[..];
    while let Some(at) = memchr::memmem::find(rest, b"\r\n") {
        out.extend_from_slice(&rest[..at]);
        rest = &rest[at + 1..];
    }
    out.extend_from_slice(rest);
    out
}

/// The guess git makes before it changes line endings. It isn't the one it makes before showing a diff.
fn looks_binary(bytes: &[u8]) -> bool {
    let (mut printable, mut odd) = (0u64, 0u64);
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'\r' if bytes.get(at + 1) != Some(&b'\n') => return true,
            b'\r' | b'\n' => {}
            0 => return true,
            127 => odd += 1,
            0x08 | b'\t' | 0x1b | 0x0c => printable += 1,
            0..32 => odd += 1,
            _ => printable += 1,
        }
    }
    if bytes.last() == Some(&0x1a) {
        odd -= 1;
    }
    printable >> 7 < odd
}

fn classify(bytes: Vec<u8>, attributes: &PathAttributes) -> Content {
    let size = bytes.len() as u64;
    match attributes.diff {
        Attribute::Unset => return Content::Binary { size },
        Attribute::Set => return Content::Text(bytes),
        _ => {}
    }
    if memchr::memchr(0, &bytes[..bytes.len().min(BINARY_SEARCH)]).is_none() {
        return Content::Text(bytes);
    }
    match utf16(&bytes) {
        Some(text) => Content::Recoded(text.into_bytes()),
        None => Content::Binary { size },
    }
}

fn utf16(bytes: &[u8]) -> Option<String> {
    let (big, rest) = match bytes {
        [0xff, 0xfe, rest @ ..] => (false, rest),
        [0xfe, 0xff, rest @ ..] => (true, rest),
        _ => return None,
    };
    if rest.len() % 2 != 0 {
        return None;
    }
    let units = rest.chunks_exact(2).map(|pair| if big { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) });
    char::decode_utf16(units).collect::<Result<String, _>>().ok()
}
