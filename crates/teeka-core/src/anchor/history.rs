//! Re-anchoring through a snapshot history: carry the span across the diff
//! of each step, from the snapshot it was anchored in to the newest one.
//!
//! [`reanchor`](super::reanchor) sees only the selectors and the new text, so
//! it must infer from a 32-character context whether the span was deleted or
//! which of several copies it is. When the older snapshots are at hand, the
//! diff answers that instead: a character that survives a step keeps its
//! identity. The answer is silent (`unchanged` or `moved`) only when the
//! diff walk and the context search agree on the same span; any
//! disagreement is [`Status::Ambiguous`], a flag for review. With two
//! snapshots this is one diff; with every recorded revision it is one diff
//! per revision, which leaves far less to guess.
//!
//! Benchmark (teeka-benchmarks, `teeka_history`): 4 silent wrong anchors in
//! 24,993 unseen Wikipedia cases where search alone has 135.

use super::search::{self, occurrences};
use super::{Options, Resolution, Status, TextAnchor, Via, reanchor};
use similar::{Algorithm, DiffOp, capture_diff_slices};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;

use super::snapshot::Snapshot;

/// Diffs between snapshots, and their texts as code points, kept between
/// calls. Keyed by snapshot id: an id must name exactly one text (see
/// [`Snapshot::with_id`]). To reuse an id for another text, call
/// [`Alignments::forget`] first (a snapshot whose text differs from the
/// cached one is reloaded anyway, by a hash of the text). Drop the cache, or call
/// [`Alignments::clear`], when the snapshots are no longer needed.
#[derive(Default)]
pub struct Alignments {
    texts: HashMap<String, Text>,
    pairs: HashMap<(String, String), Align>,
}

impl Alignments {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget every snapshot and diff.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.pairs.clear();
    }

    /// Forget one snapshot and every diff it is part of.
    pub fn forget(&mut self, id: &str) {
        self.texts.remove(id);
        self.pairs.retain(|(a, b), _| a != id && b != id);
    }

    fn load(&mut self, snap: &Snapshot) {
        let fresh = self
            .texts
            .get(snap.id())
            .is_some_and(|t| t.hash == fingerprint(snap.text()));
        if !fresh {
            self.forget(snap.id());
            self.texts
                .insert(snap.id().to_owned(), Text::new(snap.text()));
        }
    }

    /// A loaded snapshot's text.
    fn text(&self, snap: &Snapshot) -> &Text {
        &self.texts[snap.id()]
    }

    /// The diff of two loaded snapshots, computed once.
    fn align(&mut self, a: &Snapshot, b: &Snapshot) -> &Align {
        let key = (a.id().to_owned(), b.id().to_owned());
        if !self.pairs.contains_key(&key) {
            let al = Align::new(&self.text(a).chars, &self.text(b).chars);
            self.pairs.insert(key.clone(), al);
        }
        &self.pairs[&key]
    }
}

/// A snapshot's code points, with a fingerprint to spot a revert.
struct Text {
    chars: Vec<char>,
    /// Also notices an id reused for another text.
    hash: u64,
}

impl Text {
    fn new(s: &str) -> Text {
        Text {
            chars: s.chars().collect(),
            hash: fingerprint(s),
        }
    }
}

