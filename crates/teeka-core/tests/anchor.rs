//! Re-anchoring quotes in changed text, and drift detection.
//! Every case is deterministic: fixed texts, and a fixed-seed generator for
//! the randomized edits.

use teeka_core::anchor::{
    Options, Snapshot, Status, TextAnchor, TextQuoteSelector, Via, anchor, anchor_quote,
    find_quote, reanchor,
};

/// How many times `anchor`'s full pattern (prefix, quote and suffix) occurs
/// in `text`, overlaps included. More than one means only the stored
/// position tells the copies apart.
fn pattern_count(anchor: &TextAnchor, text: &str) -> usize {
    let q = &anchor.quote;
    let pat: Vec<char> = format!("{}{}{}", q.prefix, q.exact, q.suffix)
        .chars()
        .collect();
    let t: Vec<char> = text.chars().collect();
    if pat.is_empty() || pat.len() > t.len() {
        return 0;
    }
    t.windows(pat.len())
        .filter(|w| *w == pat.as_slice())
        .count()
}

const DOC: &str = "Alpha opens the report. The river rose two metres overnight. \
                   Crews closed the bridge at dawn. Beta closes the report.";

fn opts() -> Options {
    Options::default()
}

fn quote_anchor(text: &str, quote: &str) -> TextAnchor {
    anchor_quote(&Snapshot::new(text), quote, &opts()).unwrap()
}

fn slice(text: &str, span: &std::ops::Range<usize>) -> String {
    text.chars().skip(span.start).take(span.len()).collect()
}

fn resolve(a: &TextAnchor, new: &str) -> (Option<String>, Status, Via) {
    let r = reanchor(a, new, &opts());
    (r.span.as_ref().map(|s| slice(new, s)), r.status, r.via)
}

#[test]
fn same_text_is_unchanged() {
    let a = quote_anchor(DOC, "The river rose two metres");
    assert_eq!(
        resolve(&a, DOC),
        (
            Some("The river rose two metres".into()),
            Status::Unchanged,
            Via::Position
        )
    );
}

#[test]
fn insert_before_is_a_move() {
    let a = quote_anchor(DOC, "closed the bridge");
    let new = DOC.replace("Alpha opens", "Alpha, in a short note, opens");
    assert_eq!(
        resolve(&a, &new),
        (Some("closed the bridge".into()), Status::Moved, Via::Quote)
    );
}

#[test]
fn edit_inside_is_drift() {
    let a = quote_anchor(DOC, "The river rose two metres overnight.");
    let new = DOC.replace("two metres", "three metres");
    let (text, status, via) = resolve(&a, &new);
    assert_eq!(
        text.as_deref(),
        Some("The river rose three metres overnight.")
    );
    assert_eq!((status, via), (Status::Changed, Via::Fuzzy));
    assert!(status.is_drift());
}

#[test]
fn deleted_span_is_orphaned() {
    let a = quote_anchor(DOC, "Crews closed the bridge at dawn.");
    let new = DOC.replace(" Crews closed the bridge at dawn.", "");
    assert_eq!(resolve(&a, &new), (None, Status::Orphaned, Via::None));
}

#[test]
fn rewritten_span_is_orphaned() {
    let a = quote_anchor(DOC, "Crews closed the bridge at dawn.");
    let new = DOC.replace(
        "Crews closed the bridge at dawn.",
        "Nobody knew what came next, either.",
    );
    assert_eq!(resolve(&a, &new).1, Status::Orphaned);
}

#[test]
fn cut_and_paste_is_a_move() {
    let a = quote_anchor(DOC, "Crews closed the bridge at dawn.");
    let new = "Crews closed the bridge at dawn. Alpha opens the report. \
               The river rose two metres overnight. Beta closes the report.";
    assert_eq!(
        resolve(&a, new),
        (
            Some("Crews closed the bridge at dawn.".into()),
            Status::Moved,
            Via::Quote
        )
    );
}

#[test]
fn inverted_position_does_not_panic() {
    let mut a = quote_anchor(DOC, "closed the bridge");
    (a.position.start, a.position.end) = (a.position.end, a.position.start);
    assert_eq!(resolve(&a, DOC).2, Via::Quote);
}

#[test]
fn find_quote_without_position() {
    let q = TextQuoteSelector {
        exact: "bridge".into(),
        prefix: "the ".into(),
        suffix: String::new(),
    };
    assert_eq!(
        find_quote("a bridge; the bridge", &q, 0, &opts()),
        Some((14..20, true))
    );
    let q = TextQuoteSelector {
        exact: "bridges".into(),
        prefix: String::new(),
        suffix: String::new(),
    };
    assert_eq!(
        find_quote("the bridge fell", &q, 0, &opts()),
        Some((4..10, false))
    );
}

