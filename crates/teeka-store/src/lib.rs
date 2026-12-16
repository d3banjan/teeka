//! Teeka's store: one pijul-core repository per workspace, under `.teeka/`.
//!
//! This is the only crate that links pijul-core (GPL-2.0-or-later), so it
//! is GPL-3.0-or-later and `teeka-core` stays Apache-2.0. It gives every
//! line of every tracked document a permanent ID and hands the core what it
//! needs to resolve pointers. Design: `docs/teeka-store-spec.md`.
//!
//! The store never writes the user's documents. It records text it is
//! given, one file at a time, through an in-memory working copy.

pub mod handle;

use pijul_core::change::{Atom, Change, ChangeHeader, Hunk, Local, NewVertex};
use pijul_core::changestore::ChangeStore;
use pijul_core::changestore::filesystem::FileSystem;
use pijul_core::pristine::sanakirja::{MutTxn0, Pristine};
use pijul_core::pristine::{Base32, ChangePosition, EdgeFlags, Position};
use pijul_core::small_string::SmallString;
use pijul_core::vertex_buffer::VertexBuffer;
use pijul_core::working_copy::memory::Memory;
use pijul_core::{
    Algorithm, ArcTxn, ChangeId, ChannelRef, DEFAULT_SEPARATOR, GraphTxnT, Hash, MutTxnT,
    MutTxnTExt, RecordBuilder, TreeTxnT, TxnT, TxnTExt, Vertex,
};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use teeka_core::pointer::{Line, LineGraph, LineId, LineState, MoveMap};

/// Directory, under the workspace root, that holds the store.
pub const STORE_DIR: &str = ".teeka";

/// The layout of `.teeka/` this teeka reads and writes, recorded in
/// `.teeka/format`. A store of an older format is upgraded when it is
/// opened; a newer one is refused untouched. Raise it with every change to
/// what the store keeps on disk, and add the step that upgrades the
/// previous format to [`upgrade_format`]. A step that rewrites the truth (the
/// log, change files, proposals, sidecars) copies `.teeka/` aside first;
/// one that only changes the pristine can drop it, since it is a cache.
pub const FORMAT: u32 = 1;

/// Change files kept open at once by the change store.
const CHANGE_CACHE: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(std::io::Error),
    #[error("pristine: {0}")]
    Pristine(String),
    #[error("not a plain path inside the workspace: {0:?}")]
    BadPath(String),
    #[error("{0} is already tracked")]
    AlreadyTracked(String),
    #[error("{0} is already added by another open proposal")]
    AddedOnAnotherProposal(String),
    #[error("{0} is a file, so nothing can be added under it")]
    UnderAFile(String),
    #[error("{0} is a folder, so no file can be added in its place")]
    AFolder(String),
    #[error("{} is a symlink; the store stays inside the workspace", .0.display())]
    Symlink(PathBuf),
    #[error("{0} is not tracked")]
    NotTracked(String),
    #[error("the log names patch {} but its change file is not here (yet)", .0.to_base32())]
    MissingChange(Hash),
    #[error("{0} on disk is not the approved text")]
    NotBaked(String),
    #[error("unreadable sidecar for {0}")]
    BadSidecar(String),
    #[error("not a block of consecutive live lines here: {0}")]
    BadBlock(String),
    #[error("a move inserted {inserted} lines for {moved} moved ones")]
    MoveMismatch { moved: usize, inserted: usize },
    #[error("unreadable teeka metadata in patch {0}")]
    BadMetadata(String),
    #[error("a proposal needs an intent")]
    NoIntent,
    #[error("no open proposal {0}")]
    NoProposal(ProposalId),
    #[error("{0} is approved, but finishing it failed: {1}")]
    Approved(ProposalId, Box<Error>),
    #[error("a file {0} changes was changed since it was opened; merging is not supported yet")]
    NeedsMerge(ProposalId),
    #[error("unreadable proposal file for {0}")]
    BadProposal(ProposalId),
    #[error("unreadable proposal counter: {0:?}")]
    BadCounter(String),
    #[error("not a patch hash in .teeka/log: {0:?}")]
    BadLog(String),
    #[error(
        "this workspace's store is format {found}, made by a newer teeka; this teeka ({}) \
         reads up to format {supported}: install a newer teeka",
        env!("CARGO_PKG_VERSION")
    )]
    NewerFormat { found: u64, supported: u32 },
    #[error(
        "unreadable store format in .teeka/format: {0:?}; it must hold the number the \
         teeka that made this store wrote there (a store without the file counts as \
         the oldest format, so do not delete it)"
    )]
    BadFormat(String),
    #[error("{path} has {count} conflicts on {channel}")]
    Conflicted {
        path: String,
        channel: String,
        count: usize,
    },
}

/// Read the store's format and bring it to [`FORMAT`], or refuse a newer
/// one, before anything else in `.teeka/` is read or written. A store with
/// no `format` file is from before formats were recorded (format 0).
/// [`Store::open`] calls it; so must anything that reads or writes files
/// in `.teeka/` without opening the store. With `make`, a workspace with
/// no store yet gets `.teeka/` and its format now, before the caller
/// writes anything there; without, checking where there is no store makes
/// none.
pub fn upgrade_format(files: &handle::Root, make: bool) -> Result<()> {
    let rel = format!("{STORE_DIR}/format");
    let read = |files: &handle::Root| -> Result<u64> {
        let Some(bytes) = files.read(&rel)? else {
            return Ok(0);
        };
        let text = String::from_utf8_lossy(&bytes);
        let number = text.trim();
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::BadFormat(number.to_string()));
        }
        // Too many digits for a u64 is newer than any teeka.
        Ok(number.parse().unwrap_or(u64::MAX))
    };
    let found = read(files)?;
    if found > u64::from(FORMAT) {
        return Err(Error::NewerFormat {
            found,
            supported: FORMAT,
        });
    }
    if found == u64::from(FORMAT) || (!make && files.metadata(STORE_DIR)?.is_none()) {
        return Ok(());
    }
    // 0 to 1: the layout is unchanged; only the number is recorded. Each
    // writer writes its own whole file and renames it into place, so two
    // teeka runs opening the same store at once each leave `1`, never an
    // empty or half-written file.
    let tmp = format!(
        "{STORE_DIR}/.format.{}.{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    files.create_new(&tmp, format!("{FORMAT}\n").as_bytes(), false)?;
    if let Err(e) = files.rename(&tmp, &rel) {
        let _ = files.remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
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

/// Which state of the workspace to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    /// The approved state.
    Main,
    /// An open proposal: `main` as it was when the proposal was opened,
    /// plus the patches staged on it.
    Proposal(ProposalId),
}

impl Channel {
    /// The pijul channel name.
    pub fn name(self) -> String {
        match self {
            Channel::Main => "main".into(),
            Channel::Proposal(p) => format!("p/{p}"),
        }
    }
}

/// How a document on disk compares with what teeka last wrote or read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashCheck {
    /// The file is the approved text.
    Clean,
    /// The file is what teeka last wrote, but newer approved text is
    /// waiting to be written.
    Unbaked,
    /// The file was changed without teeka.
    External,
    /// The file is gone.
    Missing,
}

/// The hash a sidecar keeps of a document's bytes.
fn file_hash(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

/// A proposal's number, shown as `p<n>`. Numbers are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProposalId(pub u32);

impl std::fmt::Display for ProposalId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "p{}", self.0)
    }
}

impl std::str::FromStr for ProposalId {
    type Err = ();
    fn from_str(s: &str) -> std::result::Result<Self, ()> {
        s.strip_prefix('p')
            .and_then(|n| n.parse().ok())
            .map(ProposalId)
            .ok_or(())
    }
}

/// An open proposal, as kept in `.teeka/proposals/<id>.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub id: ProposalId,
    /// Why the proposal exists. Never empty.
    pub intent: String,
    /// How many patches `log` held when the proposal was forked from `main`.
    pub base: usize,
    /// Staged patches, in the order they were recorded.
    pub patches: Vec<Hash>,
}

impl Proposal {
    /// Header lines (`base <n>`, then one `patch <hash>` each), a blank
    /// line, then the intent as written.
    fn to_text(&self) -> String {
        let mut text = format!("base {}\n", self.base);
        for h in &self.patches {
            text += &format!("patch {}\n", h.to_base32());
        }
        text + "\n" + &self.intent + "\n"
    }

    fn from_text(id: ProposalId, text: &str) -> Option<Proposal> {
        let (header, intent) = text.split_once("\n\n")?;
        let mut lines = header.lines();
        let base = lines.next()?.strip_prefix("base ")?.parse().ok()?;
        let patches = lines
            .map(|l| Hash::from_base32(l.strip_prefix("patch ")?.as_bytes()))
            .collect::<Option<Vec<_>>>()?;
        Some(Proposal {
            id,
            intent: intent.strip_suffix('\n').unwrap_or(intent).into(),
            base,
            patches,
        })
    }
}

impl From<std::io::Error> for Error {
    /// A symlink the store's file handle refused is [`Error::Symlink`].
    fn from(e: std::io::Error) -> Error {
        match handle::symlink_in(&e) {
            Some(link) => Error::Symlink(link.to_path_buf()),
            None => Error::Io(e),
        }
    }
}