fn fingerprint(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Find `anchor`'s span in the last of `history`.
///
/// `history` runs from the snapshot the anchor was made against (whose text
/// must hold the quote at the anchor's position) to the new snapshot, oldest
/// first. Pass every recorded revision between them when there are any;
/// two snapshots are the least. With fewer than two, or when the first does
/// not hold the quote where the anchor says, this is plain
/// [`reanchor`](super::reanchor) on the last snapshot.
///
/// A silent answer (`unchanged`, `moved`) needs two witnesses that agree:
/// the span carried through every diff, and the one exact copy that the
/// stored context identifies. Text glued to an edge of the span, an edit
/// inside it, or copies that cannot be told apart all come back as
/// `changed` or `ambiguous`, never silent.
pub fn reanchor_history(
    anchor: &TextAnchor,
    history: &[&Snapshot],
    opts: &Options,
    cache: &mut Alignments,
) -> Resolution {
    let Some(last) = history.last() else {
        return Resolution {
            span: None,
            status: Status::Orphaned,
            via: Via::None,
        };
    };
    let pos = anchor.position.start..anchor.position.end;
    let exact: Vec<char> = anchor.quote.exact.chars().collect();
    for snap in history {
        cache.load(snap);
    }
    let first = cache.text(history[0]);
    let holds =
        pos.start < pos.end && pos.end <= first.chars.len() && first.chars[pos.clone()] == *exact;
    if history.len() < 2 || !holds {
        return reanchor(anchor, last.text(), opts);
    }
    let walked = walk(history, pos.clone(), opts.context_len, cache);
    let base = reanchor(anchor, last.text(), opts);
    let src = &cache.text(history[0]).chars;
    let new = &cache.text(last).chars;
    let prefix: Vec<char> = anchor.quote.prefix.chars().collect();
    let suffix: Vec<char> = anchor.quote.suffix.chars().collect();
    let ident = identify(
        src,
        pos.clone(),
        new,
        &base,
        &prefix,
        &suffix,
        opts.context_len,
    );
    let out = agree(walked, ident, new, &exact);
    match out {
        Out::Span(span, flagged) => {
            let status = if flagged || new[span.clone()] != *exact {
                Status::Changed
            } else if span == pos {
                Status::Unchanged
            } else {
                Status::Moved
            };
            Resolution {
                span: Some(span),
                status,
                via: Via::History,
            }
        }
        Out::Ambiguous => Resolution {
            span: None,
            status: Status::Ambiguous,
            via: Via::History,
        },
        Out::Gone => Resolution {
            span: None,
            status: Status::Orphaned,
            via: Via::None,
        },
    }
}

/// What one witness says. `Span(span, flagged)`: a flagged span must be
/// reviewed even when its text is the quote.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Out {
    Span(Range<usize>, bool),
    Ambiguous,
    Gone,
}

/// Silent: anchored, unflagged, and the text there is the quote.
fn silent(o: &Out, t: &[char], q: &[char]) -> bool {
    matches!(o, Out::Span(r, false) if t[r.clone()] == *q)
}

/// Silent only when both witnesses give the same silent span; one silent
/// and the other not is a disagreement, flagged. With neither silent, the
/// first that anchors at all stands (it is a flag either way).
fn agree(a: Out, b: Out, t: &[char], q: &[char]) -> Out {
    let (sa, sb) = (silent(&a, t, q), silent(&b, t, q));
    if sa && sb && a == b {
        return a;
    }
    if sa || sb {
        return Out::Ambiguous;
    }
    for o in [&a, &b] {
        if matches!(o, Out::Span(..)) {
            return o.clone();
        }
    }
    if a != Out::Gone { a } else { b }
}

// ------------------------------------------------------------------ diff

/// An equal run of the two texts: `len` code points from `a` in the old
/// text and `b` in the new; `line` when it is a run of whole lines.
#[derive(Clone, Copy, Debug)]
struct Piece {
    a: usize,
    b: usize,
    len: usize,
    line: bool,
}

/// Two-level alignment of two texts: whole lines first, then word and
/// punctuation tokens inside each replaced block of lines. Token runs made
/// only of whitespace are not kept: a space that lines up between two
/// different words is not surviving text.
struct Align {
    pieces: Vec<Piece>,
    starts: Vec<usize>,
}

fn lines(t: &[char]) -> Vec<&[char]> {
    t.split_inclusive(|&c| c == '\n').collect()
}

fn offsets<T>(parts: &[&[T]]) -> Vec<usize> {
    let mut off = Vec::with_capacity(parts.len() + 1);
    off.push(0);
    for p in parts {
        off.push(off.last().unwrap() + p.len());
    }
    off
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Words, runs of whitespace, and single other characters.
fn tokens(t: &[char]) -> Vec<&[char]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let c = t[i];
        let mut j = i + 1;
        if is_word(c) {
            while j < t.len() && is_word(t[j]) {
                j += 1;
            }
        } else if c.is_whitespace() {
            while j < t.len() && t[j].is_whitespace() {
                j += 1;
            }
        }
        out.push(&t[i..j]);
        i = j;
    }
    out
}

