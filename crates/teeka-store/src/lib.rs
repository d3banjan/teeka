//! Teeka's store: one pijul-core repository per workspace, under `.teeka/`.
//!
//! This is the only crate that links pijul-core (GPL-2.0-or-later), so it
//! is GPL-3.0-or-later and `teeka-core` stays Apache-2.0. It gives every
//! line of every tracked document a permanent ID and hands the core what it
//! needs to resolve pointers. Design: `docs/teeka-store-spec.md`.
//!
//! The store never writes the user's documents. It records text it is
//! given, one file at a time, through an in-memory working copy.

use pijul_core::change::{Change, ChangeHeader};
use pijul_core::changestore::ChangeStore;
use pijul_core::changestore::filesystem::FileSystem;
use pijul_core::pristine::Base32;
use pijul_core::pristine::sanakirja::{MutTxn0, Pristine};
use pijul_core::small_string::SmallString;
use pijul_core::vertex_buffer::VertexBuffer;
use pijul_core::working_copy::memory::Memory;
use pijul_core::{
    Algorithm, ArcTxn, ChangeId, ChannelRef, DEFAULT_SEPARATOR, GraphTxnT, Hash, MutTxnT,
    MutTxnTExt, RecordBuilder, TreeTxnT, Vertex,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use teeka_core::pointer::LineId;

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
    #[error("{0} is already tracked")]
    AlreadyTracked(String),
    #[error("{0} is not tracked")]
    NotTracked(String),
    #[error("{path} has {count} conflicts on {channel}")]
    Conflicted {
        path: String,
        channel: &'static str,
        count: usize,
    },
}

/// Most pijul-core errors are generic over the transaction type, so they
/// are kept as text.
fn pijul(e: impl std::fmt::Display) -> Error {
    Error::Pristine(e.to_string())
}

impl From<pijul_core::changestore::filesystem::Error> for Error {
    fn from(e: pijul_core::changestore::filesystem::Error) -> Self {
        pijul(e)
    }
}

impl From<pijul_core::change::ChangeError> for Error {
    fn from(e: pijul_core::change::ChangeError) -> Self {
        pijul(e)
    }
}

type Txn = MutTxn0;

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
    pristine: Pristine,
    changes: FileSystem,
}

/// A document as the store renders it: every live line with its permanent ID.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    pub lines: Vec<(LineId, String)>,
    /// Whether the last line ends in `\n`.
    pub final_newline: bool,
}

impl Rendered {
    /// The document text, byte for byte as it was recorded.
    pub fn text(&self) -> String {
        let mut text = self
            .lines
            .iter()
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if self.final_newline {
            text.push('\n');
        }
        text
    }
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

    /// Start tracking `path` with `text` as its first version, recorded on
    /// the approved state. Returns the patch hash.
    pub fn track(&mut self, path: &str, text: &str) -> Result<Hash> {
        let txn = self.txn()?;
        if pijul_core::fs::find_inode(&*txn.read(), path).is_ok() {
            return Err(Error::AlreadyTracked(path.into()));
        }
        txn.write().add_file(path, 0).map_err(pijul)?;
        let channel = open_channel(&txn, Channel::Main)?;
        let hash = self.record(&txn, &channel, path, text, "track", "track")?;
        drop(channel);
        txn.commit().map_err(pijul)?;
        Ok(hash)
    }

    /// Record `text` as the new approved version of `path`, bypassing any
    /// proposal: the patch for an edit made outside teeka. Returns `None`
    /// when the text is unchanged.
    pub fn record_external(&mut self, path: &str, text: &str) -> Result<Option<Hash>> {
        if self.render(path, Channel::Main)?.text() == text {
            return Ok(None);
        }
        let txn = self.txn()?;
        let channel = open_channel(&txn, Channel::Main)?;
        let hash = self.record(&txn, &channel, path, text, "external edit", "external")?;
        drop(channel);
        txn.commit().map_err(pijul)?;
        Ok(Some(hash))
    }

    /// Every live line of `path` on `at`, in order, with its permanent ID.
    /// Fails if the document has unresolved conflicts there.
    pub fn render(&self, path: &str, at: Channel) -> Result<Rendered> {
        let txn = self.txn()?;
        let channel = open_channel(&txn, at)?;
        let v0 = {
            let t = txn.read();
            let inode = pijul_core::fs::find_inode(&*t, path)
                .map_err(|_| Error::NotTracked(path.into()))?;
            *t.get_inodes(&inode, None)
                .map_err(pijul)?
                .ok_or_else(|| Error::NotTracked(path.into()))?
        };
        let mut out = Collect {
            txn: &txn,
            lines: Vec::new(),
            final_newline: false,
            conflicts: 0,
        };
        pijul_core::output::output_file(&self.changes, &txn, &channel, v0, &mut out)
            .map_err(pijul)?;
        if out.conflicts > 0 {
            return Err(Error::Conflicted {
                path: path.into(),
                channel: at.name(),
                count: out.conflicts,
            });
        }
        Ok(Rendered {
            lines: out.lines,
            final_newline: out.final_newline,
        })
    }

