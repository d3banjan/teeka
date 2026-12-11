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

/// Every start index where `pat` occurs in `text`.
fn occurrences(text: &[char], pat: &[char]) -> Vec<usize> {
    if pat.is_empty() || pat.len() > text.len() {
        return Vec::new();
    }
    (0..=text.len() - pat.len())
        .filter(|&i| text[i] == pat[0] && text[i..i + pat.len()] == *pat)
        .collect()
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