impl Align {
    fn new(a: &[char], b: &[char]) -> Align {
        let (la, lb) = (lines(a), lines(b));
        let (oa, ob) = (offsets(&la), offsets(&lb));
        let mut pieces = Vec::new();
        let mut hunk: Option<(usize, usize, usize, usize)> = None;
        let ops = capture_diff_slices(Algorithm::Myers, &la, &lb);
        for op in ops.iter().map(Some).chain([None]) {
            if let Some(op) = op.filter(|o| !matches!(o, DiffOp::Equal { .. })) {
                let (o, n) = (op.old_range(), op.new_range());
                hunk = Some(match hunk {
                    Some((o0, _, n0, _)) => (o0, o.end, n0, n.end),
                    None => (o.start, o.end, n.start, n.end),
                });
                continue;
            }
            if let Some((o0, o1, n0, n1)) = hunk.take() {
                let (sa0, sa1, sb0, sb1) = (oa[o0], oa[o1], ob[n0], ob[n1]);
                if sa1 > sa0 && sb1 > sb0 {
                    token_pieces(a, b, sa0..sa1, sb0..sb1, &mut pieces);
                }
            }
            if let Some(DiffOp::Equal {
                old_index,
                new_index,
                len,
            }) = op
            {
                pieces.push(Piece {
                    a: oa[*old_index],
                    b: ob[*new_index],
                    len: oa[old_index + len] - oa[*old_index],
                    line: true,
                });
            }
        }
        let starts = pieces.iter().map(|p| p.a).collect();
        Align { pieces, starts }
    }

    /// Surviving parts of old `[s, e)`: `(new start, new end, whole line)`.
    fn carry(&self, s: usize, e: usize) -> Vec<(usize, usize, bool)> {
        let mut out = Vec::new();
        let mut i = self.starts.partition_point(|&x| x <= s).saturating_sub(1);
        while i < self.pieces.len() && self.pieces[i].a < e {
            let p = self.pieces[i];
            let (lo, hi) = (s.max(p.a), e.min(p.a + p.len));
            if lo < hi {
                out.push((p.b + lo - p.a, p.b + hi - p.a, p.line));
            }
            i += 1;
        }
        out
    }

    /// New span of old `[s, e)` when all of it survives in one run.
    fn image(&self, s: usize, e: usize) -> Option<Range<usize>> {
        let parts = self.carry(s, e);
        let (first, last) = (parts.first()?, parts.last()?);
        let kept: usize = parts.iter().map(|(x, y, _)| y - x).sum();
        (kept == e - s && last.1 - first.0 == e - s).then_some(first.0..last.1)
    }
}

fn token_pieces(
    a: &[char],
    b: &[char],
    ra: Range<usize>,
    rb: Range<usize>,
    pieces: &mut Vec<Piece>,
) {
    let (ta, tb) = (tokens(&a[ra.clone()]), tokens(&b[rb.clone()]));
    let (oa, ob) = (offsets(&ta), offsets(&tb));
    for op in capture_diff_slices(Algorithm::Myers, &ta, &tb) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        {
            let all_space = ta[old_index..old_index + len]
                .iter()
                .all(|t| t.iter().all(|c| c.is_whitespace()));
            if !all_space {
                pieces.push(Piece {
                    a: ra.start + oa[old_index],
                    b: rb.start + ob[new_index],
                    len: oa[old_index + len] - oa[old_index],
                    line: false,
                });
            }
        }
    }
}

// ------------------------------------------------------------------ context

/// What the anchor's source says about telling its copy apart: context
/// grown by doubling from `ctx` until prefix + quote + suffix is unique in
/// the source; the fewest context code points that already make it unique
/// with the prefix only, the suffix only, or both sides (`None` if that
/// side alone never does).
struct Selector {
    len: usize,
    prefix: Vec<char>,
    suffix: Vec<char>,
    u_pre: Option<usize>,
    u_suf: Option<usize>,
    u_both: Option<usize>,
}

