use teeka_settings::{Change, Layer, Log};

const CUTOFF: &str = "dedupe.similarity_cutoff";
const AT: &str = "2026-12-15T13:40:00+01:00";

fn change(layer: Layer, value: Option<f64>, why: &'static str) -> Change<'static> {
    Change {
        key: CUTOFF,
        layer,
        value,
        by: "test",
        why,
        evidence: None,
    }
}

#[test]
fn empty_log_has_nothing_set() {
    let log = Log::parse("").unwrap();
    assert_eq!(log.current(CUTOFF, Layer::User), None);
    assert_eq!(log.history(CUTOFF).count(), 0);
}

#[test]
fn recorded_lines_parse_back_with_the_previous_value() {
    let mut log = Log::parse("").unwrap();
    let mut text = String::new();
    let mut tuned = change(Layer::Tuned, Some(0.41), "refit on 212 labelled cases");
    tuned.evidence = Some("events-decisions.jsonl@blake3:ab12");
    text += &log.record(tuned, AT).unwrap();
    text += &log
        .record(change(Layer::User, Some(0.45), "too many false merges"), AT)
        .unwrap();
    text += &log
        .record(change(Layer::User, Some(0.5), "still too many"), AT)
        .unwrap();
    assert_eq!(text.lines().count(), 3);
    assert!(text.ends_with('\n'));

    let back = Log::parse(&text).unwrap();
    assert_eq!(back.current(CUTOFF, Layer::Tuned), Some(0.41));
    assert_eq!(back.current(CUTOFF, Layer::User), Some(0.5));
    let h: Vec<_> = back.history(CUTOFF).collect();
    assert_eq!(h.len(), 3);
    assert_eq!(
        h[0].evidence.as_deref(),
        Some("events-decisions.jsonl@blake3:ab12")
    );
    // `was` is the same layer's previous value, not the effective one.
    assert_eq!((h[0].was, h[1].was, h[2].was), (None, None, Some(0.45)));
    assert_eq!(h[2].why, "still too many");
}

#[test]
fn unset_clears_only_its_layer() {
    let mut log = Log::parse("").unwrap();
    log.record(change(Layer::Tuned, Some(0.41), "refit"), AT)
        .unwrap();
    log.record(change(Layer::User, Some(0.45), "override"), AT)
        .unwrap();
    let line = log
        .record(change(Layer::User, None, "tuned is fine"), AT)
        .unwrap();
    assert!(line.contains(r#""value":null"#), "{line}");
    assert_eq!(log.current(CUTOFF, Layer::User), None);
    assert_eq!(log.current(CUTOFF, Layer::Tuned), Some(0.41));
}

#[test]
fn record_refuses_bad_changes() {
    let mut log = Log::parse("").unwrap();
    let mut unknown = change(Layer::User, Some(0.5), "x");
    unknown.key = "dedupe.nope";
    assert!(
        log.record(unknown, AT)
            .unwrap_err()
            .contains("unknown setting")
    );
    assert!(log.record(change(Layer::User, Some(2.0), "x"), AT).is_err());
    let no_reason = log
        .record(change(Layer::User, Some(0.5), "  "), AT)
        .unwrap_err();
    assert!(no_reason.contains("reason"), "{no_reason}");
    let nothing = log.record(change(Layer::User, None, "x"), AT).unwrap_err();
    assert!(nothing.contains("not set"), "{nothing}");
    log.record(change(Layer::User, Some(0.5), "x"), AT).unwrap();
    let same = log
        .record(change(Layer::User, Some(0.5), "again"), AT)
        .unwrap_err();
    assert!(same.contains("already"), "{same}");
    // Nothing refused was kept.
    assert_eq!(log.history(CUTOFF).count(), 1);
}

#[test]
fn parse_refuses_lines_record_would_refuse_and_names_the_line() {
    let good = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.5,"was":null,"by":"me","why":"ok"}"#;
    for (bad, says) in [
        ("not json", "line 2"),
        (
            r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.5,"was":null,"by":"me","why":""}"#,
            "reason",
        ),
        // A layer that isn't a name at all is an edit, not a newer teeka.
        (
            r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":5,"value":0.5,"was":null,"by":"me","why":"ok"}"#,
            "line 2",
        ),
    ] {
        let err = Log::parse(&format!("{good}\n{bad}\n")).unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        assert!(err.contains(says), "{err}");
    }
}

#[test]
fn parse_replays_each_line_against_the_lines_before_it() {
    let set = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.45,"was":null,"by":"me","why":"ok"}"#;
    for (bad, says) in [
        // Claims a previous value the layer never held.
        (
            r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.5,"was":0.9,"by":"me","why":"ok"}"#,
            "was",
        ),
        // Sets the value the layer already holds.
        (
            r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.45,"was":0.45,"by":"me","why":"ok"}"#,
            "already",
        ),
        // Clears a layer that holds nothing.
        (
            r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"tuned","value":null,"was":null,"by":"me","why":"ok"}"#,
            "not set",
        ),
    ] {
        let err = Log::parse(&format!("{set}\n{bad}\n")).unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        assert!(err.contains(says), "{err}");
    }
    let ok = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.5,"was":0.45,"by":"me","why":"ok"}"#;
    assert!(Log::parse(&format!("{set}\n{ok}\n")).is_ok());
}

#[test]
fn lines_for_keys_or_layers_this_build_does_not_know_are_skipped_not_fatal() {
    // Written by a newer teeka, or for a key since renamed or removed.
    let set = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.45,"was":null,"by":"me","why":"ok"}"#;
    let other_key = r#"{"at":"t","key":"dedupe.renamed_later","layer":"user","value":0.5,"was":null,"by":"me","why":"ok"}"#;
    let other_layer = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"team","value":0.5,"was":null,"by":"me","why":"ok"}"#;
    let log = Log::parse(&format!("{set}\n{other_key}\n{other_layer}\n")).unwrap();
    assert_eq!(log.current(CUTOFF, Layer::User), Some(0.45));
    assert_eq!(log.history(CUTOFF).count(), 1);
    let skipped = log.skipped();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(
        skipped[0].contains("line 2") && skipped[0].contains("dedupe.renamed_later"),
        "{skipped:?}"
    );
    assert!(
        skipped[1].contains("line 3") && skipped[1].contains("team"),
        "{skipped:?}"
    );

    // A change can still be recorded on top of them.
    let mut log = log;
    log.record(change(Layer::User, Some(0.5), "after the newer lines"), AT)
        .unwrap();
}

#[test]
fn a_stored_value_outside_today_s_range_is_read_not_refused() {
    // Recorded when the range was wider; a narrower range in a later
    // build must not break the log.
    let wide = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":7,"was":null,"by":"me","why":"ok"}"#;
    let mut log = Log::parse(&format!("{wide}\n")).unwrap();
    assert_eq!(log.current(CUTOFF, Layer::User), Some(7.0));
    // It can be replaced by a value inside the range.
    log.record(change(Layer::User, Some(0.5), "back in range"), AT)
        .unwrap();
    // Recording still checks the range.
    assert!(log.record(change(Layer::User, Some(8.0), "x"), AT).is_err());
}
