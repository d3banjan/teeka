//! Re-anchoring through a snapshot history: what the diff walk adds to the
//! search, case by case.

use teeka_core::anchor::{
    Alignments, Options, Snapshot, Status, Via, anchor_quote, reanchor, reanchor_history,
};

fn run(texts: &[&str], quote: &str) -> (teeka_core::anchor::Resolution, String) {
    let snaps: Vec<Snapshot> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| Snapshot::with_id(format!("r{i}"), *t))
        .collect();
    let a = anchor_quote(&snaps[0], quote, &Options::default()).unwrap();
    let refs: Vec<&Snapshot> = snaps.iter().collect();
    let r = reanchor_history(&a, &refs, &Options::default(), &mut Alignments::new());
    let last = texts[texts.len() - 1];
    let got = r
        .span
        .as_ref()
        .map(|s| last.chars().skip(s.start).take(s.len()).collect())
        .unwrap_or_default();
    (r, got)
}

#[test]
fn appended_line_leaves_span_unchanged() {
    let (r, got) = run(
        &[
            "one\ntwo cited here\nthree\n",
            "one\ntwo cited here\nthree\nfour\n",
        ],
        "two cited here",
    );
    assert_eq!((r.status, r.via), (Status::Unchanged, Via::History));
    assert_eq!(got, "two cited here");
}

#[test]
fn inserted_header_moves_span() {
    let (r, got) = run(
        &["one\ntwo cited here\n", "# Header\n\none\ntwo cited here\n"],
        "two cited here",
    );
    assert_eq!(r.status, Status::Moved);
    assert_eq!(got, "two cited here");
}

#[test]
fn edit_inside_span_is_changed() {
    let (r, got) = run(
        &["one\ntwo cited here\n", "one\ntwo cited there\n"],
        "two cited here",
    );
    // The span is the hull of what survived; the new word is not claimed.
    assert_eq!(r.status, Status::Changed);
    assert_eq!(got, "two cited ");
}

#[test]
fn text_glued_to_an_edge_is_changed() {
    let (r, _) = run(&["a cat sat\n", "a cats sat\n"], "cat");
    assert_eq!(r.status, Status::Changed);
}

#[test]
fn deleted_span_is_not_moved_onto_a_look_alike() {
    // The cited line goes; an older copy of the same words stays. Search
    // alone finds the copy; the diff knows it was there before.
    let texts = [
        "intro\nThe bridge closed at dawn.\nlater\nnote: The bridge closed at dawn.\n",
        "intro\nlater\nnote: The bridge closed at dawn.\n",
    ];
    let snaps: Vec<Snapshot> = texts.iter().map(|t| Snapshot::new(*t)).collect();
    let a = teeka_core::anchor::anchor(&snaps[0], 6..32, &Options::default()).unwrap();
    assert_eq!(a.quote.exact, "The bridge closed at dawn.");
    let r = reanchor_history(
        &a,
        &[&snaps[0], &snaps[1]],
        &Options::default(),
        &mut Alignments::new(),
    );
    assert!(r.status.is_drift(), "{r:?}");
}

#[test]
fn copies_the_context_cannot_tell_apart_are_ambiguous() {
    // The cited copy is rewritten and an identical copy appears where
    // nothing identifies it: flagged, never silently picked.
    let texts = [
        "x\nsame words\ny\nsame words\nz\n",
        "x\nother text\ny\nsame words\nz\nsame words\n",
    ];
    let snaps: Vec<Snapshot> = texts.iter().map(|t| Snapshot::new(*t)).collect();
    let a = teeka_core::anchor::anchor(&snaps[0], 2..12, &Options::default()).unwrap();
    let r = reanchor_history(
        &a,
        &[&snaps[0], &snaps[1]],
        &Options::default(),
        &mut Alignments::new(),
    );
    assert_ne!(r.status, Status::Unchanged);
    assert_ne!(r.status, Status::Moved);
}

#[test]
fn a_revert_restores_the_span() {
    let (r, got) = run(
        &["one\ntwo cited here\n", "one\n", "one\ntwo cited here\n"],
        "two cited here",
    );
    assert_eq!(r.status, Status::Unchanged);
    assert_eq!(got, "two cited here");
}

#[test]
fn one_snapshot_is_plain_reanchor() {
    let s = Snapshot::new("alpha beta gamma");
    let a = anchor_quote(&s, "beta", &Options::default()).unwrap();
    let new = "alpha beta gamma delta";
    let plain = reanchor(&a, new, &Options::default());
    let snap = Snapshot::new(new);
    let r = reanchor_history(&a, &[&snap], &Options::default(), &mut Alignments::new());
    assert_eq!(r, plain);
}

#[test]
fn an_id_reused_for_another_text_is_reloaded() {
    // Same length in bytes, fewer code points: a stale cache would slice
    // past the end.
    let opts = Options::default();
    let mut cache = Alignments::new();
    let old = Snapshot::with_id("x", "é");
    let a = anchor_quote(&old, "é", &opts).unwrap();
    reanchor_history(&a, &[&old], &opts, &mut cache);
    let start = Snapshot::with_id("s", "ab");
    let reused = Snapshot::with_id("x", "ab");
    let a = anchor_quote(&start, "ab", &opts).unwrap();
    let r = reanchor_history(&a, &[&start, &reused], &opts, &mut cache);
    assert_eq!((r.status, r.span), (Status::Unchanged, Some(0..2)));
}
