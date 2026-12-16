//! `teeka flag`: sticky notes on spans of approved notes.
//!
//! Anyone can flag a span (a person, a marking model, a coding agent that
//! found something odd during an audit): free text, with what it cites as
//! evidence. A flag changes no note, so it goes on at once, without
//! approval, and the next reader sees it; people review flags later, in
//! batches. Flags on one span stack, so agreement shows as the number of
//! authors. A blocker flag needs review now: `teeka check` fails on it,
//! while other flags wait for the next sweep. A flag stays open until an
//! approved change touches its lines (it is then "updated") or someone
//! dismisses it.
//!
//! Each flag is one read-only file, `.teeka/flags/<id>.json`, and a
//! dismissal another, `<id>.dismissed.json`: files are only ever added,
//! so flags from two machines never conflict. A span is pinned by the
//! permanent IDs of its first and last lines and their text, so it follows
//! the lines when text is added around them.

use crate::error::Error;
use std::ops::RangeInclusive;
use std::path::Path;
use teeka_core::pointer::LineId;

/// One flag, as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    /// `f` and ten hex digits of the hash of the flag's file.
    pub id: String,
    /// The note, relative to the workspace.
    pub path: String,
    /// The permanent IDs of the span's lines, first to last.
    pub lines: Vec<LineId>,
    /// The span's lines when it was flagged, joined by `\n`.
    pub quote: String,
    pub comment: String,
    /// What the flag cites as evidence, as written.
    pub cites: Vec<String>,
    /// Who flagged it: a person, a model or an agent.
    pub by: String,
    /// Whether it needs review now: work that rests on it cannot safely go
    /// on. Other flags wait for the next sweep.
    pub blocker: bool,
    /// When, as an RFC 3339 timestamp.
    pub at: String,
}

/// Where a flag stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    /// An approved change touched its lines, or the note is gone.
    Updated,
    Dismissed {
        by: String,
        reason: String,
    },
}

impl State {
    /// Its name in `--json` output.
    pub fn key(&self) -> &'static str {
        match self {
            State::Open => "open",
            State::Updated => "updated",
            State::Dismissed { .. } => "dismissed",
        }
    }
}

/// A flag and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub flag: Flag,
    pub state: State,
    /// Its lines now, from 1, while it is open.
    pub lines: Option<RangeInclusive<usize>>,
}

/// The flags `list` found, and the flag files it could not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub listed: Vec<Listed>,
    /// Flag or dismissal files that are not what teeka writes: empty,
    /// not JSON, missing a field, or edited since (their content no
    /// longer hashes to their id). Their flags are left out.
    pub unreadable: Vec<String>,
}

fn not_built() -> Error {
    Error::from("teeka flag is not implemented yet")
}

/// Flags `lines` (from 1, inclusive) of the approved note `path`.
pub fn add(
    workspace: &Path,
    path: &str,
    lines: RangeInclusive<usize>,
    comment: &str,
    cites: &[String],
    by: &str,
    blocker: bool,
) -> Result<Flag, Error> {
    let _ = (workspace, path, lines, comment, cites, by, blocker);
    Err(not_built())
}

/// Dismisses the flag `id`, with a reason.
pub fn dismiss(workspace: &Path, id: &str, by: &str, reason: &str) -> Result<(), Error> {
    let _ = (workspace, id, by, reason);
    Err(not_built())
}

/// Every flag, or those on `path`, with where each stands: by note, then
/// line, then time.
pub fn list(workspace: &Path, path: Option<&str>) -> Result<Flags, Error> {
    let _ = (workspace, path);
    Err(not_built())
}
