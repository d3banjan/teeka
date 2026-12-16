//! `teeka show PROPOSAL [PATH]`: what a proposal would change, to read
//! before approving it: its intent, its files, and a unified diff of each
//! against the approved text, as `git show` prints a commit.

use imara_diff::intern::{InternedInput, Token};
use imara_diff::sources::lines_with_terminator;
use imara_diff::{Algorithm, diff};
use std::ops::Range;
use std::path::Path;
use teeka_store::{Channel, ProposalId, Store};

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
pub fn show(workspace: &Path, p: ProposalId, only: Option<&str>) -> Result<Shown, String> {
    let store = Store::open(workspace).map_err(|e| e.to_string())?;
    let intent = store.proposal(p).map_err(|e| e.to_string())?.intent;
    let mut paths = store.changed_paths(p).map_err(|e| e.to_string())?;
    if let Some(only) = only {
        let mut rel = only;
        while let Some(rest) = rel.strip_prefix("./") {
            rel = rest;
        }
        let only = teeka_store::canonical(rel);
        if !paths.contains(&only) {
            return Err(format!("{p} does not change {only}"));
        }
        paths = vec![only];
    }
    let tracked = store.tracked().map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for path in paths {
        let after = store
            .render(&path, Channel::Proposal(p))
            .map_err(|e| format!("{path}: {e}"))?
            .text();
        let before = match tracked.contains(&path) {
            true => Some(
                store
                    .render(&path, Channel::Main)
                    .map_err(|e| format!("{path}: {e}"))?
                    .text(),
            ),
            false => None,
        };
        files.push(FileDiff {
            kind: match before {
                Some(_) => Kind::Changed,
                None => Kind::Added,
            },
            diff: unified(&path, before.as_deref(), &after),
            path,
        });
    }
    let approved_since = store.approved_since(p).map_err(|e| e.to_string())?;
    Ok(Shown {
        intent,
        files,
        approved_since,
    })
}

/// Lines of context around each change.
const CONTEXT: u32 = 3;

/// A unified diff of `path` from `before` (`None`: no such file) to
/// `after`, as git prints one.
fn unified(path: &str, before: Option<&str>, after: &str) -> String {
    let input = InternedInput::new(
        lines_with_terminator(before.unwrap_or("")),
        lines_with_terminator(after),
    );
    let mut changes: Vec<(Range<u32>, Range<u32>)> = Vec::new();
    diff(
        Algorithm::Histogram,
        &input,
        |b: Range<u32>, a: Range<u32>| changes.push((b, a)),
    );
    let path = safe(path);
    let mut out = match before {
        Some(_) => format!("--- a/{path}\n+++ b/{path}\n"),
        None => format!("--- /dev/null\n+++ b/{path}\n"),
    };
    let before_len = input.before.len() as u32;
    let line = |out: &mut String, prefix: char, token: Token| {
        let text: &str = input.interner[token];
        out.push(prefix);
        match text.strip_suffix('\n') {
            Some(text) => {
                out.push_str(&safe(text));
                out.push('\n');
            }
            None => {
                out.push_str(&safe(text));
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
    };
    // Changes whose context touches or overlaps go in one hunk.
    let mut i = 0;
    while i < changes.len() {
        let mut j = i;
        while j + 1 < changes.len() && changes[j + 1].0.start - changes[j].0.end <= 2 * CONTEXT {
            j += 1;
        }
        let first = &changes[i];
        let last = &changes[j];
        let b_start = first.0.start.saturating_sub(CONTEXT);
        let b_end = (last.0.end + CONTEXT).min(before_len);
        // Before and after are the same text outside the changes.
        let a_start = first.1.start - (first.0.start - b_start);
        let a_end = last.1.end + (b_end - last.0.end);
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            range(b_start, b_end - b_start),
            range(a_start, a_end - a_start)
        ));
        let mut pos = b_start;
        for (b, a) in &changes[i..=j] {
            for t in &input.before[pos as usize..b.start as usize] {
                line(&mut out, ' ', *t);
            }
            for t in &input.before[b.start as usize..b.end as usize] {
                line(&mut out, '-', *t);
            }
            for t in &input.after[a.start as usize..a.end as usize] {
                line(&mut out, '+', *t);
            }
            pos = b.end;
        }
        for t in &input.before[pos as usize..b_end as usize] {
            line(&mut out, ' ', *t);
        }
        i = j + 1;
    }
    out
}

/// `text` safe to print to a terminal: every [`hidden`] character is
/// written as `\u{..}`, so a proposal's text cannot clear the screen,
/// move the cursor, overwrite or reorder a line, or slip in a change that
/// prints as nothing. Backslashes are left as they are, so note text reads
/// as written; a note holding the literal text `\u{1b}` therefore prints
/// like one holding an escape, and a reviewer unsure which it is can read
/// the bytes of the proposed file.
fn safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\t' && hidden(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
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

/// A hunk range as git writes it: `start,len` counting from 1, `start`
/// alone for one line, and the line before for none.
fn range(start: u32, len: u32) -> String {
    match len {
        1 => format!("{}", start + 1),
        0 => format!("{start},0"),
        _ => format!("{},{len}", start + 1),
    }
}
