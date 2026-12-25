use std::fmt;

use crate::common::random_bytes;
use crate::error::EngineError;

/// Random, and never used twice
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlobId(pub [u8; 16]);

impl BlobId {
    pub fn random() -> Result<BlobId, EngineError> {
        Ok(BlobId(random_bytes()?))
    }

    /// Reads the 32 characters that `to_string` writes
    pub fn parse(text: &str) -> Option<BlobId> {
        if text.len() != 32 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }

        let number = u128::from_str_radix(text, 16).ok()?;

        Some(BlobId(number.to_be_bytes()))
    }

    /// The keys of the records have 32 bytes
    pub fn to_key(self) -> [u8; 32] {
        let mut key = [0; 32];
        key[..16].copy_from_slice(&self.0);

        key
    }

    pub fn from_key(key: &[u8; 32]) -> BlobId {
        let mut id = [0; 16];
        id.copy_from_slice(&key[..16]);

        BlobId(id)
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{:032x}", u128::from_be_bytes(self.0))
    }
}

impl fmt::Debug for BlobId {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_parse_what_it_writes() {
        let id = BlobId::random().unwrap();

        assert_eq!(BlobId::parse(&id.to_string()), Some(id));
        assert_eq!(BlobId::from_key(&id.to_key()), id);
    }

    #[test]
    fn should_reject_other_texts() {
        for text in [
            "",
            "abc",
            "+123456789012345678901234567890a",
            "zz345678901234567890123456789012",
        ] {
            assert_eq!(BlobId::parse(text), None, "{text}");
        }
    }
}