/// A workspace's store: the pijul pristine (a cache, rebuildable from the
/// change files) and the content-addressed change files (the truth).
pub struct Store {
    root: PathBuf,
    /// The workspace, opened once: the store's own files are read and
    /// written through it, never through a symlink.
    files: handle::Root,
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
    /// Open the store of the workspace at `root`, creating `root` and
    /// `.teeka/` on first use. `root` itself must not be a symlink; folders
    /// above it may be.
    pub fn open(root: impl AsRef<Path>) -> Result<Store> {
        let root = root.as_ref().to_path_buf();
        let dir = root.join(STORE_DIR);
        let files = handle::Root::create(&root)?;
        // A symlink here could send the store's writes anywhere: refused
        // up front. pijul opens `pristine` and `changes` by path itself;
        // the store's other files go through `files`, which never follows
        // one.
        for part in [
            "",
            "pristine",
            "changes",
            "proposals",
            "sidecars",
            "log",
            "ids",
            "imports",
        ] {
            not_a_symlink(&match part {
                "" => dir.clone(),
                _ => dir.join(part),
            })?;
        }
        // Before anything is made or opened in a store teeka may not
        // understand.
        upgrade_format(&files, true)?;
        let pristine_dir = dir.join("pristine");
        let changes_dir = dir.join("changes");
        // Made through the handle, so each new folder is synced into its
        // parent: `.teeka` itself too.
        files.create_dir_all(&format!("{STORE_DIR}/pristine"))?;
        files.create_dir_all(&format!("{STORE_DIR}/changes"))?;
        let pristine =
            Pristine::new(pristine_dir.join("db")).map_err(|e| Error::Pristine(e.to_string()))?;
        let changes = FileSystem::from_changes(changes_dir, CHANGE_CACHE);
        let mut store = Store {
            root,
            files,
            pristine,
            changes,
        };
        store.close_approved()?;
        if !store.in_step_with_log()? {
            store.rebuild()?;
        }
        Ok(store)
    }

    /// The workspace folder as the store opened it. Files written beside
    /// the store go through this handle, so they land in the same folder
    /// the store checks, even if the path is swapped in between.
    pub fn files(&self) -> &handle::Root {
        &self.files
    }

    /// Close any proposal whose staged patches are all in the log: an
    /// approve that stopped before it removed the proposal file.
    fn close_approved(&self) -> Result<()> {
        let log: HashSet<Hash> = self.log()?.into_iter().collect();
        for p in self.proposals()? {
            let proposal = self.proposal(p)?;
            if !proposal.patches.is_empty() && proposal.patches.iter().all(|h| log.contains(h)) {
                self.files.remove_file(&proposal_rel(p))?;
            }
        }
        Ok(())
    }

