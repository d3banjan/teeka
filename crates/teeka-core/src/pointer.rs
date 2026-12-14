//! Section pointers over permanent line IDs, and refs that tie a section to
//! a span of a source snapshot.
//!
//! The store (pijul, in a separate GPL crate) gives every line a permanent
//! ID. This module never talks to the store: the store hands it a
//! [`LineGraph`] (the live lines in order, and each ID's state) and a [`MoveMap`] (old ID to new
//! ID, from the `teeka` metadata of move, swap and reorder patches), and
//! this module works out where a pointer is now and whether it went stale.
//!
//! A pointer names a **section**: it is anchored on the heading's line ID,
//! with the first body line as a fallback, and runs to the next heading of
//! the same or a higher level. A renamed heading is a new line, so the
//! fallback finds the body, and a new heading in the old one's place (right
//! above the body, right below the line that sat above the old heading) is
//! taken as the rename; the section then ends by the new heading's level.
//! Otherwise the heading was deleted and the body merged into the section
//! above, which sees it as added lines. A quote selector can narrow it to a
//! phrase.
//! Partial staleness is reported as counts of lines changed, removed and
//! added since the section was anchored. A changed line is a line rewritten
//! in place: pijul tombstones the old line and adds a new one, and the two
//! are paired when they sit between the same surviving neighbours.

use crate::anchor::{self, Options, Resolution, TextAnchor, TextQuoteSelector};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::Range;

/// A permanent line ID: the change that introduced the line and the line's
/// byte offset in that change's contents. Opaque to this crate.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LineId {
    pub change: String,
    pub offset: u64,
}

impl LineId {
    pub fn new(change: impl Into<String>, offset: u64) -> Self {
        Self {
            change: change.into(),
            offset,
        }
    }
}

impl fmt::Display for LineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.change, self.offset)
    }
}

/// One live line of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub id: LineId,
    pub text: String,
    /// Heading level (1 = top) if the format adapter says this line is a heading.
    pub heading: Option<u8>,
}

/// What the store knows about a line ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    /// Live, at this index of [`LineGraph::lines`].
    Alive(usize),
    /// Was in the document and has been deleted or rewritten.
    Tombstoned,
    /// Never seen in this document.
    Unknown,
}

/// The store's view of one document: its live lines in order, and the
/// state of any line ID. `teeka-store` implements this with pijul.
pub trait LineGraph {
    fn lines(&self) -> &[Line];
    fn state(&self, id: &LineId) -> LineState;
}

/// An in-memory [`LineGraph`]: live lines plus the IDs known to be
/// tombstoned. Any other ID is [`LineState::Unknown`].
#[derive(Clone, Debug, Default)]
pub struct DocView {
    lines: Vec<Line>,
    index: HashMap<LineId, usize>,
    tombstones: HashSet<LineId>,
}

impl DocView {
    pub fn new(lines: Vec<Line>) -> Self {
        let index = lines
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id.clone(), i))
            .collect();
        Self {
            lines,
            index,
            tombstones: HashSet::new(),
        }
    }

    pub fn with_tombstones(mut self, ids: impl IntoIterator<Item = LineId>) -> Self {
        self.tombstones.extend(ids);
        self
    }
}

impl LineGraph for DocView {
    fn lines(&self) -> &[Line] {
        &self.lines
    }

    fn state(&self, id: &LineId) -> LineState {
        match self.index.get(id) {
            Some(&i) => LineState::Alive(i),
            None if self.tombstones.contains(id) => LineState::Tombstoned,
            None => LineState::Unknown,
        }
    }
}

fn position<G: LineGraph + ?Sized>(g: &G, id: &LineId) -> Option<usize> {
    match g.state(id) {
        LineState::Alive(i) => Some(i),
        _ => None,
    }
}

/// End (exclusive) of the section that starts at line `start` with heading `level`.
fn section_end<G: LineGraph + ?Sized>(g: &G, start: usize, level: u8) -> usize {
    let lines = g.lines();
    (start + 1..lines.len())
        .find(|&i| lines[i].heading.is_some_and(|l| l <= level))
        .unwrap_or(lines.len())
}

