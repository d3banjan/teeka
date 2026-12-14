//! `teeka import`: bring an existing project's notes into a teeka
//! workspace without touching the original. See `docs/import.md`.
//!
//! Scaffolding: the types and verbs are defined, the bodies are not
//! implemented yet.

use std::fmt;
use std::path::{Path, PathBuf};

/// An import plan's number: `i<n>`, kept in `.teeka/imports/i<n>.tsv`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImportId(pub u64);

impl fmt::Display for ImportId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "i{}", self.0)
    }
}

/// What apply does with one source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Copied to the same relative path under the destination, as a new
    /// file on the import proposal: notes and other prose.
    Copy,
    /// Stays in the source and is cited by commit and path: code, config,
    /// data, generated files, submodules.
    Cite,
    /// Not decided: a person changes it to `copy` or `cite` before apply,
    /// which refuses a plan that still has one. Untracked files start here.
    Review,
}

/// One row of a plan: a file, what to do with it, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Relative to the source root.
    pub path: PathBuf,
    pub action: Action,
    pub reason: String,
}

/// Where the files come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub root: PathBuf,
    /// The source's commit, if it is a git repository.
    pub commit: Option<String>,
    /// Tracked files with uncommitted changes: their copies are not at
    /// `commit`.
    pub modified: Vec<PathBuf>,
}

/// A dry run: every source file with its action. The plan file is the
/// approval; apply does exactly what it lists.
///
/// The defaults: a tracked `.md` file is `copy`, a submodule or any other
/// tracked file is `cite`, an untracked file (not ignored) is `review`.
/// Anything finer, such as generated notes or a project's own records,
/// is an edit to the plan file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub id: ImportId,
    pub source: Source,
    /// Destination, relative to the workspace root.
    pub into: PathBuf,
    pub rows: Vec<Row>,
}

/// What apply did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub copied: usize,
    pub cited: usize,
    /// The proposal that adds the copies, `Import <name>@<commit>`.
    pub proposal: String,
}

/// `teeka import plan SOURCE --into DIR`: list every file under `source`
/// with an action and a reason, and write the plan to
/// `.teeka/imports/i<n>.tsv` in `workspace`. Copies nothing.
pub fn plan(workspace: &Path, source: &Path, into: &Path) -> Plan {
    let _ = (workspace, source, into);
    unimplemented!("teeka import plan")
}

/// Read plan `id` back from the workspace, with any edits made to it.
pub fn read_plan(workspace: &Path, id: ImportId) -> Plan {
    let _ = (workspace, id);
    unimplemented!("reading an import plan")
}

/// `teeka import apply ID`: open one proposal that adds every `copy` row
/// (read from the source, never moved) and `SOURCE.md` (source, commit,
/// modified files, date, and the `cite` rows). Files are written on approve,
/// like any other change. Refuses a plan with `review` rows.
pub fn apply(workspace: &Path, plan: &Plan) -> Applied {
    let _ = (workspace, plan);
    unimplemented!("teeka import apply")
}