/// Repeated boilerplate longer than the context makes an anchor ambiguous:
/// its whole pattern (quote plus context) occurs more than once, and only
/// the stored position separates the copies.
#[test]
fn boilerplate_longer_than_context_is_ambiguous() {
    let block = "Figures are provisional and may be revised later without any notice to readers.";
    let doc = format!("Intro. {block} Middle. {block} End.");
    let snap = Snapshot::new(&doc);

    // Text outside the boilerplate: unique.
    let a = anchor_quote(&snap, "Middle.", &opts()).unwrap();
    assert_eq!(pattern_count(&a, &doc), 1);

    // The middle of a copy: all 32 code points of context on each side are
    // boilerplate too, so the pattern matches both copies.
    let n = block.chars().count();
    let first = "Intro. ".chars().count();
    let a = anchor(&snap, first + n / 2..first + n / 2 + 5, &opts()).unwrap();
    assert_eq!(pattern_count(&a, &doc), 2);
}

#[test]
fn duplicate_quote_resolved_by_context() {
    let old = "red apple, green pear, red apple, blue plum";
    let a = anchor(&Snapshot::new(old), 23..32, &opts()).unwrap();
    assert_eq!(a.quote.exact, "red apple");
    let new = format!("fruit: {old}");
    let r = reanchor(&a, &new, &opts());
    assert_eq!(r.span, Some(30..39));
    assert_eq!(r.status, Status::Moved);
}

#[test]
fn positions_count_code_points() {
    let old = "naïve café 🙂 menu: crème brûlée";
    let a = anchor_quote(&Snapshot::new(old), "crème brûlée", &opts()).unwrap();
    assert_eq!((a.position.start, a.position.end), (19, 31));
    let new = format!("🙂🙂 {old}");
    let r = reanchor(&a, &new, &opts());
    assert_eq!(r.span, Some(22..34));
    assert_eq!(r.status, Status::Moved);
}

// ---- randomized edits with a fixed seed ----

/// xorshift64*: tiny, dependency-free, same sequence on every platform.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const WORDS: &[&str] = &[
    "river", "bridge", "report", "dawn", "crew", "metre", "rose", "closed", "north", "south",
    "storm", "rain", "road", "town", "mayor", "said", "water", "level", "fell", "early", "late",
    "week",
];

fn words(rng: &mut Rng, n: usize) -> Vec<String> {
    (0..n)
        .map(|_| WORDS[rng.below(WORDS.len())].to_owned())
        .collect()
}

/// Edits only outside the anchored words never cause drift.
#[test]
fn random_edits_outside_span_keep_the_quote() {
    let mut rng = Rng(0x7eeca);
    for case in 0..200 {
        let mut doc = words(&mut rng, 120);
        // A distinctive span so selector search has a unique answer.
        let at = 40 + rng.below(40);
        doc.splice(
            at..at,
            ["ZETA", "quoted", "words", "OMEGA"].map(String::from),
        );
        let old = doc.join(" ");
        let a = anchor_quote(&Snapshot::new(&old), "ZETA quoted words OMEGA", &opts()).unwrap();

        for _ in 0..1 + rng.below(8) {
            let span_at = doc.iter().position(|w| w == "ZETA").unwrap();
            let i = rng.below(doc.len() + 1);
            if i > span_at && i <= span_at + 4 {
                continue;
            }
            if rng.below(2) == 0 || i == doc.len() || i == span_at {
                let n = 1 + rng.below(5);
                let new_words = words(&mut rng, n);
                doc.splice(i..i, new_words);
            } else {
                doc.remove(i);
            }
        }
        let new = doc.join(" ");
        {
            let r = reanchor(&a, &new, &opts());
            let span = r
                .span
                .clone()
                .unwrap_or_else(|| panic!("case {case}: orphaned"));
            assert_eq!(slice(&new, &span), "ZETA quoted words OMEGA", "case {case}");
            assert!(!r.status.is_drift(), "case {case}: {r:?}");
        }
    }
}

