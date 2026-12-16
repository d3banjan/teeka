//! `teeka edit`: a person's edit, through teeka. The file's text as the
//! proposal would leave it is copied to a writable file under
//! `.teeka/pending/`, opened in the editor, and whatever is saved there
//! is staged on the proposal when the editor exits, the way `crontab -e`
//! works. Approved files stay read-only: nothing here writes them.

use std::path::Path;
use teeka_store::ProposalId;

/// Which proposal an edit goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    /// A new proposal with this intent, opened only if the edit changes
    /// something.
    New(&'a str),
    /// An open proposal.
    Open(ProposalId),
}

/// What an edit did to its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Saved as it was, or the editor failed: nothing was staged.
    Unchanged,
    /// A file teeka has, with new text.
    Changed,
    /// A file teeka did not have.
    Added,
}

/// What `teeka edit` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edited {
    /// The proposal the edit went to; `None` when nothing was staged on a
    /// new one, so none was opened.
    pub proposal: Option<ProposalId>,
    /// The file, as teeka names it.
    pub path: String,
    pub outcome: Outcome,
}

/// `teeka edit`: see the module docs. `editor` is given the copy's path
/// and returns once the person is done; an error from it stages nothing.
pub fn edit(
    _workspace: &Path,
    _target: Target,
    _path: &str,
    _editor: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Edited, String> {
    Err("teeka edit is not implemented yet".into())
}

/// Run the person's editor on `file` and wait for it: `$VISUAL`, else
/// `$EDITOR`, else `vi`, through `sh` so a value with arguments
/// (`code --wait`) works, as git runs it. A non-zero exit is an error.
pub fn system_editor(_file: &Path) -> Result<(), String> {
    Err("teeka edit is not implemented yet".into())
}
