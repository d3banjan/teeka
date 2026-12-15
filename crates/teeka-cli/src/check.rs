//! `teeka check`: every citation in the approved notes, checked against
//! the workspace and, for imported notes, against the source repository
//! at the commit they were imported from.

use std::path::Path;

/// What is wrong with a reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Resolves to no file in the workspace or the source.
    Missing,
    /// An absolute path: it names one machine's files.
    Absolute,
    /// A relative link that climbs out of the workspace.
    Outside,
    /// A line number past the end of the file it names.
    LineOutOfRange,
    /// A commit the source repository does not have.
    UnknownCommit,
    /// A cited source file that changed after the import commit.
    Changed,
    /// A cited file in the source's working tree but not in its history
    /// (ignored or untracked): it can be read, not verified.
    Untracked,
    /// A cited file the source committed after the import commit: it
    /// can be read, but the note predates it.
    AddedLater,
    /// A quoted code block whose lines are not all in the file it quotes.
    DriftedQuote,
}

impl Problem {
    /// The word `teeka check` prints for it.
    pub fn name(self) -> &'static str {
        match self {
            Problem::Missing => "missing",
            Problem::Absolute => "absolute path",
            Problem::Outside => "outside workspace",
            Problem::LineOutOfRange => "line out of range",
            Problem::UnknownCommit => "unknown commit",
            Problem::Changed => "changed since import",
            Problem::Untracked => "not in the source's history",
            Problem::AddedLater => "added to the source after import",
            Problem::DriftedQuote => "drifted quote",
        }
    }

    /// Whether the reference is broken, as opposed to a warning. Unknown
    /// commits and drifted quotes warn: hashes that are not commits
    /// (session IDs, checksums) and blocks a plan prescribes look the same
    /// to a deterministic check, and most such flags were false alarms.
    pub fn breaks(self) -> bool {
        matches!(
            self,
            Problem::Missing | Problem::Absolute | Problem::Outside | Problem::LineOutOfRange
        )
    }
}

/// One problem with one reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The note, relative to the workspace.
    pub note: String,
    /// Its line, from 1.
    pub line: usize,
    pub problem: Problem,
    /// The reference as written.
    pub reference: String,
    /// What was found instead, for the reader.
    pub detail: String,
}

/// What `teeka check` found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Problems, by note and line.
    pub findings: Vec<Finding>,
    /// Sources that could not be read (moved, or not a git repository
    /// here): references into them were not checked.
    pub unchecked: Vec<String>,
}

/// Checks every citation in the workspace's approved notes.
pub fn check(workspace: &Path) -> Result<Report, String> {
    let _ = workspace;
    Err("teeka check is not implemented yet".into())
}