/// Replacing one word inside the span is always reported as drift, and the
/// span still covers the edited text.
#[test]
fn random_edits_inside_span_are_drift() {
    let mut rng = Rng(0xd21f7);
    for case in 0..200 {
        let mut doc = words(&mut rng, 80);
        let at = 20 + rng.below(40);
        let span_words = ["ZETA", "first", "second", "third", "OMEGA"].map(String::from);
        doc.splice(at..at, span_words);
        let old = doc.join(" ");
        let a = anchor_quote(
            &Snapshot::new(&old),
            "ZETA first second third OMEGA",
            &opts(),
        )
        .unwrap();

        let k = 1 + rng.below(3);
        doc[at + k] = "CHANGED".into();
        let new = doc.join(" ");
        let mut expected = ["ZETA", "first", "second", "third", "OMEGA"];
        expected[k] = "CHANGED";
        {
            let r = reanchor(&a, &new, &opts());
            assert_eq!(r.status, Status::Changed, "case {case}");
            assert_eq!(
                slice(&new, &r.span.unwrap()),
                expected.join(" "),
                "case {case}"
            );
        }
    }
}

/// An edit that runs past the end of the quote: the fuzzy match alone would
/// stop at the old quote's length, mid-edit. The stored suffix still sits
/// right after the new text, so the end snaps to it.
#[test]
fn edit_at_the_end_snaps_to_the_suffix() {
    let a = quote_anchor(DOC, "The river rose two metres");
    let new = DOC.replace("rose two metres", "rose two and a half metres");
    let (text, status, via) = resolve(&a, &new);
    assert_eq!(
        text.as_deref(),
        Some("The river rose two and a half metres")
    );
    assert_eq!((status, via), (Status::Changed, Via::Fuzzy));
}

/// The same at the start: the stored prefix marks where the span begins.
#[test]
fn edit_at_the_start_snaps_to_the_prefix() {
    let a = quote_anchor(DOC, "two metres overnight.");
    let new = DOC.replace("two metres overnight", "nearly three full metres overnight");
    let (text, status, _) = resolve(&a, &new);
    assert_eq!(text.as_deref(), Some("nearly three full metres overnight."));
    assert_eq!(status, Status::Changed);
}

/// An edge whose own characters still match is left where it is, even when
/// the context beside it moved: the edit was elsewhere.
#[test]
fn intact_edge_is_not_snapped() {
    let a = quote_anchor(DOC, "The river rose two metres overnight.");
    let new = DOC.replace(
        "The river rose two metres overnight.",
        "Note. The river rose 2 metres overnight.",
    );
    let (text, status, _) = resolve(&a, &new);
    assert_eq!(text.as_deref(), Some("The river rose 2 metres overnight."));
    assert_eq!(status, Status::Changed);
}

const CITED: &str = "Alpha says the sky is green (see Smith 2001) and moves on. \
                     Beta says the moon is cheese (see Smith 2001) quite firmly. \
                     Gamma says rivers run dry (see Smith 2001) every summer.";

fn beta_citation() -> TextAnchor {
    let start = CITED.find("cheese (").unwrap() + "cheese (".len();
    let a = anchor(&Snapshot::new(CITED), start..start + 14, &opts()).unwrap();
    assert_eq!(
        (a.quote.exact.as_str(), a.copies),
        ("see Smith 2001", Some(3))
    );
    a
}

/// The cited sentence is deleted, but the quote still occurs in two other
/// sentences. Neither copy has the stored context, and one copy is gone, so
/// the span is orphaned instead of silently landing on another sentence.
#[test]
fn vanished_copy_is_orphaned_not_moved() {
    let new = CITED.replace(
        " Beta says the moon is cheese (see Smith 2001) quite firmly.",
        "",
    );
    assert_eq!(
        resolve(&beta_citation(), &new),
        (None, Status::Orphaned, Via::None)
    );
}

/// All three copies survive, so a copy found without either context side is
/// still taken.
#[test]
fn no_copy_lost_keeps_the_move() {
    let new = CITED.replace(
        "Beta says the moon is cheese (see Smith 2001) quite firmly.",
        "Beta, firmly: (see Smith 2001).",
    );
    let (text, status, _) = resolve(&beta_citation(), &new);
    assert_eq!(text.as_deref(), Some("see Smith 2001"));
    assert_eq!(status, Status::Moved);
}

/// With the count unknown (an anchor from before counts were stored), the
/// old behaviour holds: the nearest copy is taken.
#[test]
fn unknown_count_keeps_the_old_behaviour() {
    let mut a = beta_citation();
    a.copies = None;
    let new = CITED.replace(
        " Beta says the moon is cheese (see Smith 2001) quite firmly.",
        "",
    );
    assert_eq!(resolve(&a, &new).1, Status::Moved);
}