fn text<G: LineGraph + ?Sized>(g: &G, range: Range<usize>) -> String {
    g.lines()[range]
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Old line ID to new line ID, from the ID maps that move, swap and reorder
/// patches carry. Chains are followed: a line moved twice resolves to its
/// latest copy.
#[derive(Clone, Debug, Default)]
pub struct MoveMap(BTreeMap<LineId, LineId>);

impl MoveMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, old: LineId, new: LineId) {
        self.0.insert(old, new);
    }

    /// The latest copy of `id`, and whether any move was followed.
    pub fn follow<'a>(&'a self, mut id: &'a LineId) -> (&'a LineId, bool) {
        let mut moved = false;
        // A map with n entries has chains of at most n steps; more is a cycle.
        for _ in 0..=self.0.len() {
            match self.0.get(id) {
                Some(next) => {
                    id = next;
                    moved = true;
                }
                None => break,
            }
        }
        (id, moved)
    }
}

impl FromIterator<(LineId, LineId)> for MoveMap {
    fn from_iter<I: IntoIterator<Item = (LineId, LineId)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// A pointer to one section of a document, optionally narrowed by a quote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionPointer {
    /// The section heading's line.
    pub heading: LineId,
    pub level: u8,
    /// Fallback anchor if the heading line is gone.
    pub first_body: Option<LineId>,
    /// The line just above the heading, if any. When the heading is gone,
    /// a new heading between this line and the first body line means it
    /// was renamed.
    pub before: Option<LineId>,
    /// Every line of the section when it was anchored, heading included.
    pub lines: Vec<LineId>,
    /// A phrase inside the section; its context is taken within the section text.
    pub quote: Option<TextQuoteSelector>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PointerError {
    /// The line at this index is not a heading.
    NotAHeading(usize),
    /// The index is past the last line.
    OutOfBounds(usize),
    /// The quote is empty or not in the document.
    NotFound,
    /// The quote occurs more than once; these are the line indices of each match.
    Ambiguous(Vec<usize>),
    /// The quote sits before the first heading, so no section holds it.
    NoSection,
}

impl fmt::Display for PointerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAHeading(i) => write!(f, "line {i} is not a heading"),
            Self::OutOfBounds(i) => write!(f, "line {i} is past the end of the document"),
            Self::NotFound => f.write_str("quote not found in document"),
            Self::Ambiguous(at) => write!(f, "quote occurs {} times, at lines {at:?}", at.len()),
            Self::NoSection => f.write_str("quote is before the first heading"),
        }
    }
}

impl std::error::Error for PointerError {}

/// Point at the section whose heading is line `at`.
pub fn section_at<G: LineGraph + ?Sized>(
    view: &G,
    at: usize,
) -> Result<SectionPointer, PointerError> {
    let lines = view.lines();
    let line = lines.get(at).ok_or(PointerError::OutOfBounds(at))?;
    let level = line.heading.ok_or(PointerError::NotAHeading(at))?;
    let end = section_end(view, at, level);
    Ok(SectionPointer {
        heading: line.id.clone(),
        level,
        first_body: lines
            .get(at + 1)
            .filter(|_| at + 1 < end)
            .map(|l| l.id.clone()),
        before: at.checked_sub(1).map(|i| lines[i].id.clone()),
        lines: lines[at..end].iter().map(|l| l.id.clone()).collect(),
        quote: None,
    })
}

/// Point at the phrase `quote`, which must occur exactly once in the
/// document, through the section that holds it.
pub fn section_by_quote<G: LineGraph + ?Sized>(
    view: &G,
    quote: &str,
    opts: &Options,
) -> Result<SectionPointer, PointerError> {
    let doc = text(view, 0..view.lines().len());
    let snap = anchor::Snapshot::with_id("", doc.clone());
    let hit = match anchor::anchor_quote(&snap, quote, opts) {
        Ok(a) => a,
        Err(anchor::AnchorError::Ambiguous { starts }) => {
            return Err(PointerError::Ambiguous(
                starts.iter().map(|&s| line_of(&doc, s)).collect(),
            ));
        }
        Err(_) => return Err(PointerError::NotFound),
    };
    let line = line_of(&doc, hit.position.start);
    let head = (0..=line)
        .rev()
        .find(|&i| view.lines()[i].heading.is_some())
        .ok_or(PointerError::NoSection)?;
    let mut p = section_at(view, head)?;
    if line_of(&doc, hit.position.end - 1) >= head + p.lines.len() {
        return Err(PointerError::NoSection); // the quote runs past the section
    }
    // Re-take the quote's context inside the section text, where it is resolved.
    let section = text(view, head..head + p.lines.len());
    let section_start = text(view, 0..head).chars().count() + usize::from(head > 0);
    let offset = hit.position.start - section_start;
    let local = anchor::anchor(
        &anchor::Snapshot::with_id("", section),
        offset..offset + quote.chars().count(),
        opts,
    )
    .map_err(|_| PointerError::NotFound)?;
    p.quote = Some(local.quote);
    Ok(p)
}

