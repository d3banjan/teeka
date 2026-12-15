use teeka_settings::{Change, Layer, Log, Source, resolve};

const CUTOFF: &str = "dedupe.similarity_cutoff";

fn set(log: &mut Log, layer: Layer, value: f64) {
    log.record(
        Change {
            key: CUTOFF,
            layer,
            value: Some(value),
            by: "test",
            why: "test",
            evidence: None,
        },
        "t",
    )
    .unwrap();
}

#[test]
fn default_then_tuned_then_user_then_flag() {
    let mut log = Log::default();
    let r = resolve(&log, CUTOFF, None).unwrap();
    assert_eq!((r.value, r.source), (0.34, Source::Default));

    set(&mut log, Layer::Tuned, 0.41);
    let r = resolve(&log, CUTOFF, None).unwrap();
    assert_eq!((r.value, r.source), (0.41, Source::Tuned));

    set(&mut log, Layer::User, 0.45);
    let r = resolve(&log, CUTOFF, None).unwrap();
    assert_eq!((r.value, r.source), (0.45, Source::User));
    assert_eq!(
        (r.tuned, r.user, r.key.default),
        (Some(0.41), Some(0.45), 0.34)
    );

    let r = resolve(&log, CUTOFF, Some(0.5)).unwrap();
    assert_eq!((r.value, r.source), (0.5, Source::Flag));
}

#[test]
fn a_user_override_wins_over_a_later_tuned_value() {
    let mut log = Log::default();
    set(&mut log, Layer::User, 0.45);
    set(&mut log, Layer::Tuned, 0.41);
    let r = resolve(&log, CUTOFF, None).unwrap();
    assert_eq!((r.value, r.source), (0.45, Source::User));
}

#[test]
fn refuses_unknown_keys_and_out_of_range_flags() {
    let log = Log::default();
    assert!(resolve(&log, "dedupe.nope", None).is_err());
    assert!(resolve(&log, CUTOFF, Some(3.0)).is_err());
}

#[test]
fn a_stored_value_outside_today_s_range_is_ignored_and_named() {
    let tuned = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"tuned","value":0.41,"was":null,"by":"me","why":"ok"}"#;
    let user = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":7,"was":null,"by":"me","why":"ok"}"#;
    let log = Log::parse(&format!("{tuned}\n{user}\n")).unwrap();
    let r = resolve(&log, CUTOFF, None).unwrap();
    assert_eq!((r.value, r.source), (0.41, Source::Tuned));
    assert_eq!(r.user, None);
    assert_eq!(r.ignored.len(), 1, "{:?}", r.ignored);
    assert!(
        r.ignored[0].contains("user") && r.ignored[0].contains('7'),
        "{:?}",
        r.ignored
    );
}