/// Whether `p` occurs exactly once in `t`.
fn unique(t: &[char], p: &[char]) -> bool {
    search::find_all(t, p, 2).len() == 1
}

fn selector(src: &[char], s: usize, e: usize, ctx: usize) -> Selector {
    let n = src.len();
    let pat = |pre: usize, suf: usize| &src[s.saturating_sub(pre)..(e + suf).min(n)];
    let mut len = ctx.max(1);
    while !unique(src, pat(len, len)) && (s > len || e + len < n) {
        len *= 2;
    }
    // The fewest context code points, with `side` saying how many go
    // before and after, that make the pattern unique.
    let fewest = |side: fn(usize) -> (usize, usize)| -> Option<usize> {
        let unique_at = |m: usize| {
            let (pre, suf) = side(m);
            unique(src, pat(pre, suf))
        };
        if !unique_at(len) {
            return None;
        }
        let (mut lo, mut hi) = (0, len);
        while lo < hi {
            let m = (lo + hi) / 2;
            if unique_at(m) {
                hi = m;
            } else {
                lo = m + 1;
            }
        }
        Some(lo)
    };
    Selector {
        len,
        prefix: src[s.saturating_sub(len)..s].to_vec(),
        suffix: src[e..(e + len).min(n)].to_vec(),
        u_pre: fewest(|m| (m, 0)),
        u_suf: fewest(|m| (0, m)),
        u_both: fewest(|m| (m, m)),
    }
}

/// Z-function of `pat`, a separator, then `text`: for each position of
/// `text`, how many code points from there agree with the start of `pat`.
/// Linear in both lengths.
fn agree_with(pat: &[char], text: impl Iterator<Item = char>) -> Vec<usize> {
    const SEP: u32 = u32::MAX; // no char has this value
    let s: Vec<u32> = pat
        .iter()
        .map(|&c| c as u32)
        .chain([SEP])
        .chain(text.map(|c| c as u32))
        .collect();
    let mut z = vec![0; s.len()];
    let (mut l, mut r) = (0, 0);
    for i in 1..s.len() {
        if i < r {
            z[i] = z[i - l].min(r - i);
        }
        while i + z[i] < s.len() && s[z[i]] == s[i + z[i]] {
            z[i] += 1;
        }
        if i + z[i] > r {
            (l, r) = (i, i + z[i]);
        }
    }
    z.split_off(pat.len() + 1)
}

/// How many stored context code points agree outward from each copy:
/// `before(h)` (with the prefix) and `after(h)` (with the suffix) for a
/// copy of length `n` at `h`. One linear pass per side, so many copies of
/// a repetitive quote do not cost a context comparison each.
struct Matched {
    before: Vec<usize>,
    after: Vec<usize>,
    len: usize,
}

impl Matched {
    fn new(t: &[char], pre: &[char], suf: &[char]) -> Matched {
        let rev_pre: Vec<char> = pre.iter().rev().copied().collect();
        Matched {
            // before[i]: agreement of t read backwards from t[len-1-i].
            before: agree_with(&rev_pre, t.iter().rev().copied()),
            after: agree_with(suf, t.iter().copied()),
            len: t.len(),
        }
    }

    fn at(&self, h: usize, n: usize) -> (usize, usize) {
        let a = if h == 0 { 0 } else { self.before[self.len - h] };
        let b = self.after.get(h + n).copied().unwrap_or(0);
        (a, b)
    }
}

/// The copies among `hits` that the stored context identifies, up to two
/// (callers only ask whether there is exactly one): the context still
/// matching around the copy was enough to single the span out in the
/// source, and that same pattern is unique in the new text.
fn identified(sel: &Selector, t: &[char], n: usize, hits: &[usize]) -> Vec<usize> {
    let m = Matched::new(t, &sel.prefix, &sel.suffix);
    hits.iter()
        .copied()
        .filter(|&h| {
            let (a, b) = m.at(h, n);
            // A side cut short by the edge of the text counts as whole.
            let ae = if a == sel.prefix.len() { sel.len } else { a };
            let be = if b == sel.suffix.len() { sel.len } else { b };
            let known = sel.u_pre.is_some_and(|u| ae >= u)
                || sel.u_suf.is_some_and(|u| be >= u)
                || sel.u_both.is_some_and(|u| ae.min(be) >= u);
            known && unique(t, &t[h - a..h + n + b])
        })
        .take(2)
        .collect()
}

