use sha2::{Digest, Sha256};

/// A frozen copy of a source's text. Snapshots are never edited: a new
/// version of the source is a new snapshot with a new id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    id: String,
    text: String,
}

impl Snapshot {
    /// Snapshot `text`, naming it by content hash (`sha256:<hex>`).
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let digest = Sha256::digest(text.as_bytes());
        let mut id = String::with_capacity(7 + 64);
        id.push_str("sha256:");
        for b in digest.iter() {
            id.push_str(&format!("{b:02x}"));
        }
        Self { id, text }
    }

    /// Snapshot `text` under an id chosen by the caller (for example an IRI
    /// or a revision id). The caller promises the id names exactly this text.
    pub fn with_id(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}