    /// Whether every channel in the pristine holds exactly the patches the
    /// truth says it should: `main` the log, each open proposal the log up
    /// to its base plus its staged patches.
    fn in_step_with_log(&self) -> Result<bool> {
        let log = self.log()?;
        if !self.holds(Channel::Main, &log)? {
            return Ok(false);
        }
        // A proposal channel without a proposal file was closed by a deny
        // or approve whose pristine commit never happened.
        let open: HashSet<String> = self
            .proposals()?
            .into_iter()
            .map(|p| Channel::Proposal(p).name())
            .collect();
        {
            let txn = self.txn()?;
            let t = txn.read();
            for c in t.channels(&SmallString::from_str("p/")).map_err(pijul)? {
                let name = pijul_core::ChannelTxnT::name(&*t, &*c.read()).to_string();
                if name.starts_with("p/") && !open.contains(&name) {
                    return Ok(false);
                }
            }
        }
        for p in self.proposals()? {
            if !self.holds(Channel::Proposal(p), &self.expected(&log, p)?)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The patches proposal `p`'s channel should hold, in apply order.
    fn expected(&self, log: &[Hash], p: ProposalId) -> Result<Vec<Hash>> {
        let proposal = self.proposal(p)?;
        let base = log.get(..proposal.base).ok_or(Error::BadProposal(p))?;
        Ok(base.iter().chain(&proposal.patches).copied().collect())
    }

    /// Whether channel `at` exists and holds as many patches as `patches`,
    /// ending with the same one. Patches only reach a channel through the
    /// store, which writes each down, so that is enough.
    fn holds(&self, at: Channel, patches: &[Hash]) -> Result<bool> {
        let txn = self.txn()?;
        let channel = match open_channel(&txn, at) {
            Ok(channel) => channel,
            Err(Error::NoProposal(_)) => return Ok(false),
            Err(e) => return Err(e),
        };
        let t = txn.read();
        let c = channel.read();
        let at = |n: u64| -> Result<Option<Hash>> {
            let Some(entry) = pijul_core::pristine::changeid_log(&*t, &*c, n.into())
                .map_err(pijul)?
                .next()
            else {
                return Ok(None);
            };
            let (pos, pair) = entry.map_err(pijul)?;
            if u64::from(*pos) != n {
                return Ok(None);
            }
            Ok(Some(Hash::from(*t.get_external(&pair.a).map_err(pijul)?)))
        };
        Ok(match patches.last() {
            None => at(0)?.is_none(),
            Some(last) => {
                let n = patches.len() as u64;
                at(n - 1)?.as_ref() == Some(last) && at(n)?.is_none()
            }
        })
    }

    /// Throw the pristine away and build it again from the truth: apply
    /// `log` in order to `main` and restore the file tree from it, then
    /// rebuild each open proposal from its base and staged patches.
    fn rebuild(&mut self) -> Result<()> {
        let dir = self.root.join(STORE_DIR).join("pristine");
        // Close the old database before deleting it.
        self.pristine = Pristine::new_anon().map_err(pijul)?;
        // Through the handle: `.teeka` was checked when the store opened,
        // and a symlink swapped in since must not take the delete with it.
        self.files
            .remove_dir_all(&format!("{STORE_DIR}/pristine"))?;
        self.files
            .create_dir_all(&format!("{STORE_DIR}/pristine"))?;
        self.pristine = Pristine::new(dir.join("db")).map_err(pijul)?;
        let log = self.log()?;
        let txn = self.txn()?;
        let main = open_channel(&txn, Channel::Main)?;
        self.apply_all(&txn, &main, &log)?;
        let mut channels = Vec::new();
        for p in self.proposals()? {
            let channel = txn
                .write()
                .open_or_create_channel(&SmallString::from_str(&Channel::Proposal(p).name()))
                .map_err(pijul)?;
            self.apply_all(&txn, &channel, &self.expected(&log, p)?)?;
            channels.push(channel);
        }
        // Applying patches fills the graph but not the tree of tracked
        // paths; outputting a channel into a throwaway working copy does,
        // but it also drops every path that channel lacks. So output each
        // proposal and note the files it binds, output `main` last, and put
        // back the files only proposals have.
        let mut only_proposals = BTreeMap::new();
        for channel in &channels {
            output_tree(&self.changes, &txn, channel)?;
            only_proposals.extend(tree_files(&txn)?);
        }
        output_tree(&self.changes, &txn, &main)?;
        for path in tree_files(&txn)?.keys() {
            only_proposals.remove(path);
        }
        for (path, position) in only_proposals {
            let mut t = txn.write();
            let inode = t.add_file(&path, 0).map_err(pijul)?;
            pijul_core::pristine::put_inodes_with_rev(&mut *t, &inode, &position).map_err(pijul)?;
        }
        drop(main);
        txn.commit().map_err(pijul)?;
        Ok(())
    }

    fn apply_all(
        &self,
        txn: &ArcTxn<Txn>,
        channel: &ChannelRef<Txn>,
        patches: &[Hash],
    ) -> Result<()> {
        for hash in patches {
            if !self.changes.has_change(hash) {
                return Err(Error::MissingChange(*hash));
            }
            txn.write()
                .apply_change(&self.changes, &mut *channel.write(), hash)
                .map_err(pijul)?;
        }
        Ok(())
    }

    /// The pristine's Merkle state of `at`. It depends on the order patches
    /// were applied, so it is only comparable on one machine.
    pub fn state(&self, at: Channel) -> Result<String> {
        let txn = self.txn()?;
        let channel = open_channel(&txn, at)?;
        let merkle =
            pijul_core::pristine::current_state(&*txn.read(), &*channel.read()).map_err(pijul)?;
        Ok(merkle.to_base32())
    }

    /// The workspace root this store belongs to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Start tracking `path` with `text` as its first version, recorded on
    /// the approved state. Returns the patch hash.
    pub fn track(&mut self, path: &str, text: &str) -> Result<Hash> {
        check_path(path)?;
        // Checked before anything is recorded, so a refusal changes nothing.
        self.check_sidecar_path(path)?;
        let txn = self.txn()?;
        if pijul_core::fs::find_inode(&*txn.read(), path).is_ok() {
            return Err(Error::AlreadyTracked(path.into()));
        }
        txn.write().add_file(path, 0).map_err(pijul)?;
        let channel = open_channel(&txn, Channel::Main)?;
        let hash = self.record(
            &txn,
            &channel,
            path,
            text,
            Meta {
                message: "track",
                kind: "track",
                commit: None,
                removes: &[],
                moves: None,
            },
        )?;
        drop(channel);
        self.append_log(&[hash])?;
        txn.commit().map_err(pijul)?;
        self.write_sidecar(path, text.as_bytes())?;
        Ok(hash)
    }

    /// Record `text` as the new approved version of `path`, bypassing any
    /// proposal: the patch for an edit made outside teeka. Returns `None`
    /// when the text is unchanged.
    pub fn record_external(&mut self, path: &str, text: &str) -> Result<Option<Hash>> {
        if self.render(path, Channel::Main)?.text() == text {
            // Nothing to record, but the file now holds this text.
            self.write_sidecar(path, text.as_bytes())?;
            return Ok(None);
        }
        let txn = self.txn()?;
        let channel = open_channel(&txn, Channel::Main)?;
        let hash = self.record(
            &txn,
            &channel,
            path,
            text,
            Meta {
                message: "external edit",
                kind: "external",
                commit: None,
                removes: &[],
                moves: None,
            },
        )?;
        drop(channel);
        self.append_log(&[hash])?;
        txn.commit().map_err(pijul)?;
        self.write_sidecar(path, text.as_bytes())?;
        Ok(Some(hash))
    }

    /// Compare `path` on disk with the hash in its sidecar, and with the
    /// approved text. Every command runs this first.
    pub fn check(&self, path: &str) -> Result<HashCheck> {
        check_path(path)?;
        let expected = match self.read_sidecar(path) {
            Ok(hash) => hash,
            // A file approved but not yet written has no sidecar: missing
            // until teeka writes it, and not teeka's if something else did.
            Err(Error::NotTracked(_)) => {
                self.render(path, Channel::Main)?;
                return Ok(if self.on_disk(path)? {
                    HashCheck::External
                } else {
                    HashCheck::Missing
                });
            }
            Err(e) => return Err(e),
        };
        // A symlink or folder in the file's place, or a symlink on the
        // way to it, is not teeka's.
        let bytes = match self.files.read(path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(HashCheck::Missing),
            Err(e) if handle::symlink_in(&e).is_some() || handle::not_a_file_in(&e).is_some() => {
                return Ok(HashCheck::External);
            }
            Err(e) => return Err(e.into()),
        };
        if file_hash(&bytes) != expected {
            return Ok(HashCheck::External);
        }
        let approved = self.render(path, Channel::Main)?.text();
        Ok(if approved.as_bytes() == bytes {
            HashCheck::Clean
        } else {
            HashCheck::Unbaked
        })
    }

    /// Whether anything is at `path`: a symlink there or on the way counts.
    fn on_disk(&self, path: &str) -> Result<bool> {
        match self.files.metadata(path) {
            Ok(found) => Ok(found.is_some()),
            Err(e) if handle::symlink_in(&e).is_some() => Ok(true),
            Err(e) => Err(e.into()),
        }
    }

    /// Record that `path` on disk now holds the approved text, after the
    /// CLI wrote it. Fails with [`Error::NotBaked`] if it does not.
    pub fn baked(&mut self, path: &str) -> Result<()> {
        check_path(path)?;
        let approved = self.render(path, Channel::Main)?.text();
        let bytes = self
            .files
            .read(path)?
            .ok_or_else(|| Error::NotBaked(path.into()))?;
        if bytes != approved.as_bytes() {
            return Err(Error::NotBaked(path.into()));
        }
        self.write_sidecar(path, &bytes)
    }

    /// The file hash in `path`'s sidecar: front matter with one `hash` key.
    /// Refs and the pointer index will join it later.
    fn read_sidecar(&self, path: &str) -> Result<String> {
        let Some(text) = self.files.read_to_string(&sidecar_rel(path))? else {
            return Err(Error::NotTracked(path.into()));
        };
        text.strip_prefix("---\n")
            .and_then(|t| t.split("\n---").next())
            .and_then(|fm| fm.lines().find_map(|l| l.strip_prefix("hash: ")))
            .map(str::to_string)
            .ok_or_else(|| Error::BadSidecar(path.into()))
    }

    /// Refuse a sidecar path that runs through a symlink, before anything
    /// is recorded; the write itself never follows one either.
    fn check_sidecar_path(&self, path: &str) -> Result<()> {
        let rel = sidecar_rel(path);
        match self.files.metadata(&rel)? {
            Some(m) if m.file_type().is_symlink() => Err(Error::Symlink(self.root.join(rel))),
            _ => Ok(()),
        }
    }

    fn write_sidecar(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let text = format!("---\nhash: {}\n---\n", file_hash(bytes));
        Ok(self.files.write(&sidecar_rel(path), text.as_bytes())?)
    }

    /// Open a proposal forked from `main`. Every patch staged on it carries
    /// `intent` as its message, so the intent cannot be empty.
    pub fn open_proposal(&mut self, intent: &str) -> Result<ProposalId> {
        if intent.trim().is_empty() {
            return Err(Error::NoIntent);
        }
        let id = self.next_proposal_id()?;
        let proposal = Proposal {
            id,
            intent: intent.into(),
            base: self.log()?.len(),
            patches: Vec::new(),
        };
        let txn = self.txn()?;
        let main = open_channel(&txn, Channel::Main)?;
        txn.write()
            .fork(&main, &SmallString::from_str(&Channel::Proposal(id).name()))
            .map_err(pijul)?;
        drop(main);
        txn.commit().map_err(pijul)?;
        self.write_proposal(&proposal)?;
        Ok(id)
    }

    /// Record `text` as the new state of `path` on proposal `p`. Returns
    /// `None` when it equals the proposal's current render.
    pub fn stage_text(&mut self, p: ProposalId, path: &str, text: &str) -> Result<Option<Hash>> {
        let mut proposal = self.proposal(p)?;
        let at = Channel::Proposal(p);
        if self.render(path, at)?.text() == text {
            return Ok(None);
        }
        let txn = self.txn()?;
        let channel = open_channel(&txn, at)?;
        let hash = self.record(
            &txn,
            &channel,
            path,
            text,
            Meta {
                message: &proposal.intent,
                kind: "edit",
                commit: Some(p),
                removes: &[],
                moves: None,
            },
        )?;
        drop(channel);
        // The proposal file is the truth, so it goes first: if the commit
        // never happens, the rebuild applies the patch it lists.
        proposal.patches.push(hash);
        self.write_proposal(&proposal)?;
        txn.commit().map_err(pijul)?;
        Ok(Some(hash))
    }

    /// Add `path`, a file the store does not track, with `text` on proposal
    /// `p`. It reaches `main` when the proposal is approved; until then,
    /// only the proposal has it. Returns the patch hash.
    pub fn stage_new(&mut self, p: ProposalId, path: &str, text: &str) -> Result<Hash> {
        let hashes = self.stage_new_files(p, &[(path, text)])?;
        Ok(hashes[0])
    }

    /// [`Store::stage_new`] for many files at once, all or none: if one
    /// cannot be added, the proposal is left as it was. One patch per
    /// file, in order; the proposal file is written once, and what the
    /// workspace holds is read once.
    pub fn stage_new_files(&mut self, p: ProposalId, files: &[(&str, &str)]) -> Result<Vec<Hash>> {
        self.stage_files(p, files, &[])
    }

    /// Whether [`Store::stage_new_files`] would add each of `paths` on a
    /// new proposal, checked without opening one: the same refusals
    /// (tracked already, a folder, under a file, added or with a parent
    /// folder only another open proposal adds), so a caller can refuse
    /// before it opens anything.
    pub fn check_new_files(&self, paths: &[&str]) -> Result<()> {
        self.check_new(None, paths)
    }

    /// [`Store::check_new_files`] for adding `paths` to open proposal
    /// `p`: what `p` already holds counts as its own, as
    /// [`Store::stage_files`] counts it.
    pub fn check_new_files_on(&self, p: ProposalId, paths: &[&str]) -> Result<()> {
        self.proposal(p)?;
        self.check_new(Some(p), paths)
    }

    fn check_new(&self, on: Option<ProposalId>, paths: &[&str]) -> Result<()> {
        for path in paths {
            check_path(path)?;
        }
        let txn = self.txn()?;
        let mut here = vec![open_channel(&txn, Channel::Main)?];
        here.extend(
            on.map(|p| open_channel(&txn, Channel::Proposal(p)))
                .transpose()?,
        );
        let mut alive = self.files_alive_on(&txn, &here)?;
        let mut open = Vec::new();
        for q in self.proposals()? {
            if Some(q) != on {
                open.push(open_channel(&txn, Channel::Proposal(q))?);
            }
        }
        let theirs = self.files_alive_on(&txn, &open)?;
        for path in paths {
            check_new_file(&txn, &alive, &theirs, path)?;
            alive.push(path.to_string());
        }
        Ok(())
    }

    /// [`Store::stage_new_files`] for `new`, then [`Store::stage_text`]
    /// for each of `edits` (tracked files and their new text), all in one
    /// transaction with the proposal file written once: all or none, so a
    /// run cut short never leaves the proposal with part of the set. An
    /// edit whose text is already the proposal's is left out, as
    /// [`Store::stage_text`] leaves it out.
    pub fn stage_files(
        &mut self,
        p: ProposalId,
        new: &[(&str, &str)],
        edits: &[(&str, &str)],
    ) -> Result<Vec<Hash>> {
        for (path, _) in new.iter().chain(edits) {
            check_path(path)?;
        }
        let mut proposal = self.proposal(p)?;
        let at = Channel::Proposal(p);
        let mut changed = Vec::new();
        for &(path, text) in edits {
            if self.render(path, at)?.text() != text {
                changed.push((path, text));
            }
        }
        let txn = self.txn()?;
        // What `main` and this proposal hold, and what the other open
        // proposals add, read once; each staged file joins `alive`.
        let here = [open_channel(&txn, Channel::Main)?, open_channel(&txn, at)?];
        let mut alive = self.files_alive_on(&txn, &here)?;
        let mut others = Vec::new();
        for q in self.proposals()? {
            if Channel::Proposal(q) != at {
                others.push(open_channel(&txn, Channel::Proposal(q))?);
            }
        }
        let theirs = self.files_alive_on(&txn, &others)?;
        let mut hashes = Vec::new();
        for (path, text) in new {
            check_new_file(&txn, &alive, &theirs, path)?;
            txn.write().add_file(path, 0).map_err(pijul)?;
            let channel = open_channel(&txn, at)?;
            hashes.push(self.record(
                &txn,
                &channel,
                path,
                text,
                Meta {
                    message: &proposal.intent,
                    kind: "new",
                    commit: Some(p),
                    removes: &[],
                    moves: None,
                },
            )?);
            alive.push(path.to_string());
        }
        let alive: HashSet<String> = alive.into_iter().collect();
        for (path, text) in changed {
            if !alive.contains(path) {
                return Err(Error::NotTracked(path.to_string()));
            }
            let channel = open_channel(&txn, at)?;
            hashes.push(self.record(
                &txn,
                &channel,
                path,
                text,
                Meta {
                    message: &proposal.intent,
                    kind: "edit",
                    commit: Some(p),
                    removes: &[],
                    moves: None,
                },
            )?);
        }
        // Nothing is kept until here: a failure above drops the
        // transaction, and the change files it wrote are never named.
        proposal.patches.extend(&hashes);
        self.write_proposal(&proposal)?;
        txn.commit().map_err(pijul)?;
        Ok(hashes)
    }

    /// Move the lines `block` (first to last, inclusive) of `path` on
    /// proposal `p` to just before the line `before`, or to the end. This
    /// records two patches: a `move-out` that only deletes the block, then
    /// a `move-in` that only inserts the same text, carrying a map from
    /// each old line ID to its new one. The insert is built from the
    /// block itself, one new vertex at the destination, so it is exactly
    /// the block whatever lines sit around it. The delete comes from a
    /// diff: beside an equal line (a blank line, say) it may take that
    /// line instead of the block's own; the text is the same, and the
    /// map still leads each old ID to its copy.
    ///
    /// A file without a final newline gains one when the block holds its
    /// last line. When the block goes to the end, the old last line gains
    /// a newline, which rewrites it (it gets a new ID), and the file still
    /// ends without one, unless the block's last line is empty: an empty
    /// line can only end a file with a newline after it.
    pub fn stage_move(
        &mut self,
        p: ProposalId,
        path: &str,
        block: RangeInclusive<LineId>,
        before: Option<&LineId>,
    ) -> Result<[Hash; 2]> {
        let at = Channel::Proposal(p);
        let r = self.render(path, at)?;
        let pos = |id: &LineId| r.lines.iter().position(|(l, _)| l == id);
        let (first, last) = locate(&r, &block)?;
        let dest = match before {
            Some(id) => pos(id).ok_or_else(|| Error::BadBlock(format!("before {id}")))?,
            None => r.lines.len(),
        };
        if (first..=last + 1).contains(&dest) {
            return Err(Error::BadBlock(format!(
                "{}..={} already sits there",
                block.start(),
                block.end()
            )));
        }
        let moved: Vec<LineId> = r.lines[first..=last]
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        let texts: Vec<&str> = r.lines.iter().map(|(_, t)| t.as_str()).collect();
        // A file without a final newline keeps it missing where it can. If
        // the block holds the last line, the line now last already ends
        // in a newline, so the file gains one. If the block goes to the
        // end, the old last line needs a newline first (a rewrite, as for
        // any edit that adds one), and the block ends the file without.
        let holds_last = last + 1 == r.lines.len();
        let out_newline = r.final_newline || holds_last || dest == r.lines.len();
        // An empty line can only end the file with a newline after it.
        let ends_empty = texts[last].is_empty() && dest == r.lines.len();
        let in_newline = r.final_newline || holds_last || ends_empty;
        let without: Vec<&str> = [&texts[..first], &texts[last + 1..]].concat();
        let insert_at = if dest > last {
            dest - (last + 1 - first)
        } else {
            dest
        };
        let mut with = without.clone();
        with.splice(insert_at..insert_at, texts[first..=last].iter().copied());
        let join = |lines: &[&str], newline: bool| {
            let mut t = lines.join("\n");
            if newline && !lines.is_empty() {
                t.push('\n');
            }
            t
        };

        let mut proposal = self.proposal(p)?;
        let txn = self.txn()?;
        let channel = open_channel(&txn, at)?;
        let out = self.record(
            &txn,
            &channel,
            path,
            &join(&without, out_newline),
            Meta {
                message: &proposal.intent,
                kind: "move-out",
                commit: Some(p),
                removes: &moved,
                moves: None,
            },
        )?;
        // The lines as the move-out left them, around the insert.
        let around = self.render_in(&txn, &channel, path, at)?.lines;
        let mut block = texts[first..=last].join("\n");
        if in_newline || insert_at < without.len() {
            block.push('\n');
        }
        let inn = self.record(
            &txn,
            &channel,
            path,
            &join(&with, in_newline),
            Meta {
                message: &proposal.intent,
                kind: "move-in",
                commit: Some(p),
                removes: &[],
                moves: Some(Placement {
                    old: &moved,
                    text: &block,
                    around: &around,
                    at: insert_at,
                }),
            },
        )?;
        drop(channel);
        proposal.patches.extend([out, inn]);
        self.write_proposal(&proposal)?;
        txn.commit().map_err(pijul)?;
        Ok([out, inn])
    }

    /// Swap the lines `a` and `b` of `path` on proposal `p`; the order the
    /// two blocks are given in does not matter. Neighbouring blocks take
    /// one move (the later block goes before the earlier one); others take
    /// two (the later block goes where the earlier one was, then the
    /// earlier block goes where the later one was). Lines between them
    /// keep their IDs. Returns the patches, two per move.
    ///
    /// Both blocks are checked before anything is recorded, so a refused
    /// swap leaves the proposal as it was.
    pub fn stage_swap(
        &mut self,
        p: ProposalId,
        path: &str,
        a: RangeInclusive<LineId>,
        b: RangeInclusive<LineId>,
    ) -> Result<Vec<Hash>> {
        let r = self.render(path, Channel::Proposal(p))?;
        let (pa, pb) = (locate(&r, &a)?, locate(&r, &b)?);
        let ((x, px), (y, py)) = if pa.0 < pb.0 {
            ((a, pa), (b, pb))
        } else {
            ((b, pb), (a, pa))
        };
        if px.1 >= py.0 {
            return Err(Error::BadBlock(format!(
                "{}..={} overlaps {}..={}",
                x.start(),
                x.end(),
                y.start(),
                y.end()
            )));
        }
        let mut patches = Vec::from(self.stage_move(p, path, y.clone(), Some(x.start()))?);
        if px.1 + 1 != py.0 {
            let after_y = r.lines.get(py.1 + 1).map(|(id, _)| id.clone());
            patches.extend(self.stage_move(p, path, x, after_y.as_ref())?);
        }
        Ok(patches)
    }

    /// Put `blocks` of `path` on proposal `p` in the order given, with as
    /// few moves as possible: the longest run of blocks already in that
    /// order stays, and every other block moves to just after the block
    /// that should precede it (the first one, to just before the first
    /// block that stays). Lines outside the blocks do not move, so a block
    /// that moves goes right after its predecessor's last line, ahead of
    /// any such lines that followed the predecessor. Blocks that stay keep
    /// their IDs. Returns the
    /// patches, two per move; none if the blocks are already in order.
    ///
    /// The blocks are checked before anything is recorded, so a refused
    /// reorder leaves the proposal as it was.
    pub fn stage_reorder(
        &mut self,
        p: ProposalId,
        path: &str,
        blocks: &[RangeInclusive<LineId>],
    ) -> Result<Vec<Hash>> {
        let at = Channel::Proposal(p);
        let r = self.render(path, at)?;
        let spans = blocks
            .iter()
            .map(|b| locate(&r, b))
            .collect::<Result<Vec<_>>>()?;
        let mut sorted: Vec<_> = spans.iter().zip(blocks).collect();
        sorted.sort_by_key(|(span, _)| span.0);
        for pair in sorted.windows(2) {
            let ((x, a), (y, b)) = (pair[0], pair[1]);
            if x.1 >= y.0 {
                return Err(Error::BadBlock(format!(
                    "{}..={} overlaps {}..={}",
                    a.start(),
                    a.end(),
                    b.start(),
                    b.end()
                )));
            }
        }
        let stays = increasing_run(&spans.iter().map(|s| s.0).collect::<Vec<_>>());
        let Some(&first_stay) = stays.iter().next() else {
            return Ok(Vec::new());
        };

        let mut current = blocks.to_vec();
        let mut patches = Vec::new();
        for k in (0..blocks.len()).filter(|k| !stays.contains(k)) {
            let r = self.render(path, at)?;
            let (first, last) = locate(&r, &current[k])?;
            let before = if k == 0 {
                Some(current[first_stay].start().clone())
            } else {
                let (_, pred_last) = locate(&r, &current[k - 1])?;
                r.lines.get(pred_last + 1).map(|(id, _)| id.clone())
            };
            let dest = before
                .as_ref()
                .and_then(pos_in(&r))
                .unwrap_or(r.lines.len());
            // Already in place, behind blocks that moved before it.
            if (first..=last + 1).contains(&dest) {
                continue;
            }
            patches.extend(self.stage_move(p, path, current[k].clone(), before.as_ref())?);
            // The block's lines are new lines now, just before `before`.
            let r = self.render(path, at)?;
            let end = before
                .as_ref()
                .and_then(pos_in(&r))
                .unwrap_or(r.lines.len());
            let start = end - (last + 1 - first);
            current[k] = r.lines[start].0.clone()..=r.lines[end - 1].0.clone();
        }
        Ok(patches)
    }

    /// Approve proposal `p`: apply its patches to `main` in order, log
    /// them, and close the proposal. There is no merging yet: if a patch
    /// approved since the proposal was opened touched any file the proposal
    /// changes, this fails with [`Error::NeedsMerge`] and changes nothing.
    /// Patches on other files do not get in the way.
    ///
    /// The truth is written before the pristine commits: first the log,
    /// then the proposal file is removed. A crash between the two leaves a
    /// proposal whose patches are all logged, which the next open closes;
    /// a crash before the commit leaves the pristine behind, which the
    /// next open rebuilds. A failure once the patches are logged is
    /// [`Error::Approved`]: the proposal stands, and this `Store` should be
    /// opened again before it is used.
    pub fn approve(&mut self, p: ProposalId) -> Result<Vec<Hash>> {
        let proposal = self.proposal(p)?;
        let log = self.log()?;
        let since = log.get(proposal.base..).ok_or(Error::BadProposal(p))?;
        let logged_before = log.len();
        if !self.touched_since(&proposal, since)?.is_empty() {
            return Err(Error::NeedsMerge(p));
        }
        let txn = self.txn()?;
        let main = open_channel(&txn, Channel::Main)?;
        for hash in &proposal.patches {
            txn.write()
                .apply_change(&self.changes, &mut *main.write(), hash)
                .map_err(pijul)?;
        }
        drop(main);
        self.drop_proposal_channel(&txn, p)?;
        if let Err(e) = self.append_log(&proposal.patches) {
            // The log is replaced before its folder is synced: if that
            // last step failed, the patches are logged all the same.
            // An empty proposal leaves the log as it was, which says nothing
            // about whether this write landed.
            let logged = self.log().is_ok_and(|log| {
                !proposal.patches.is_empty()
                    && log.len() == logged_before + proposal.patches.len()
                    && log.ends_with(&proposal.patches)
            });
            return Err(match logged {
                true => Error::Approved(p, Box::new(e)),
                false => e,
            });
        }
        // Logged is approved. What is left only tidies up: a proposal file
        // left open is closed, and a pristine out of step rebuilt, the next
        // time the store opens.
        let finish = || -> Result<()> {
            self.files.remove_file(&proposal_rel(p))?;
            txn.commit().map_err(pijul)
        };
        finish().map_err(|e| Error::Approved(p, Box::new(e)))?;
        Ok(proposal.patches)
    }

    /// Deny proposal `p`: drop its channel and close it. Its change files
    /// stay in the change store until they are pruned.
    pub fn deny(&mut self, p: ProposalId) -> Result<()> {
        self.proposal(p)?;
        let txn = self.txn()?;
        self.drop_proposal_channel(&txn, p)?;
        // Closing the proposal file is the denial; a channel left behind
        // by a crash is dropped on the next open.
        self.files.remove_file(&proposal_rel(p))?;
        self.untrack_orphans(&txn, &[p])?;
        txn.commit().map_err(pijul)?;
        Ok(())
    }

    /// Take out of the shared tree of paths every file that no channel
    /// has any more: files only a denied proposal added. Channels in
    /// `closed` count as gone.
    fn untrack_orphans(&self, txn: &ArcTxn<Txn>, closed: &[ProposalId]) -> Result<()> {
        let mut channels = vec![open_channel(txn, Channel::Main)?];
        for p in self.proposals()? {
            if !closed.contains(&p) {
                channels.push(open_channel(txn, Channel::Proposal(p))?);
            }
        }
        let alive: HashSet<String> = self.files_alive_on(txn, &channels)?.into_iter().collect();
        let mut orphans = Vec::new();
        {
            let t = txn.read();
            for entry in pijul_core::fs::iter_working_copy(&*t, pijul_core::Inode::ROOT) {
                let (_, path, is_dir) = entry.map_err(pijul)?;
                if !is_dir && !alive.contains(&path) {
                    orphans.push(path);
                }
            }
        }
        for path in orphans {
            pijul_core::fs::remove_file(&mut *txn.write(), &path).map_err(pijul)?;
        }
        Ok(())
    }

    /// The files `patches` change, each named by the vertex that stands
    /// for the file (as [`Store::file_key`] gives it).
    fn files_touched(&self, patches: &[Hash]) -> Result<HashSet<(Hash, ChangePosition)>> {
        let mut files = HashSet::new();
        for &hash in patches {
            let change = self.changes.get_change(&hash)?;
            for hunk in &change.changes {
                // A new file's name and inode atoms point at its parent
                // directory, which other patches may add files to as well:
                // key it by its own inode, which exists even if it is empty.
                if let Hunk::FileAdd {
                    add_inode: Atom::NewVertex(v),
                    ..
                } = hunk
                {
                    files.insert((hash, v.start));
                    continue;
                }
                for atom in hunk.iter() {
                    let inode = match atom {
                        Atom::NewVertex(v) => v.inode,
                        Atom::EdgeMap(e) => e.inode,
                    };
                    files.insert((inode.change.unwrap_or(hash), inode.pos));
                }
            }
        }
        Ok(files)
    }

    fn drop_proposal_channel(&self, txn: &ArcTxn<Txn>, p: ProposalId) -> Result<()> {
        txn.write()
            .drop_channel(&SmallString::from_str(&Channel::Proposal(p).name()))
            .map_err(pijul)?;
        Ok(())
    }

    /// The files tracked on `main`, sorted.
    pub fn tracked(&self) -> Result<Vec<String>> {
        let txn = self.txn()?;
        let main = open_channel(&txn, Channel::Main)?;
        self.files_alive_on(&txn, &[main])
    }

    /// The files proposal `p`'s patches change or add, sorted: the files
    /// to write once it is approved.
    pub fn changed_paths(&self, p: ProposalId) -> Result<Vec<String>> {
        let touched = self.files_touched(&self.proposal(p)?.patches)?;
        let txn = self.txn()?;
        let channel = open_channel(&txn, Channel::Proposal(p))?;
        let mut paths = Vec::new();
        for path in self.files_alive_on(&txn, &[channel])? {
            if touched.contains(&file_key_in(&txn, &path)?) {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    /// The files proposal `p` changes that a patch approved since it was
    /// opened changes too, sorted: [`Store::approve`] refuses `p` while
    /// there are any, since merging is not supported yet.
    pub fn approved_since(&self, p: ProposalId) -> Result<Vec<String>> {
        let proposal = self.proposal(p)?;
        let log = self.log()?;
        let since = log.get(proposal.base..).ok_or(Error::BadProposal(p))?;
        let both = self.touched_since(&proposal, since)?;
        let ours = self.changed_paths(p)?;
        let txn = self.txn()?;
        let mut paths = Vec::new();
        for path in ours {
            if both.contains(&file_key_in(&txn, &path)?) {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    /// The files (by key) that both `proposal`'s patches and the patches
    /// `since` touch: the test [`Store::approve`] refuses on and
    /// [`Store::approved_since`] names.
    fn touched_since(
        &self,
        proposal: &Proposal,
        since: &[Hash],
    ) -> Result<HashSet<(Hash, ChangePosition)>> {
        let ours = self.files_touched(&proposal.patches)?;
        Ok(self
            .files_touched(since)?
            .intersection(&ours)
            .copied()
            .collect())
    }

    /// The files in the shared tree of paths that are alive on any of
    /// `channels`, sorted.
    fn files_alive_on(
        &self,
        txn: &ArcTxn<Txn>,
        channels: &[ChannelRef<Txn>],
    ) -> Result<Vec<String>> {
        let t = txn.read();
        let mut paths = Vec::new();
        for entry in pijul_core::fs::iter_working_copy(&*t, pijul_core::Inode::ROOT) {
            let (inode, path, is_dir) = entry.map_err(pijul)?;
            if is_dir {
                continue;
            }
            let Some(v) = t.get_inodes(&inode, None).map_err(pijul)? else {
                continue;
            };
            for c in channels {
                if t.is_alive(&*c.read(), &v.inode_vertex()).map_err(pijul)? {
                    paths.push(path);
                    break;
                }
            }
        }
        paths.sort();
        Ok(paths)
    }

    /// The open proposal `p`.
    pub fn proposal(&self, p: ProposalId) -> Result<Proposal> {
        let Some(text) = self.files.read_to_string(&proposal_rel(p))? else {
            return Err(Error::NoProposal(p));
        };
        Proposal::from_text(p, &text).ok_or(Error::BadProposal(p))
    }

    /// The open proposals, oldest first.
    pub fn proposals(&self) -> Result<Vec<ProposalId>> {
        let mut ids = Vec::new();
        for name in self.files.names(PROPOSALS)? {
            if let Some(id) = name.strip_suffix(".md").and_then(|n| n.parse().ok()) {
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }

    fn write_proposal(&self, proposal: &Proposal) -> Result<()> {
        Ok(self
            .files
            .write(&proposal_rel(proposal.id), proposal.to_text().as_bytes())?)
    }

    /// The next unused proposal number, from a counter kept beside the
    /// proposals so that numbers of closed proposals are never reused.
    fn next_proposal_id(&self) -> Result<ProposalId> {
        let counter = format!("{PROPOSALS}/next");
        let next = match self.files.read_to_string(&counter)? {
            Some(n) => n.trim().parse().map_err(|_| Error::BadCounter(n))?,
            None => 1,
        };
        self.files
            .write(&counter, format!("{}\n", next + 1).as_bytes())?;
        Ok(ProposalId(next))
    }

    /// Hashes of the approved patches, in the order they were applied to
    /// `main`. With the change files, this is the truth the pristine is
    /// rebuilt from. A last line without its newline is an append that was
    /// cut short, and is not part of the log.
    pub fn log(&self) -> Result<Vec<Hash>> {
        let Some(text) = self.files.read_to_string(LOG)? else {
            return Ok(Vec::new());
        };
        let complete = &text[..text.rfind('\n').map_or(0, |i| i + 1)];
        complete
            .lines()
            .map(|l| Hash::from_base32(l.as_bytes()).ok_or_else(|| Error::BadLog(l.into())))
            .collect()
    }

    /// Append patches being applied to `main`, before the transaction that
    /// applies them commits. Their change files are saved by then, so if the
    /// commit never happens the log is ahead of the pristine and the patch
    /// is applied when the pristine is rebuilt; the other order would leave
    /// a patch on `main` that the log, and so every rebuild, drops.
    ///
    /// The log is rewritten and renamed into place, so it never holds part
    /// of a line; a torn tail from before is dropped.
    fn append_log(&self, hashes: &[Hash]) -> Result<()> {
        let lines: String = self
            .log()?
            .iter()
            .chain(hashes)
            .map(|h| h.to_base32() + "\n")
            .collect();
        Ok(self.files.write(LOG, lines.as_bytes())?)
    }

    /// Every live line of `path` on `at`, in order, with its permanent ID.
    /// Fails if the document has unresolved conflicts there.
    pub fn render(&self, path: &str, at: Channel) -> Result<Rendered> {
        let txn = self.txn()?;
        let channel = open_channel(&txn, at)?;
        self.render_in(&txn, &channel, path, at)
    }

    /// [`Store::render`] inside a transaction that may have recorded
    /// patches not yet committed.
    fn render_in(
        &self,
        txn: &ArcTxn<Txn>,
        channel: &ChannelRef<Txn>,
        path: &str,
        at: Channel,
    ) -> Result<Rendered> {
        let v0 = {
            let t = txn.read();
            let inode = pijul_core::fs::find_inode(&*t, path)
                .map_err(|_| Error::NotTracked(path.into()))?;
            let v0 = *t
                .get_inodes(&inode, None)
                .map_err(pijul)?
                .ok_or_else(|| Error::NotTracked(path.into()))?;
            // The tree of paths is shared by all channels; a file only a
            // proposal added is not on the others.
            if !t
                .is_alive(&*channel.read(), &v0.inode_vertex())
                .map_err(pijul)?
            {
                return Err(Error::NotTracked(path.into()));
            }
            v0
        };
        let mut out = Collect {
            txn,
            lines: Vec::new(),
            final_newline: false,
            conflicts: 0,
        };
        pijul_core::output::output_file(&self.changes, txn, channel, v0, &mut out)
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

    /// The store's view of `path` on `at`, for the core's pointer
    /// resolution. `heading` tells which lines are headings and at what
    /// level; [`markdown_heading`] does that for Markdown.
    ///
    /// Telling a tombstone from an unknown ID needs every line the file
    /// ever had. Those are cached per document, so this reads only the
    /// patches logged since the last view, plus a proposal's own.
    pub fn view(
        &self,
        path: &str,
        at: Channel,
        heading: impl Fn(&str) -> Option<u8>,
    ) -> Result<StoreView> {
        let rendered = self.render(path, at)?;
        let History { known, moves } = self.history(path, at)?;
        let lines: Vec<Line> = rendered
            .lines
            .into_iter()
            .map(|(id, text)| Line {
                heading: heading(&text),
                id,
                text,
            })
            .collect();
        let index = lines
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id.clone(), i))
            .collect();
        Ok(StoreView {
            lines,
            index,
            known,
            moves: moves.into_iter().collect(),
        })
    }

    /// Every line ID `path` has ever had on `at`, alive or not (the lines
    /// of each vertex that a patch on `at` added to this file), and the
    /// ID maps of the moves into it.
    ///
    /// For `main` these are cached in `.teeka/ids/<hash of path>.ids`
    /// along with how much of the log they cover, so only patches logged
    /// since are read. A proposal starts from `main`'s history at its base, when the
    /// cache covers exactly that, and adds its own patches.
    fn history(&self, path: &str, at: Channel) -> Result<History> {
        let file = self.file_key(path)?;
        let log = self.log()?;
        let (upto, own) = match at {
            Channel::Main => (log.len(), Vec::new()),
            Channel::Proposal(p) => {
                let proposal = self.proposal(p)?;
                (proposal.base, proposal.patches)
            }
        };
        let (mut history, from) = match self.read_cache(path, &log) {
            Some((n, h)) if n == upto || (at == Channel::Main && n < upto) => (h, n),
            _ => (History::default(), 0),
        };
        let base = log
            .get(..upto)
            .ok_or(Error::BadLog(format!("{upto} entries")))?;
        self.scan(&base[from..], file, &mut history)?;
        if at == Channel::Main && from != upto {
            // Only a cache: one that cannot be written costs time next
            // view, never this one.
            let _ = self.write_cache(path, base, &history);
        }
        self.scan(&own, file, &mut history)?;
        Ok(history)
    }

    /// The vertex that stands for `path` itself: the patch that added the
    /// file and the position in it. New lines of the file name it.
    fn file_key(&self, path: &str) -> Result<(Hash, ChangePosition)> {
        file_key_in(&self.txn()?, path)
    }

    /// Add to `history` every line that one of `patches` added to `file`,
    /// and the ID map of each of them that moved lines into it.
    fn scan(
        &self,
        patches: &[Hash],
        file: (Hash, ChangePosition),
        history: &mut History,
    ) -> Result<()> {
        for &hash in patches {
            let change = self.changes.get_change(&hash)?;
            let added = history.known.len();
            for hunk in &change.changes {
                for atom in hunk.iter() {
                    let Atom::NewVertex(v) = atom else { continue };
                    if (v.inode.change.unwrap_or(hash), v.inode.pos) != file {
                        continue;
                    }
                    let (start, end) = (v.start.0.as_u64() as usize, v.end.0.as_u64() as usize);
                    let mut offset = start;
                    for line in change.contents[start..end].split_inclusive(|b| *b == b'\n') {
                        history
                            .known
                            .insert(LineId::new(hash.to_base32(), offset as u64));
                        offset += line.len();
                    }
                }
            }
            if history.known.len() > added {
                history.moves.extend(move_map(&change, &hash)?);
            }
        }
        Ok(())
    }

    /// The cached history of `path` and how many log entries it covers, if
    /// the cache exists, is in this format and its last entry matches
    /// `log`. Anything else is treated as no cache.
    fn read_cache(&self, path: &str, log: &[Hash]) -> Option<(usize, History)> {
        let text = self.files.read_to_string(&cache_rel(path)).ok()??;
        let mut lines = text.lines();
        let mut header = lines.next()?.strip_prefix(CACHE_HEADER)?.split(' ');
        let n: usize = header.next()?.parse().ok()?;
        let last = header.next()?;
        let matches = match n {
            0 => last == "-",
            n => log.get(n - 1).is_some_and(|h| h.to_base32() == last),
        };
        if !matches {
            return None;
        }
        let mut history = History::default();
        for line in lines {
            match line.split_once(' ')? {
                ("move", pair) => {
                    let (old, new) = pair.split_once(' ')?;
                    history.moves.insert(parse_id(old)?, parse_id(new)?);
                }
                (change, offset) => {
                    history
                        .known
                        .insert(LineId::new(change, offset.parse().ok()?));
                }
            }
        }
        Some((n, history))
    }

    /// Write the history `path` has after the patches in `log`: a cache,
    /// written durably like the store's other files so a crash never
    /// leaves a half one to misread.
    fn write_cache(&self, path: &str, log: &[Hash], history: &History) -> Result<()> {
        let last = log.last().map_or("-".into(), |h| h.to_base32());
        let mut ids: Vec<_> = history.known.iter().collect();
        ids.sort_by(|a, b| (&a.change, a.offset).cmp(&(&b.change, b.offset)));
        let mut text = format!("{CACHE_HEADER}{} {last}\n", log.len());
        for id in ids {
            text += &format!("{} {}\n", id.change, id.offset);
        }
        for (old, new) in &history.moves {
            text += &format!("move {old} {new}\n");
        }
        Ok(self.files.write(&cache_rel(path), text.as_bytes())?)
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
        meta: Meta<'_>,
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
        let mut updatables = rec.updatables;
        let mut actions = rec
            .actions
            .into_iter()
            .map(|a| a.globalize(&*txn.read()).map_err(pijul))
            .collect::<Result<Vec<_>>>()?;
        let mut contents = std::mem::take(&mut *rec.contents.lock());
        let mut teeka = json!({ "kind": meta.kind });
        if let Some(p) = meta.commit {
            teeka["commit"] = p.to_string().into();
        }
        if !meta.removes.is_empty() {
            teeka["lines"] = meta.removes.iter().map(|id| id.to_string()).collect();
        }
        if let Some(place) = meta.moves {
            let file = file_key_in(txn, path)?;
            let (hunk, text, map) = move_in(&place, &actions, file, path)?;
            actions = vec![hunk];
            contents = text;
            updatables = Default::default();
            teeka["map"] = map;
        }
        let metadata = serde_json::to_vec(&json!({ "teeka": teeka }))
            .expect("a JSON literal always serialises");
        let mut change = Change::make_change(
            &*txn.read(),
            channel,
            actions,
            contents,
            ChangeHeader {
                message: meta.message.into(),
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
        // On disk before any proposal or log line names it: pijul renames
        // the change file into place without syncing.
        self.sync_change(&hash)?;
        pijul_core::apply::apply_local_change(
            &mut *txn.write(),
            channel,
            &change,
            &hash,
            &updatables,
        )
        .map_err(pijul)?;
        Ok(hash)
    }
}

impl Store {
    /// Flush change `hash`'s file, the folder it was renamed into, and
    /// that folder's entry in `changes/`. Opened by path, like pijul's
    /// own opens of `changes/` (out of the handle's reach, #10): through a
    /// swapped `.teeka` it would only flush a file elsewhere.
    fn sync_change(&self, hash: &Hash) -> Result<()> {
        let file = self.changes.filename(hash);
        // Windows flushes only a file opened for writing.
        std::fs::OpenOptions::new()
            .read(true)
            .write(cfg!(windows))
            .open(&file)?
            .sync_all()?;
        #[cfg(unix)]
        {
            let mut folder = file.parent();
            for _ in 0..2 {
                if let Some(dir) = folder {
                    std::fs::File::open(dir)?.sync_all()?;
                    folder = dir.parent();
                }
            }
        }
        Ok(())
    }
}

/// A `move-in` patch's one hunk, its contents and its `map`.
type MoveIn = (Hunk<Option<Hash>, Local>, Vec<u8>, serde_json::Value);

/// The hunk, contents and `map` of a `move-in` patch, built from the
/// block itself rather than taken from a text diff.
///
/// A diff of the file is pure insert, but beside equal lines (blank lines,
/// say) it may reuse an existing line, split the insert or place it a line
/// off. So the patch is one new vertex holding exactly the block's bytes,
/// between the line before its place (or the file's start) and the line
/// after it (if any), and each old ID maps to the line at the same place
/// in the block. Only the text encoding is taken from the diff.
fn move_in(
    place: &Placement<'_>,
    diffed: &[Hunk<Option<Hash>, Local>],
    file: (Hash, ChangePosition),
    path: &str,
) -> Result<MoveIn> {
    let mismatch = || Error::MoveMismatch {
        moved: place.old.len(),
        inserted: 0,
    };
    let encoding = diffed
        .iter()
        .find_map(|h| match h {
            Hunk::Edit { encoding, .. } | Hunk::Replacement { encoding, .. } => {
                Some(encoding.clone())
            }
            _ => None,
        })
        .ok_or_else(mismatch)?;
    let at = |id: &LineId, offset: usize| -> Result<Position<Option<Hash>>> {
        let hash = Hash::from_base32(id.change.as_bytes())
            .ok_or_else(|| Error::BadBlock(id.to_string()))?;
        Ok(Position {
            change: Some(hash),
            pos: ChangePosition((id.offset + offset as u64).into()),
        })
    };
    let inode = Position {
        change: Some(file.0),
        pos: file.1,
    };
    // A line's end is right after its newline; every line before the
    // block's place has one, since the move-out kept or added it.
    let up = match place.at.checked_sub(1) {
        None => inode,
        Some(i) => {
            let (id, text) = &place.around[i];
            at(id, text.len() + 1)?
        }
    };
    let down = match place.around.get(place.at) {
        Some((id, _)) => vec![at(id, 0)?],
        None => Vec::new(),
    };
    let mut contents = place.text.as_bytes().to_vec();
    let mut offsets = Vec::new();
    let mut offset = 0;
    for line in contents.split_inclusive(|b| *b == b'\n') {
        offsets.push(offset as u64);
        offset += line.len();
    }
    if offsets.len() != place.old.len() {
        return Err(Error::MoveMismatch {
            moved: place.old.len(),
            inserted: offsets.len(),
        });
    }
    let end = contents.len();
    contents.push(0);
    let hunk = Hunk::Edit {
        change: Atom::NewVertex(NewVertex {
            up_context: vec![up],
            down_context: down,
            flag: EdgeFlags::BLOCK,
            start: ChangePosition(0u64.into()),
            end: ChangePosition((end as u64).into()),
            inode,
        }),
        local: Local {
            path: path.into(),
            line: place.at + 1,
        },
        encoding,
    };
    let map = place
        .old
        .iter()
        .zip(offsets)
        .map(|(old, offset)| json!([old.to_string(), offset]))
        .collect();
    Ok((hunk, contents, map))
}

/// What a recorded patch says about itself: its header message, and the
/// noun and proposal that go under `teeka` in its metadata.
struct Meta<'a> {
    message: &'a str,
    kind: &'a str,
    commit: Option<ProposalId>,
    /// For a `move-out`: the IDs of the lines it removes.
    removes: &'a [LineId],
    /// For a `move-in`: where the moved lines go.
    moves: Option<Placement<'a>>,
}

/// Where a `move-in` puts a block: the block's old IDs in order, its
/// text, the live lines of the file just before the insert, and the index
/// among them that the block's first line takes.
struct Placement<'a> {
    old: &'a [LineId],
    text: &'a str,
    around: &'a [(LineId, String)],
    at: usize,
}

/// A document as the core sees it: live lines in order, and every line ID
/// the document has ever had, so that removed lines read as tombstones.
#[derive(Clone, Debug)]
pub struct StoreView {
    lines: Vec<Line>,
    index: HashMap<LineId, usize>,
    known: HashSet<LineId>,
    moves: MoveMap,
}

impl StoreView {
    /// Where moved lines went: old ID to new, from the ID map of every
    /// move into this document. Pass it to the core's `resolve`.
    pub fn moves(&self) -> &MoveMap {
        &self.moves
    }
}

/// Where `block` sits in `r`: the indices of its first and last line, if
/// both are live there and in that order.
fn locate(r: &Rendered, block: &RangeInclusive<LineId>) -> Result<(usize, usize)> {
    let pos = |id: &LineId| r.lines.iter().position(|(l, _)| l == id);
    match (pos(block.start()), pos(block.end())) {
        (Some(first), Some(last)) if first <= last => Ok((first, last)),
        _ => Err(Error::BadBlock(format!(
            "{}..={}",
            block.start(),
            block.end()
        ))),
    }
}

/// The index of `id` among the live lines of `r`.
fn pos_in(r: &Rendered) -> impl Fn(&LineId) -> Option<usize> + '_ {
    |id| r.lines.iter().position(|(l, _)| l == id)
}

/// Indices of a longest strictly increasing subsequence of `xs`; of
/// several, the one that ends earliest.
fn increasing_run(xs: &[usize]) -> std::collections::BTreeSet<usize> {
    let n = xs.len();
    let mut len = vec![1; n];
    let mut prev = vec![None; n];
    for i in 0..n {
        for j in 0..i {
            if xs[j] < xs[i] && len[j] + 1 > len[i] {
                len[i] = len[j] + 1;
                prev[i] = Some(j);
            }
        }
    }
    let mut run = std::collections::BTreeSet::new();
    let mut at = (0..n).rev().max_by_key(|&i| len[i]);
    while let Some(i) = at {
        run.insert(i);
        at = prev[i];
    }
    run
}

/// What a document's lines have been: every ID it ever had, and where
/// moved lines went.
#[derive(Default)]
struct History {
    known: HashSet<LineId>,
    moves: BTreeMap<LineId, LineId>,
}

/// First line of a cache file, before the log count. It names the format,
/// so a cache written by an older version is rebuilt rather than misread.
const CACHE_HEADER: &str = "v3 log ";

/// A line ID as `Display` writes it: `change@offset`.
fn parse_id(s: &str) -> Option<LineId> {
    let (change, offset) = s.rsplit_once('@')?;
    Some(LineId::new(change, offset.parse().ok()?))
}

/// The ID map a move-in patch carries in its metadata, as old ID to new
/// ID; empty for any other patch.
fn move_map(change: &Change, hash: &Hash) -> Result<Vec<(LineId, LineId)>> {
    let bad = || Error::BadMetadata(hash.to_base32());
    if change.hashed.metadata.is_empty() {
        return Ok(Vec::new());
    }
    let meta: serde_json::Value =
        serde_json::from_slice(&change.hashed.metadata).map_err(|_| bad())?;
    let teeka = &meta["teeka"];
    if teeka["kind"] != "move-in" {
        return Ok(Vec::new());
    }
    let pairs = teeka["map"].as_array().ok_or_else(bad)?;
    pairs
        .iter()
        .map(|pair| {
            let old = pair[0].as_str().and_then(parse_id).ok_or_else(bad)?;
            let offset = pair[1].as_u64().ok_or_else(bad)?;
            Ok((old, LineId::new(hash.to_base32(), offset)))
        })
        .collect()
}

impl LineGraph for StoreView {
    fn lines(&self) -> &[Line] {
        &self.lines
    }

    fn state(&self, id: &LineId) -> LineState {
        match self.index.get(id) {
            Some(&i) => LineState::Alive(i),
            None if self.known.contains(id) => LineState::Tombstoned,
            None => LineState::Unknown,
        }
    }
}

/// Markdown ATX heading level: one to six `#` after at most three spaces,
/// then a space or the end of the line. Fenced code is not tracked, so a
/// `#` comment inside a code block reads as a heading.
pub fn markdown_heading(line: &str) -> Option<u8> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let level = rest.len() - rest.trim_start_matches('#').len();
    let after = &rest[level..];
    ((1..=6).contains(&level) && (after.is_empty() || after.starts_with([' ', '\t'])))
        .then_some(level as u8)
}

/// Refuse a new `path` under a tracked file, or in a directory (the
/// workspace root included) that only another open proposal has
/// created: both proposals would create it, and pijul keeps only one
/// of the two, so a rebuild would lose the other's files. Once that
/// proposal is approved, the directory is on `main` and can be shared.
/// Why `path` cannot be added beside `alive` (files on `main` and the
/// proposal being staged) and `theirs` (files other open proposals add).
fn check_new_file(
    txn: &ArcTxn<Txn>,
    alive: &[String],
    theirs: &[String],
    path: &str,
) -> Result<()> {
    if pijul_core::fs::find_inode(&*txn.read(), path).is_ok() {
        // The tree of paths is shared, so a path another open proposal
        // adds is in it too, though not on `main` or this proposal. A
        // folder is in it as well.
        let inside = format!("{path}/");
        let mut all = alive.iter().chain(theirs);
        return Err(if alive.iter().any(|f| f == path) {
            Error::AlreadyTracked(path.to_string())
        } else if all.any(|f| f.starts_with(&inside)) {
            Error::AFolder(path.to_string())
        } else {
            Error::AddedOnAnotherProposal(path.to_string())
        });
    }
    check_new_parents(alive, theirs, path)
}

fn check_new_parents(alive: &[String], theirs: &[String], path: &str) -> Result<()> {
    let has = |files: &[String], dir: &str| match dir {
        "" => !files.is_empty(),
        _ => files.iter().any(|f| f.starts_with(&format!("{dir}/"))),
    };
    let mut dir = String::new();
    let mut parts = path.split('/').peekable();
    loop {
        if has(theirs, &dir) && !has(alive, &dir) {
            return Err(Error::AddedOnAnotherProposal(match dir.as_str() {
                "" => "the workspace root".into(),
                _ => dir,
            }));
        }
        let Some(part) = parts.next() else { break };
        if parts.peek().is_none() {
            break;
        }
        if !dir.is_empty() {
            dir.push('/');
        }
        dir.push_str(part);
        if alive.contains(&dir) || theirs.contains(&dir) {
            return Err(Error::UnderAFile(dir));
        }
    }
    Ok(())
}

/// Where the store keeps open proposals, under the workspace.
const PROPOSALS: &str = ".teeka/proposals";
/// The approved patches, in order.
const LOG: &str = ".teeka/log";

fn proposal_rel(p: ProposalId) -> String {
    format!("{PROPOSALS}/{p}.md")
}

fn sidecar_rel(path: &str) -> String {
    format!(".teeka/sidecars/{path}")
}

/// The ID cache of `path`: one flat folder, each named by its path's
/// hash, so no name is too long and no document's name can collide with
/// another's cache. The folder is new with this layout (the old one was
/// `cache/`, by path), so nothing an older version left can be in the way.
fn cache_rel(path: &str) -> String {
    format!(".teeka/ids/{}.ids", blake3::hash(path.as_bytes()).to_hex())
}

/// Refuse `path` if it is a symlink; a missing path is fine.
fn not_a_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(Error::Symlink(path.to_path_buf())),
        _ => Ok(()),
    }
}

/// A document path is relative to the workspace root, `/`-separated, and
/// every component is a plain name: the store joins it under `.teeka/`, so
/// `..`, `.`, empty components, absolute paths and Windows drive prefixes
/// (any `:` or `\`) could reach other files. Names starting with `.teeka`,
/// in any letter case, are reserved: `.teeka/` holds the store (and
/// `.Teeka` is the same directory on a case-insensitive file system), and
/// its temporary files are named `.teeka-tmp.*`. So are other names a
/// system may give the same directory: `TEEKA~1`, the short name Windows
/// may give `.teeka`, and `.teeka` with code points macOS (HFS+) ignores.
/// A workspace may be synced to any system, so names Windows cannot hold
/// are refused too: the characters `<>:"|?*\` and control characters, a
/// name ending in `.` or a space, and the device names (`CON`, `NUL`,
/// `COM1` and so on, with any extension). The path must be in Unicode NFC
/// (see [`canonical`]).
pub fn check_path(path: &str) -> Result<()> {
    let plain = |c: &str| {
        !c.is_empty()
            && c != "."
            && c != ".."
            && !c.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            && !c.chars().any(char::is_control)
            && !c.ends_with(['.', ' '])
            && !windows_device(c)
            && !reserved(c)
    };
    if path.split('/').all(plain) && unicode_normalization::is_nfc(path) {
        Ok(())
    } else {
        Err(Error::BadPath(path.into()))
    }
}

/// Whether `name` is, or names on some system, one of the store's own:
/// it starts with `.teeka` in any letter case once the code points macOS
/// (HFS+) ignores are left out, or it is `TEEKA~<n>`, the short name
/// Windows may give `.teeka`.
fn reserved(name: &str) -> bool {
    let seen: String = name
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}'
            )
        })
        .collect::<String>()
        .to_lowercase();
    let stem = seen.split('.').next().unwrap_or(&seen);
    seen.starts_with(".teeka")
        || stem
            .strip_prefix("teeka~")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `path` in Unicode NFC, the form the store accepts: macOS treats `é`
/// written as `e` plus a combining accent (NFD) and as one character as
/// one name, and NFC is the form every system keeps as it is.
pub fn canonical(path: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    path.nfc().collect()
}

/// Whether `name` is a Windows device name (`CON`, `PRN`, `AUX`, `NUL`,
/// `CONIN$`, `CONOUT$`, `COM1` to `COM9` and `LPT1` to `LPT9`, the digit
/// also as `¹`, `²` or `³`), with or without an extension. Windows drops
/// spaces before the extension, so `nul .md` is `NUL` too.
fn windows_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches(' ')
        .to_lowercase();
    if matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) {
        return true;
    }
    let Some(n) = stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"))
    else {
        return false;
    };
    let mut chars = n.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('1'..='9' | '¹' | '²' | '³'), None)
    )
}