/// New text glued to an edge of the copy `t[h..k]`: the character just
/// outside is not the stored neighbour.
fn glued_ctx(t: &[char], h: usize, k: usize, pre: &[char], suf: &[char]) -> bool {
    let left = h > 0 && !t[h - 1].is_whitespace() && pre.last() != Some(&t[h - 1]);
    let right = k < t.len() && !t[k].is_whitespace() && suf.first() != Some(&t[k]);
    left || right
}

/// [`glued_ctx`] with the source's own neighbours of `src[s..e]`.
fn glued(src: &[char], s: usize, e: usize, t: &[char], h: usize, k: usize) -> bool {
    glued_ctx(
        t,
        h,
        k,
        &src[s.saturating_sub(1)..s],
        &src[e..(e + 1).min(src.len())],
    )
}

/// The context witness: the search result `base` stands silent only when it
/// is the one exact copy the stored context identifies.
fn identify(
    src: &[char],
    pos: Range<usize>,
    t: &[char],
    base: &Resolution,
    prefix: &[char],
    suffix: &[char],
    ctx: usize,
) -> Out {
    let q = &src[pos.clone()];
    let Some(span) = base.span.clone() else {
        return Out::Gone;
    };
    if t[span.clone()] != *q {
        return Out::Span(span, false);
    }
    let hits = occurrences(t, q);
    let ok = identified(&selector(src, pos.start, pos.end, ctx), t, q.len(), &hits);
    match ok[..] {
        [h] => Out::Span(h..h + q.len(), glued_ctx(t, h, h + q.len(), prefix, suffix)),
        _ => Out::Ambiguous,
    }
}

// ------------------------------------------------------------------ walk

/// One diff step for old span `[s, e)`.
///
/// 1. Every character that survives keeps its identity; the span is the
///    hull of its survivors. Inserted text at an edge is never claimed, but
///    text glued to an edge flags the span.
/// 2. That holds while a letter or digit of the span survives, or any part
///    of it sits in an untouched line (punctuation and spaces in an edited
///    line carry no identity).
/// 3. A span found intact inside an edited line, when the new text holds
///    other exact copies, must also be the one copy the context identifies:
///    a diff can line a span up with a neighbouring copy.
/// 4. With no survivor the span is gone from its place. Exact copies that
///    are the intact image of another old copy were there before and are
///    ruled out; it moved if exactly one copy left is identified, else it
///    is ambiguous, or gone when none is left.
fn step(al: &Align, a: &[char], b: &[char], s: usize, e: usize, ctx: usize) -> Out {
    let q = &a[s..e];
    let n = q.len();
    let parts = al.carry(s, e);
    let anchored = parts
        .iter()
        .any(|&(ts, te, line)| line || b[ts..te].iter().any(|c| c.is_alphanumeric()));
    if anchored {
        let (ts, te) = (parts[0].0, parts[parts.len() - 1].1);
        if b[ts..te] != *q {
            return Out::Span(ts..te, true);
        }
        if grew_at_edge(al, a, b, s, e, ts, te) {
            return Out::Span(ts..te, true);
        }
        if parts.iter().all(|p| p.2) {
            return Out::Span(ts..te, false);
        }
        let hits = occurrences(b, q);
        if hits.len() == 1 || identified(&selector(a, s, e, ctx), b, n, &hits) == [ts] {
            return Out::Span(ts..te, false);
        }
        return Out::Ambiguous;
    }
    let old: HashSet<Range<usize>> = occurrences(a, q)
        .into_iter()
        .filter(|&h| h != s)
        .filter_map(|h| al.image(h, h + n))
        .collect();
    let hits: Vec<usize> = occurrences(b, q)
        .into_iter()
        .filter(|&h| !old.contains(&(h..h + n)))
        .collect();
    if hits.is_empty() {
        return Out::Gone;
    }
    match identified(&selector(a, s, e, ctx), b, n, &hits)[..] {
        [h] => Out::Span(h..h + n, glued(a, s, e, b, h, h + n)),
        _ => Out::Ambiguous,
    }
}

