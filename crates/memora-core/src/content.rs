//! Clipboard content identity.

use sha2::{Digest, Sha256};

/// Kinds of clipboard content Memora stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    Text,
    Image,
}

impl ContentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ContentKind::Text => "text",
            ContentKind::Image => "image",
        }
    }
}

/// SHA-256 over a type discriminator and the content bytes,
/// hex-encoded. The discriminator keeps identical bytes of different kinds
/// from colliding.
pub fn content_hash(kind: ContentKind, bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_str().as_bytes());
    h.update([0u8]);
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_hex_sha256() {
        let h = content_hash(ContentKind::Text, b"hello");
        assert_eq!(h.len(), 64);
        assert_eq!(h, content_hash(ContentKind::Text, b"hello"));
    }

    #[test]
    fn kind_is_part_of_identity() {
        assert_ne!(
            content_hash(ContentKind::Text, b"x"),
            content_hash(ContentKind::Image, b"x")
        );
    }
}
