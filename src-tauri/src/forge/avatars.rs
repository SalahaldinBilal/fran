//! Author pictures, fetched here and passed to the window as data, so its content policy stays closed. Kept on disk by
//! a hash of the email.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use base64ct::{Base64, Encoding};
use ring::digest::{SHA256, digest};

use crate::error::{AppError, AppResult};

const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MISS_KEPT: Duration = Duration::from_secs(24 * 60 * 60);
const LARGEST: usize = 512 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

pub struct Avatars {
    folder: PathBuf,
    http: reqwest::Client,
}

fn fresh(path: &std::path::Path, kept: Duration) -> bool {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok().and_then(|at| SystemTime::now().duration_since(at).ok()).is_some_and(|age| age < kept)
}

/// The image's own type from its first bytes, so a page that isn't a picture is never shown as one.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn data_url(bytes: &[u8]) -> Option<String> {
    image_type(bytes).map(|kind| format!("data:{kind};base64,{}", Base64::encode_string(bytes)))
}

impl Avatars {
    pub fn new(folder: PathBuf) -> AppResult<Self> {
        let http = reqwest::Client::builder().timeout(TIMEOUT).build().map_err(|error| AppError::general(error.to_string()))?;
        Ok(Self { folder, http })
    }

    /// None when the forge has no picture for it, which is remembered for a day.
    pub async fn get(&self, key: &str, url: &str) -> AppResult<Option<String>> {
        let name = hex::encode(digest(&SHA256, key.trim().to_lowercase().as_bytes()));
        let (hit, miss) = (self.folder.join(&name), self.folder.join(format!("{name}.none")));
        if fresh(&hit, KEPT)
            && let Ok(bytes) = std::fs::read(&hit)
            && let Some(url) = data_url(&bytes)
        {
            return Ok(Some(url));
        }
        if fresh(&miss, MISS_KEPT) {
            return Ok(None);
        }
        let response = self.http.get(url).header("User-Agent", "Fran").send().await.map_err(|error| AppError::general(error.without_url().to_string()))?;
        let found = if response.status().is_success() {
            let bytes = response.bytes().await.map_err(|error| AppError::general(error.without_url().to_string()))?;
            (bytes.len() <= LARGEST).then_some(bytes).filter(|bytes| image_type(bytes).is_some())
        } else if response.status().is_client_error() {
            None
        } else {
            return Err(AppError::general(format!("Pictures answered with HTTP {}", response.status())));
        };
        std::fs::create_dir_all(&self.folder)?;
        match found {
            Some(bytes) => {
                crate::json_store::write_atomic(&hit, &bytes)?;
                let _ = std::fs::remove_file(&miss);
                Ok(data_url(&bytes))
            }
            None => {
                std::fs::write(&miss, b"")?;
                Ok(None)
            }
        }
    }
}