/// New non-space text glued to an edge of the carried span: the character
/// just outside the edge is not the image of the old one just outside it.
fn grew_at_edge(
    al: &Align,
    a: &[char],
    b: &[char],
    s: usize,
    e: usize,
    ts: usize,
    te: usize,
) -> bool {
    let same = |si: Option<usize>, ti: usize| {
        si.filter(|&i| i < a.len())
            .is_some_and(|i| al.carry(i, i + 1).first().is_some_and(|p| p.0 == ti))
    };
    let left = ts > 0 && !b[ts - 1].is_whitespace() && !same(s.checked_sub(1), ts - 1);
    let right = te < b.len() && !b[te].is_whitespace() && !same(Some(e), te);
    left || right
}

/// The diff witness: carry the span through each step of `history`. A
/// snapshot identical to an earlier one restores that one's state (a revert
/// undoes what happened in between). Edge growth is judged once, on the
/// last text against the first.
fn walk(history: &[&Snapshot], pos: Range<usize>, ctx: usize, cache: &mut Alignments) -> Out {
    let mut state = Out::Span(pos.clone(), false);
    let mut seen: HashMap<u64, Vec<(usize, Out)>> = HashMap::new();
    let key = |cache: &Alignments, i: usize| cache.text(history[i]).hash;
    let k0 = key(cache, 0);
    seen.entry(k0).or_default().push((0, state.clone()));
    for i in 1..history.len() {
        let k = key(cache, i);
        let earlier = seen.get(&k).and_then(|v| {
            v.iter()
                .find(|(j, _)| history[*j].text() == history[i].text())
                .map(|(_, o)| o.clone())
        });
        if let Some(o) = earlier {
            state = o;
            continue;
        }
        if let Out::Span(r, _) = &state {
            let r = r.clone();
            cache.align(history[i - 1], history[i]);
            let al = &cache.pairs[&(history[i - 1].id().to_owned(), history[i].id().to_owned())];
            let a = &cache.text(history[i - 1]).chars;
            let b = &cache.text(history[i]).chars;
            // Flags of a middle step are not kept: growth is judged at the end.
            state = match step(al, a, b, r.start, r.end, ctx) {
                Out::Span(r, _) => Out::Span(r, false),
                other => other,
            };
        }
        seen.entry(k).or_default().push((i, state.clone()));
    }
    let Out::Span(r, _) = state else {
        return state;
    };
    let src = &cache.text(history[0]).chars;
    let new = &cache.text(history[history.len() - 1]).chars;
    let q = &src[pos.clone()];
    if new[r.clone()] == *q && glued(src, pos.start, pos.end, new, r.start, r.end) {
        return Out::Span(r, true);
    }
    Out::Span(r, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn tokens_split_words_spaces_and_marks() {
        let t = c("ab  c, d_e");
        let got: Vec<String> = tokens(&t).iter().map(|x| x.iter().collect()).collect();
        assert_eq!(got, ["ab", "  ", "c", ",", " ", "d_e"]);
    }

    #[test]
    fn carry_keeps_untouched_lines_and_edited_words() {
        let (a, b) = (
            c("one\ntwo three\nfour\n"),
            c("zero\none\ntwo 3 three\nfour\n"),
        );
        let al = Align::new(&a, &b);
        // "one" in an untouched line moves down a line.
        assert_eq!(al.carry(0, 3), vec![(5, 8, true)]);
        // "three" survives inside an edited line.
        assert_eq!(al.carry(8, 13), vec![(15, 20, false)]);
        assert_eq!(al.image(8, 13), Some(15..20));
    }

    #[test]
    fn selector_grows_until_unique() {
        let src = c("x ab y x ab z");
        let sel = selector(&src, 2, 4, 1);
        assert!(unique(
            &src,
            &src[2 - sel.prefix.len()..4 + sel.suffix.len()]
        ));
        assert_eq!(sel.u_suf, Some(2));
    }
}