/// [`Store::file_key`] inside a transaction that is already open.
fn file_key_in(txn: &ArcTxn<Txn>, path: &str) -> Result<(Hash, ChangePosition)> {
    let t = txn.read();
    let inode =
        pijul_core::fs::find_inode(&*t, path).map_err(|_| Error::NotTracked(path.into()))?;
    let inode = *t
        .get_inodes(&inode, None)
        .map_err(pijul)?
        .ok_or_else(|| Error::NotTracked(path.into()))?;
    let change: Hash = (*t.get_external(&inode.change).map_err(pijul)?).into();
    Ok((change, inode.pos))
}

/// Open the channel for `at`. `main` is created on first use; a proposal's
/// channel only exists while the proposal is open.
fn open_channel(txn: &ArcTxn<Txn>, at: Channel) -> Result<ChannelRef<Txn>> {
    let name = SmallString::from_str(&at.name());
    match at {
        Channel::Main => txn.write().open_or_create_channel(&name).map_err(pijul),
        Channel::Proposal(p) => txn
            .read()
            .load_channel(name)
            .map_err(pijul)?
            .ok_or(Error::NoProposal(p)),
    }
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

/// Bring the shared tree of paths in line with `channel` by outputting it
/// into a throwaway working copy.
fn output_tree(changes: &FileSystem, txn: &ArcTxn<Txn>, channel: &ChannelRef<Txn>) -> Result<()> {
    pijul_core::output::output_repository_no_pending(
        &Memory::new(),
        changes,
        txn,
        channel,
        "",
        false,
        None,
        1,
        0,
    )
    .map_err(pijul)?;
    Ok(())
}

/// Every file in the shared tree of paths, with the vertex it stands for.
fn tree_files(txn: &ArcTxn<Txn>) -> Result<BTreeMap<String, Position<ChangeId>>> {
    let t = txn.read();
    let mut files = BTreeMap::new();
    for entry in pijul_core::fs::iter_working_copy(&*t, pijul_core::Inode::ROOT) {
        let (inode, path, is_dir) = entry.map_err(pijul)?;
        if is_dir {
            continue;
        }
        if let Some(v) = t.get_inodes(&inode, None).map_err(pijul)? {
            files.insert(path, *v);
        }
    }
    Ok(files)
}
