//! `teeka propose -m INTENT DIR`: open one proposal that brings every file
//! under DIR into the workspace at the same relative path. A file teeka
//! does not track yet is added; a tracked one whose text differs is
//! staged as an edit; one whose text is the same is left out. This is how
//! a tool that writes notes, such as a marking plugin, hands its output
//! to teeka: teeka never runs the tool, and a person approves or denies
//! the proposal like any other.

use std::path::Path;
use teeka_store::ProposalId;

/// What `teeka propose` opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposed {
    /// The proposal it opened.
    pub proposal: ProposalId,
    /// Files new to the workspace, in path order.
    pub added: Vec<String>,
    /// Tracked files whose text it changes, in path order.
    pub changed: Vec<String>,
}

/// `teeka propose`: see the module docs.
pub fn propose(_workspace: &Path, _intent: &str, _from: &Path) -> Result<Proposed, String> {
    Err("teeka propose is not implemented yet".into())
}
