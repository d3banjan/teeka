//! Teeka's store: one pijul-core repository per workspace, under `.teeka/`.
//!
//! This is the only crate that links pijul-core (GPL-2.0-or-later), so it
//! is GPL-3.0-or-later and `teeka-core` stays Apache-2.0. It gives every
//! line of every tracked document a permanent ID and hands the core what it
//! needs to resolve pointers. Design: `docs/teeka-store-spec.md`.
//!
//! The store never writes the user's documents. It records text it is
//! given, one file at a time, through an in-memory working copy.

use pijul_core::changestore::filesystem::FileSystem;
use pijul_core::pristine::sanakirja::Pristine;
use std::path::{Path, PathBuf};

/// Directory, under the workspace root, that holds the store.
pub const STORE_DIR: &str = ".teeka";

/// Change files kept open at once by the change store.
const CHANGE_CACHE: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("pristine: {0}")]
    Pristine(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Which state of the workspace to read. Only the approved state exists so
/// far; proposals come with staging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// The approved state.
    Main,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Main => "main",
        }
    }
}

/// A workspace's store: the pijul pristine (a cache, rebuildable from the
/// change files) and the content-addressed change files (the truth).
pub struct Store {
    root: PathBuf,
    #[expect(dead_code, reason = "read once recording lands")]
    pristine: Pristine,
    #[expect(dead_code, reason = "read once recording lands")]
    changes: FileSystem,
}

impl Store {
    /// Open the store of the workspace at `root`, creating `.teeka/` on
    /// first use.
    pub fn open(root: impl AsRef<Path>) -> Result<Store> {
        let root = root.as_ref().to_path_buf();
        let dir = root.join(STORE_DIR);
        let pristine_dir = dir.join("pristine");
        let changes_dir = dir.join("changes");
        std::fs::create_dir_all(&pristine_dir)?;
        std::fs::create_dir_all(&changes_dir)?;
        let pristine =
            Pristine::new(pristine_dir.join("db")).map_err(|e| Error::Pristine(e.to_string()))?;
        let changes = FileSystem::from_changes(changes_dir, CHANGE_CACHE);
        Ok(Store {
            root,
            pristine,
            changes,
        })
    }

    /// The workspace root this store belongs to.
    pub fn root(&self) -> &Path {
        &self.root
    }
}
