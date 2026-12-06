use std::fmt;

const SHA1: usize = 20;
const SHA256: usize = 32;

/// A SHA-1 or SHA-256 object id. The default is empty, meaning there's no object.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Oid {
    bytes: [u8; SHA256],
    len: u8,
}

impl Oid {
    pub fn parse(hex: &[u8]) -> Option<Self> {
        if hex.len() != SHA1 * 2 && hex.len() != SHA256 * 2 {
            return None;
        }
        let mut oid = Self { bytes: [0; SHA256], len: (hex.len() / 2) as u8 };
        hex::decode_to_slice(hex, &mut oid.bytes[..hex.len() / 2]).ok()?;
        Some(oid)
    }

    /// Git writes all zeros where there's no object.
    pub fn is_zero(&self) -> bool {
        self.bytes.iter().all(|byte| *byte == 0)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

impl fmt::Display for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.as_bytes()))
    }
}

impl fmt::Debug for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
