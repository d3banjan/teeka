//! `teeka show PROPOSAL [PATH]`: what a proposal would change, to read
//! before approving it: its intent, its files, and a unified diff of each
//! against the approved text, as `git show` prints a commit.

use std::path::Path;
use teeka_store::ProposalId;

/// What a proposal does to one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A file teeka does not have yet.
    Added,
    /// An approved file, with new text.
    Changed,
}

/// One file of a proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub kind: Kind,
    /// A unified diff against the approved text, with `---` and `+++`
    /// lines, three lines of context, and git's mark for a missing final
    /// newline.
    pub diff: String,
}

/// What `teeka show` shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub intent: String,
    /// The files, in path order.
    pub files: Vec<FileDiff>,
    /// Files of the proposal another proposal changed and had approved
    /// since this one was opened: approving it will be refused. All of
    /// them, also when only one file is shown, since approve refuses the
    /// whole proposal.
    pub approved_since: Vec<String>,
}

/// `teeka show`: see the module docs. With `only`, just that file, which
/// the proposal must change.
pub fn show(_workspace: &Path, _p: ProposalId, _only: Option<&str>) -> Result<Shown, String> {
    Err("teeka show is not implemented yet".into())
}

/// Whether `c` acts on a terminal or prints as nothing: control
/// characters (C0 and C1, `\r` included), line and paragraph separators,
/// bidi marks, overrides and isolates, zero-width and other invisible
/// format characters, variation selectors, characters that render blank
/// (Hangul fillers, the braille blank), the soft hyphen, the byte-order
/// mark, interlinear annotation marks and tag characters.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{61c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
                | '\u{e0100}'..='\u{e01ef}'
        )
}
