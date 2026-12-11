//! Anchors: name a span of a frozen snapshot.
//!
//! An anchor is plain W3C Web Annotation (`TextQuoteSelector` plus
//! `TextPositionSelector` on a `SpecificResource`). The quote and its context
//! describe the span itself, so finding it again needs no edit history.
//!
//! All offsets are Unicode code points, end exclusive.

mod selector;
mod snapshot;

pub use selector::{TextAnchor, TextPositionSelector, TextQuoteSelector, WireError};
pub use snapshot::Snapshot;

use std::fmt;
use std::ops::Range;

/// Tuning knobs.
#[derive(Clone, Debug)]
pub struct Options {
    /// Code points of context kept in `prefix` and `suffix`.
    pub context_len: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self { context_len: 32 }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AnchorError {
    /// The span is empty; there is nothing to quote.
    Empty,
    /// The span runs past the end of the snapshot.
    OutOfBounds { end: usize, len: usize },
    /// The quote does not occur in the snapshot.
    NotFound,
    /// The quote occurs more than once. Pick one with [`anchor`], which
    /// stores its position and its surrounding context as well as the quote.
    Ambiguous { starts: Vec<usize> },
}

impl fmt::Display for AnchorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty span"),
            Self::OutOfBounds { end, len } => {
                write!(f, "span ends at {end}, snapshot has {len} code points")
            }
            Self::NotFound => f.write_str("quote not found in snapshot"),
            Self::Ambiguous { starts } => write!(
                f,
                "quote occurs {} times, at code points {starts:?}",
                starts.len()
            ),
        }
    }
}

impl std::error::Error for AnchorError {}

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

fn text_of(t: &[char], r: Range<usize>) -> String {
    t[r].iter().collect()
}

/// Anchor the code-point span `range` of `snap`.
///
/// The anchor holds both a pattern (the quote plus up to `context_len` code
/// points on each side) and the position. Re-anchoring leans on the pattern;
/// the position only breaks ties between equally good matches, so edits that
/// shift the span do not lose it.
pub fn anchor(
    snap: &Snapshot,
    range: Range<usize>,
    opts: &Options,
) -> Result<TextAnchor, AnchorError> {
    let t = chars(snap.text());
    if range.start >= range.end {
        return Err(AnchorError::Empty);
    }
    if range.end > t.len() {
        return Err(AnchorError::OutOfBounds {
            end: range.end,
            len: t.len(),
        });
    }
    let pre = range.start.saturating_sub(opts.context_len);
    let post = (range.end + opts.context_len).min(t.len());
    Ok(TextAnchor {
        source: snap.id().to_owned(),
        quote: TextQuoteSelector {
            exact: text_of(&t, range.clone()),
            prefix: text_of(&t, pre..range.start),
            suffix: text_of(&t, range.end..post),
        },
        position: TextPositionSelector {
            start: range.start,
            end: range.end,
        },
    })
}

/// Anchor the one occurrence of `quote` in `snap`.
pub fn anchor_quote(
    snap: &Snapshot,
    quote: &str,
    opts: &Options,
) -> Result<TextAnchor, AnchorError> {
    let (t, q) = (chars(snap.text()), chars(quote));
    if q.is_empty() {
        return Err(AnchorError::Empty);
    }
    let hits: Vec<usize> = (0..(t.len() + 1).saturating_sub(q.len()))
        .filter(|&i| t[i..i + q.len()] == *q)
        .collect();
    match hits.as_slice() {
        [] => Err(AnchorError::NotFound),
        [h] => anchor(snap, *h..*h + q.len(), opts),
        _ => Err(AnchorError::Ambiguous { starts: hits }),
    }
}
