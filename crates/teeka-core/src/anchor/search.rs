//! Finding a quote in new text without history: exact search ranked by
//! context, then approximate search (edit distance) near the old position.
//! Everything works on code-point slices and is deterministic.

use std::ops::Range;

/// Longest run where `a` and `b` agree, read from their ends.
fn common_suffix(a: &[char], b: &[char]) -> usize {
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

fn common_prefix(a: &[char], b: &[char]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Every start index where `pat` occurs in `text`, overlaps included.
/// Knuth-Morris-Pratt: linear in both lengths, also on repetitive text.
pub(crate) fn occurrences(text: &[char], pat: &[char]) -> Vec<usize> {
    find_all(text, pat, usize::MAX)
}

/// The first `limit` start indexes of `pat` in `text`.
pub(crate) fn find_all(text: &[char], pat: &[char], limit: usize) -> Vec<usize> {
    let mut out = Vec::new();
    if pat.is_empty() || pat.len() > text.len() || limit == 0 {
        return out;
    }
    // fail[i]: length of the longest proper border of pat[..=i].
    let mut fail = vec![0; pat.len()];
    let mut k = 0;
    for i in 1..pat.len() {
        while k > 0 && pat[i] != pat[k] {
            k = fail[k - 1];
        }
        if pat[i] == pat[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let mut k = 0;
    for (i, c) in text.iter().enumerate() {
        while k > 0 && *c != pat[k] {
            k = fail[k - 1];
        }
        if *c == pat[k] {
            k += 1;
        }
        if k == pat.len() {
            out.push(i + 1 - k);
            if out.len() == limit {
                break;
            }
            k = fail[k - 1];
        }
    }
    out
}

/// Separate (non-overlapping) copies of `pat` in `text`, counted left to
/// right.
pub(crate) fn count_copies(text: &[char], pat: &[char]) -> usize {
    let mut n = 0;
    let mut next = 0;
    for i in occurrences(text, pat) {
        if i >= next {
            n += 1;
            next = i + pat.len();
        }
    }
    n
}

/// Best exact occurrence of `exact`: most matching context first, then
/// nearest to `expected`, then leftmost.
pub(crate) fn best_exact(
    text: &[char],
    exact: &[char],
    prefix: &[char],
    suffix: &[char],
    expected: usize,
) -> Option<Range<usize>> {
    occurrences(text, exact)
        .into_iter()
        .min_by_key(|&h| {
            let ctx =
                common_suffix(&text[..h], prefix) + common_prefix(&text[h + exact.len()..], suffix);
            (usize::MAX - ctx, h.abs_diff(expected), h)
        })
        .map(|h| h..h + exact.len())
}

/// Every approximate occurrence of `pat` with at most `max_err` edits
/// (Sellers' algorithm), one per end position: `(span, cost)`.
fn approx_all(text: &[char], pat: &[char], max_err: usize) -> Vec<(Range<usize>, usize)> {
    let m = pat.len();
    let mut out = Vec::new();
    if m == 0 {
        return out;
    }
    // cost[j] = edits to match pat[..j] ending at the current text position;
    // start[j] = where that match begins in the text.
    let mut cost: Vec<usize> = (0..=m).collect();
    let mut start = vec![0usize; m + 1];
    let (mut ncost, mut nstart) = (cost.clone(), start.clone());
    for (i, &t) in text.iter().enumerate() {
        ncost[0] = 0;
        nstart[0] = i + 1;
        for j in 1..=m {
            let diag = cost[j - 1] + usize::from(pat[j - 1] != t);
            let skip_pat = ncost[j - 1] + 1;
            let skip_text = cost[j] + 1;
            (ncost[j], nstart[j]) = if diag <= skip_pat && diag <= skip_text {
                (diag, start[j - 1])
            } else if skip_pat <= skip_text {
                (skip_pat, nstart[j - 1])
            } else {
                (skip_text, start[j])
            };
        }
        std::mem::swap(&mut cost, &mut ncost);
        std::mem::swap(&mut start, &mut nstart);
        if cost[m] <= max_err {
            out.push((start[m]..i + 1, cost[m]));
        }
    }
    out
}

/// Lowest-cost approximate occurrence, ties broken by distance to
/// `expected`, then by start and end.
fn approx(
    text: &[char],
    pat: &[char],
    max_err: usize,
    expected: usize,
) -> Option<(Range<usize>, usize)> {
    approx_all(text, pat, max_err)
        .into_iter()
        .min_by_key(|(r, c)| (*c, r.start.abs_diff(expected), r.start, r.end))
}

/// Quotes longer than this are matched by head and tail instead of whole,
/// to keep the search linear in the text length.
pub(crate) const WHOLE_QUOTE_MAX: usize = 256;
const HEAD_TAIL: usize = 64;

/// Approximate occurrence of `exact`, allowing `ratio` edits per character.
pub(crate) fn best_fuzzy(
    text: &[char],
    exact: &[char],
    ratio: f64,
    expected: usize,
) -> Option<Range<usize>> {
    let budget = |n: usize| (n as f64 * ratio).floor() as usize;
    let m = exact.len();
    if m <= WHOLE_QUOTE_MAX {
        return approx(text, exact, budget(m), expected).map(|(r, _)| r);
    }
    // Rank every compatible head/tail pair, so a decoy head or tail cannot
    // hide a valid match: least total cost, then nearest to `expected`.
    let (head, tail) = (&exact[..HEAD_TAIL], &exact[m - HEAD_TAIL..]);
    let heads = approx_all(text, head, budget(HEAD_TAIL));
    let tails = approx_all(text, tail, budget(HEAD_TAIL));
    heads
        .iter()
        .flat_map(|(h, hc)| {
            tails.iter().filter_map(move |(t, tc)| {
                let len = t.end.checked_sub(h.start)?;
                (t.start >= h.end && 2 * len >= m && len <= 2 * m).then(|| {
                    (
                        (hc + tc, h.start.abs_diff(expected), h.start, t.end),
                        h.start..t.end,
                    )
                })
            })
        })
        .min_by_key(|(k, _)| *k)
        .map(|(_, r)| r)
}

/// Characters of a quote's own edge that must still match for that edge to
/// count as untouched.
const EDGE: usize = 8;
/// Slack, beyond half the quote's length, for how far an edge may move.
/// EDGE and SLACK are the values the teeka-bench prototype was measured with.
const SLACK: usize = 16;

/// Move the edges of an approximate match to where the stored context says
/// the span begins and ends.
///
/// Approximate search finds a span about as long as the old quote, so an edit
/// that grew or shrank the text at an edge leaves that edge mid-edit. An edge
/// moves only when the quote's own first (or last) characters no longer match
/// there, and only to the single exact occurrence of the stored prefix (or
/// suffix) within half the quote's length plus [`SLACK`] of it.
/// Whitespace the quote does not have at an edge is then trimmed.
pub(crate) fn snap_edges(
    t: &[char],
    exact: &[char],
    prefix: &[char],
    suffix: &[char],
    span: Range<usize>,
) -> Range<usize> {
    let (s, e) = (span.start, span.end);
    if t[s..e] == *exact {
        return span;
    }
    let k = EDGE.min(exact.len());
    let reach = exact.len() / 2 + SLACK;
    let has_text = |c: &[char]| c.iter().any(|x| !x.is_whitespace());
    let (mut ns, mut ne) = (s, e);
    if has_text(prefix) && !t[s..].starts_with(&exact[..k]) {
        // Candidate prefix starts: within `reach` of where it sat before.
        let lo = s.saturating_sub(prefix.len() + reach);
        let hi = (s + reach).saturating_sub(prefix.len()).min(t.len());
        let hits: Vec<usize> = (lo..=hi)
            .filter(|&i| t[i..].starts_with(prefix))
            .map(|i| i + prefix.len())
            .collect();
        if let [h] = hits[..] {
            ns = h;
        }
    }
    if has_text(suffix) && !t[..e].ends_with(&exact[exact.len() - k..]) {
        let lo = e.saturating_sub(reach);
        let hi = (e + reach).min(t.len());
        let hits: Vec<usize> = (lo..=hi).filter(|&i| t[i..].starts_with(suffix)).collect();
        if let [h] = hits[..] {
            ne = h;
        }
    }
    if !exact.first().is_some_and(|c| c.is_whitespace()) {
        while ns < ne && t[ns].is_whitespace() {
            ns += 1;
        }
    }
    if !exact.last().is_some_and(|c| c.is_whitespace()) {
        while ne > ns && t[ne - 1].is_whitespace() {
            ne -= 1;
        }
    }
    if ns < ne { ns..ne } else { span }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn exact_prefers_context_over_distance() {
        let text = c("the cat sat. a cat ran.");
        let r = best_exact(&text, &c("cat"), &c("a "), &c(" ran"), 0).unwrap();
        assert_eq!(r, 15..18);
    }

    #[test]
    fn exact_without_context_picks_nearest() {
        let text = c("ab ab ab");
        assert_eq!(best_exact(&text, &c("ab"), &[], &[], 4), Some(3..5));
    }

    #[test]
    fn approx_finds_edited_span() {
        let text = c("one two three four five");
        let (r, cost) = approx(&text, &c("two thre fur"), 3, 0).unwrap();
        assert_eq!(cost, 2);
        assert_eq!(text[r].iter().collect::<String>(), "two three four");
    }

    #[test]
    fn long_quote_skips_decoy_head() {
        let mut x = 12345u32;
        let quote: String = (0..300)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                char::from(b'a' + ((x >> 16) % 26) as u8)
            })
            .collect();
        let head: String = quote.chars().take(HEAD_TAIL).collect();
        // A decoy copy of the head sits closest to the expected position,
        // with no tail after it in range.
        let text = format!("{quote} {}{head}", "-".repeat(700));
        let (q, t) = (c(&quote), c(&text));
        assert_eq!(best_fuzzy(&t, &q, 0.25, t.len() - HEAD_TAIL), Some(0..300));
    }

    #[test]
    fn approx_respects_budget() {
        assert!(approx(&c("completely different"), &c("xyzzy"), 1, 0).is_none());
    }
}