    fn txn(&self) -> Result<ArcTxn<Txn>> {
        self.pristine.arc_txn_begin().map_err(pijul)
    }

    /// Record `text` as the new state of `path` on `channel`, with `noun`
    /// in the patch's metadata, and apply it there.
    fn record(
        &self,
        txn: &ArcTxn<Txn>,
        channel: &ChannelRef<Txn>,
        path: &str,
        text: &str,
        message: &str,
        noun: &str,
    ) -> Result<Hash> {
        // pijul checks that every tracked file along the way still exists
        // and records a deletion for any that is missing, so the working
        // copy lists them all. Only `path` is read: recording is limited to it.
        let wc = Memory::new();
        for entry in pijul_core::fs::iter_working_copy(&*txn.read(), pijul_core::Inode::ROOT) {
            let (_, other, is_dir) = entry.map_err(pijul)?;
            if other.is_empty() || other == path {
                continue;
            }
            if is_dir {
                wc.add_dir(&other);
            } else {
                wc.add_file(&other, Vec::new());
            }
        }
        wc.add_file(path, text.as_bytes().to_vec());
        let mut builder = RecordBuilder::new();
        builder
            .record(
                txn.clone(),
                Algorithm::default(),
                false,
                &DEFAULT_SEPARATOR,
                channel.clone(),
                &wc,
                &self.changes,
                path,
                1,
            )
            .map_err(pijul)?;
        let rec = builder.finish();
        let actions = rec
            .actions
            .into_iter()
            .map(|a| a.globalize(&*txn.read()).map_err(pijul))
            .collect::<Result<Vec<_>>>()?;
        let contents = std::mem::take(&mut *rec.contents.lock());
        let metadata = serde_json::to_vec(&json!({ "teeka": { "kind": noun } }))
            .expect("a JSON literal always serialises");
        let mut change = Change::make_change(
            &*txn.read(),
            channel,
            actions,
            contents,
            ChangeHeader {
                message: message.into(),
                authors: vec![],
                description: None,
                timestamp: jiff::Timestamp::now(),
            },
            metadata,
        )
        .map_err(pijul)?;
        let hash = self
            .changes
            .save_change(&mut change, |_, _| Ok::<_, Error>(()))?;
        pijul_core::apply::apply_local_change(
            &mut *txn.write(),
            channel,
            &change,
            &hash,
            &rec.updatables,
        )
        .map_err(pijul)?;
        Ok(hash)
    }
}

fn open_channel(txn: &ArcTxn<Txn>, at: Channel) -> Result<ChannelRef<Txn>> {
    txn.write()
        .open_or_create_channel(&SmallString::from_str(at.name()))
        .map_err(pijul)
}

/// Collects each live vertex of a file, split into lines.
struct Collect<'a> {
    txn: &'a ArcTxn<Txn>,
    lines: Vec<(LineId, String)>,
    final_newline: bool,
    conflicts: usize,
}

impl VertexBuffer for Collect<'_> {
    fn output_line<E, F>(
        &mut self,
        key: Vertex<ChangeId>,
        contents: F,
    ) -> std::result::Result<(), E>
    where
        E: From<std::io::Error>,
        F: FnOnce(&mut [u8]) -> std::result::Result<(), E>,
    {
        let mut buf = vec![0u8; key.end - key.start];
        contents(&mut buf)?;
        let change: Hash = (*self
            .txn
            .read()
            .get_external(&key.change)
            .map_err(|e| std::io::Error::other(e.to_string()))?)
        .into();
        let change = change.to_base32();
        let mut offset = key.start.0.as_u64();
        for line in buf.split_inclusive(|b| *b == b'\n') {
            let text = String::from_utf8_lossy(line);
            self.lines.push((
                LineId::new(change.clone(), offset),
                text.strip_suffix('\n').unwrap_or(&text).to_string(),
            ));
            offset += line.len() as u64;
            self.final_newline = line.ends_with(b"\n");
        }
        Ok(())
    }

    fn output_conflict_marker<C: ChangeStore>(
        &mut self,
        marker: &str,
        _: usize,
        _: Option<(&C, &[&Hash])>,
    ) -> std::result::Result<(), std::io::Error> {
        if marker.starts_with(pijul_core::vertex_buffer::START_MARKER) {
            self.conflicts += 1;
        }
        Ok(())
    }
}
