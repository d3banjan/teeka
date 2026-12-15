//! Anchors: name a span of a frozen snapshot, find it again in a later
//! snapshot, and say whether its text drifted.
//!
//! An anchor is plain W3C Web Annotation (`TextQuoteSelector` plus
//! `TextPositionSelector` on a `SpecificResource`), so it resolves without
//! any history. Document text gets permanent line IDs from the store, so
//! selectors are for source snapshots and for phrases inside a section.
//!
//! All offsets are Unicode code points, end exclusive.

mod search;
mod selector;
mod snapshot;

pub use selector::{TextAnchor, TextPositionSelector, TextQuoteSelector, WireError};
pub use snapshot::Snapshot;

use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::Range;

/// Tuning knobs. The defaults are what the tests and the bench assume.
#[derive(Clone, Debug)]
pub struct Options {
    /// Code points of context kept in `prefix` and `suffix`.
    pub context_len: usize,
    /// Edits allowed per quote code point in approximate search.
    pub max_error_ratio: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            context_len: 32,
            max_error_ratio: 0.25,
        }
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
        copies: Some(search::count_copies(&t, &t[range.clone()])),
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

/// What happened to an anchored span in the new snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Same text at the same position.
    Unchanged,
    /// Same text, different position.
    Moved,
    /// Found, but the text differs from the quote: drift.
    Changed,
    /// Not found: the cited text is gone.
    Orphaned,
}

impl Status {
    /// True when the cited text is no longer what was quoted.
    pub fn is_drift(self) -> bool {
        matches!(self, Status::Changed | Status::Orphaned)
    }
}

/// How the span was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// The old position still holds the quote with its context.
    Position,
    /// Exact quote search.
    Quote,
    /// Approximate quote search.
    Fuzzy,
    /// Not found.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// Code-point span in the new snapshot, `None` when orphaned.
    pub span: Option<Range<usize>>,
    pub status: Status,
    pub via: Via,
}

/// Find `anchor`'s span in `new`, from the selectors alone.
///
/// History is not consulted: document text has permanent line IDs from the
/// store, so this is for source snapshots and for phrases inside a line.
pub fn reanchor(anchor: &TextAnchor, new: &str, opts: &Options) -> Resolution {
    let t = chars(new);
    let q = &anchor.quote;
    let (exact, prefix, suffix) = (chars(&q.exact), chars(&q.prefix), chars(&q.suffix));
    let pos = anchor.position.start..anchor.position.end;
    let found = |span: Range<usize>, via: Via| {
        let status = if t[span.clone()] != *exact {
            Status::Changed
        } else if span == pos {
            Status::Unchanged
        } else {
            Status::Moved
        };
        Resolution {
            span: Some(span),
            status,
            via,
        }
    };
    if pos.start <= pos.end
        && pos.end <= t.len()
        && t[pos.clone()] == *exact
        && t[..pos.start].ends_with(&prefix)
        && t[pos.end..].starts_with(&suffix)
    {
        return found(pos.clone(), Via::Position);
    }
    match find(&t, &exact, &prefix, &suffix, pos.start, opts) {
        Some((span, Via::Quote)) if copy_vanished(anchor, &t, &exact, &prefix, &suffix, &span) => {
            Resolution {
                span: None,
                status: Status::Orphaned,
                via: Via::None,
            }
        }
        Some((span, Via::Fuzzy)) => found(
            search::snap_edges(&t, &exact, &prefix, &suffix, span),
            Via::Fuzzy,
        ),
        Some((span, via)) => found(span, via),
        None => Resolution {
            span: None,
            status: Status::Orphaned,
            via: Via::None,
        },
    }
}

/// True when an exact copy of the quote was found with neither stored
/// context side beside it, and the text now holds fewer copies than the
/// snapshot did. A copy vanished, so this one may be a different copy: the
/// span is better orphaned (and flagged) than silently moved onto it.
fn copy_vanished(
    anchor: &TextAnchor,
    t: &[char],
    exact: &[char],
    prefix: &[char],
    suffix: &[char],
    span: &Range<usize>,
) -> bool {
    let Some(before) = anchor.copies else {
        return false;
    };
    let ctx = (!prefix.is_empty() && t[..span.start].ends_with(prefix))
        || (!suffix.is_empty() && t[span.end..].starts_with(suffix));
    !ctx && search::count_copies(t, exact) < before
}

/// How many times `anchor`'s full pattern (prefix, quote and suffix) occurs
/// in `text`, overlaps included. More than one means only the stored
/// position tells the copies apart, so an edit that shifts the text can make
/// re-anchoring pick the wrong copy. Benchmarks and tests track this rate.
pub fn pattern_count(anchor: &TextAnchor, text: &str) -> usize {
    let q = &anchor.quote;
    let pat = chars(&format!("{}{}{}", q.prefix, q.exact, q.suffix));
    let t = chars(text);
    if pat.is_empty() || pat.len() > t.len() {
        return 0;
    }
    t.windows(pat.len())
        .filter(|w| *w == pat.as_slice())
        .count()
}

/// Find a quote in `text` with no stored position: exact first, then fuzzy,
/// ties broken toward `expected`. Returns the code-point span and whether
/// the text there is exactly the quote.
pub fn find_quote(
    text: &str,
    quote: &TextQuoteSelector,
    expected: usize,
    opts: &Options,
) -> Option<(Range<usize>, bool)> {
    let t = chars(text);
    let (exact, prefix, suffix) = (
        chars(&quote.exact),
        chars(&quote.prefix),
        chars(&quote.suffix),
    );
    find(&t, &exact, &prefix, &suffix, expected, opts).map(|(r, via)| (r, via == Via::Quote))
}

fn find(
    t: &[char],
    exact: &[char],
    prefix: &[char],
    suffix: &[char],
    expected: usize,
    opts: &Options,
) -> Option<(Range<usize>, Via)> {
    if let Some(span) = search::best_exact(t, exact, prefix, suffix, expected) {
        return Some((span, Via::Quote));
    }
    search::best_fuzzy(t, exact, opts.max_error_ratio, expected).map(|s| (s, Via::Fuzzy))
}