/// Line index of code point `c` in text whose lines are joined by `\n`.
fn line_of(doc: &str, c: usize) -> usize {
    doc.chars().take(c).filter(|&ch| ch == '\n').count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerStatus {
    /// Every anchored line is still in the section and nothing was added.
    Unchanged,
    /// Same lines, but the section was moved by a move, swap or reorder patch.
    Moved,
    /// The section is found, but lines were removed or added, or the quote changed.
    Changed,
    /// The heading was deleted, so the body now belongs to the section
    /// above (or, if it was the first heading, to the text before any
    /// heading). Every anchored line counts as removed from this section,
    /// so edits made to the body at the same time are not counted.
    Merged,
    /// Neither the heading nor the first body line survives.
    Orphaned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchoredBy {
    Heading,
    FirstBody,
    /// Found by the first body line, with a new heading in the old one's place.
    RenamedHeading,
}

/// Where a quote inside the section is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuoteMatch {
    /// Code-point span in the section text (lines joined by `\n`), `None` if gone.
    pub span: Option<Range<usize>>,
    /// The text there is exactly the quote.
    pub exact: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionResolution {
    pub status: PointerStatus,
    /// Line indices of the section in the current view.
    pub lines: Option<Range<usize>>,
    pub anchored_by: Option<AnchoredBy>,
    /// Anchored lines rewritten in place: each is a tombstoned line paired
    /// with a new line between the same surviving neighbours. The pairing
    /// is by place, not content, so a deleted line with an unrelated line
    /// inserted where it was also counts as changed.
    pub changed: usize,
    /// Anchored lines no longer in the section, other than the `changed` ones.
    pub removed: usize,
    /// Of `removed`, lines the store has never seen in this document (as
    /// opposed to tombstoned or moved out): a sign of a wrong document or store.
    pub unknown: usize,
    /// Lines in the section now that were not there when it was anchored,
    /// other than the replacements counted in `changed`.
    pub added: usize,
    pub quote: Option<QuoteMatch>,
}

impl SectionResolution {
    pub fn is_stale(&self) -> bool {
        matches!(
            self.status,
            PointerStatus::Changed | PointerStatus::Merged | PointerStatus::Orphaned
        )
    }
}

/// Find `p` in `view`, following `moves`.
pub fn resolve<G: LineGraph + ?Sized>(
    p: &SectionPointer,
    view: &G,
    moves: &MoveMap,
    opts: &Options,
) -> SectionResolution {
    let at = |id: &LineId| {
        let (id, moved) = moves.follow(id);
        position(view, id).map(|i| (i, moved))
    };
    let start = at(&p.heading)
        .map(|(i, m)| (i, m, AnchoredBy::Heading))
        .or_else(|| {
            p.first_body
                .as_ref()
                .and_then(at)
                .map(|(i, m)| (i, m, AnchoredBy::FirstBody))
        });
    let Some((start, moved, by)) = start else {
        return SectionResolution {
            status: PointerStatus::Orphaned,
            lines: None,
            anchored_by: None,
            changed: 0,
            removed: p.lines.len(),
            unknown: p
                .lines
                .iter()
                .filter(|id| view.state(moves.follow(id).0) == LineState::Unknown)
                .count(),
            added: 0,
            quote: p.quote.as_ref().map(|_| QuoteMatch {
                span: None,
                exact: false,
            }),
        };
    };
    // A heading rewritten in place leaves a new heading exactly where the
    // old one was: right above the first body line and right below the line
    // that used to sit above the old heading (or first, if nothing did).
    let renamed = by == AnchoredBy::FirstBody
        && start > 0
        && view.lines()[start - 1].heading.is_some()
        && match &p.before {
            None => start == 1,
            Some(b) => start >= 2 && position(view, moves.follow(b).0) == Some(start - 2),
        };
    let (start, level, by) = if renamed {
        let level = view.lines()[start - 1].heading.unwrap_or(p.level);
        (start - 1, level, AnchoredBy::RenamedHeading)
    } else {
        (start, p.level, by)
    };
    let range = start..section_end(view, start, level);

    let now: Vec<&LineId> = p.lines.iter().map(|id| moves.follow(id).0).collect();
    let unknown = now
        .iter()
        .filter(|id| view.state(id) == LineState::Unknown)
        .count();
    let removed = now
        .iter()
        .filter(|id| position(view, id).is_none_or(|i| !range.contains(&i)))
        .count();
    let added = range.len().saturating_sub(p.lines.len() - removed);
    // Without its heading, the body belongs to the section above.
    let merged = by == AnchoredBy::FirstBody;
    let (changed, removed, added) = if merged {
        (0, p.lines.len(), 0)
    } else {
        let changed = rewritten(&now, view, &range);
        (changed, removed - changed, added - changed)
    };

    let quote = p.quote.as_ref().map(|q| {
        let found = anchor::find_quote(&text(view, range.clone()), q, 0, opts);
        QuoteMatch {
            exact: found.as_ref().is_some_and(|(_, e)| *e),
            span: found.map(|(r, _)| r),
        }
    });
    let quote_ok = quote.as_ref().is_none_or(|q| q.exact);
    let status = if merged {
        PointerStatus::Merged
    } else if changed + removed + added > 0 || !quote_ok {
        PointerStatus::Changed
    } else if moved {
        PointerStatus::Moved
    } else {
        PointerStatus::Unchanged
    };
    SectionResolution {
        status,
        lines: Some(range),
        anchored_by: Some(by),
        changed,
        removed,
        unknown,
        added,
        quote,
    }
}

/// How many anchored lines were rewritten in place. Lines are grouped by
/// the gap between surviving anchored lines they fall in; within a gap,
/// each tombstoned anchored line pairs with one new line of the section.
fn rewritten<G: LineGraph + ?Sized>(now: &[&LineId], view: &G, range: &Range<usize>) -> usize {
    let mut gone: HashMap<usize, usize> = HashMap::new();
    let mut kept = 0;
    for id in now {
        match view.state(id) {
            LineState::Alive(i) if range.contains(&i) => kept += 1,
            LineState::Tombstoned => *gone.entry(kept).or_default() += 1,
            _ => {} // moved out of the section, or never seen
        }
    }
    let anchored: HashSet<&LineId> = now.iter().copied().collect();
    let mut fresh: HashMap<usize, usize> = HashMap::new();
    let mut kept = 0;
    for line in &view.lines()[range.clone()] {
        if anchored.contains(&line.id) {
            kept += 1;
        } else {
            *fresh.entry(kept).or_default() += 1;
        }
    }
    gone.iter()
        .map(|(gap, n)| (*n).min(fresh.get(gap).copied().unwrap_or(0)))
        .sum()
}

/// Why a ref is flagged; names match the CLI's JSON `flagged[].reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlagReason {
    /// Document lines the ref covers were removed or changed.
    Tombstoned,
    /// The cited source text changed since its snapshot.
    SourceChanged,
}

/// A pointer from a document section to a span of a source snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub id: String,
    pub target: SectionPointer,
    pub source: TextAnchor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefCheck {
    pub section: SectionResolution,
    /// `None` when no newer source snapshot was given.
    pub source: Option<Resolution>,
    pub flags: Vec<FlagReason>,
}

/// Check a ref against the current document and, if given, the newest
/// snapshot of its source.
pub fn check_ref<G: LineGraph + ?Sized>(
    r: &Ref,
    view: &G,
    moves: &MoveMap,
    source_now: Option<&str>,
    opts: &Options,
) -> RefCheck {
    let section = resolve(&r.target, view, moves, opts);
    let source = source_now.map(|t| anchor::reanchor(&r.source, t, opts));
    let mut flags = Vec::new();
    if section.is_stale() {
        flags.push(FlagReason::Tombstoned);
    }
    if source.as_ref().is_some_and(|s| s.status.is_drift()) {
        flags.push(FlagReason::SourceChanged);
    }
    RefCheck {
        section,
        source,
        flags,
    }
}
