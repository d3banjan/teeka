//! Making anchors: W3C selectors over snapshots, and their JSON form.

use teeka_core::anchor::{AnchorError, Options, Snapshot, TextAnchor, anchor, anchor_quote};

fn opts() -> Options {
    Options::default()
}

#[test]
fn anchor_errors() {
    let s = Snapshot::new("one two one");
    assert_eq!(anchor(&s, 3..3, &opts()), Err(AnchorError::Empty));
    assert_eq!(
        anchor(&s, 5..20, &opts()),
        Err(AnchorError::OutOfBounds { end: 20, len: 11 })
    );
    assert_eq!(
        anchor_quote(&s, "three", &opts()),
        Err(AnchorError::NotFound)
    );
    assert_eq!(
        anchor_quote(&s, "one", &opts()),
        Err(AnchorError::Ambiguous { starts: vec![0, 8] })
    );
}

#[test]
fn snapshot_ids_are_content_hashes() {
    assert_eq!(
        Snapshot::new("").id(),
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_ne!(Snapshot::new("a").id(), Snapshot::new("b").id());
}

#[test]
fn w3c_json_round_trip() {
    let a = anchor(&Snapshot::with_id("urn:x:1", "abc def ghi"), 4..7, &opts()).unwrap();
    let json = serde_json::to_value(&a).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "type": "SpecificResource",
            "source": "urn:x:1",
            "selector": [
                {"type": "TextQuoteSelector", "exact": "def", "prefix": "abc ", "suffix": " ghi"},
                {"type": "TextPositionSelector", "start": 4, "end": 7}
            ]
        })
    );
    let back: TextAnchor = serde_json::from_value(json).unwrap();
    assert_eq!(back, a);
}

#[test]
fn w3c_json_rejects_malformed() {
    for bad in [
        serde_json::json!({"type": "Annotation", "source": "s", "selector": []}),
        serde_json::json!({"type": "SpecificResource", "source": "s",
            "selector": [{"type": "TextQuoteSelector", "exact": "x"}]}),
        serde_json::json!({"type": "SpecificResource", "source": "s",
            "selector": [{"type": "TextQuoteSelector", "exact": "x"},
                         {"type": "TextPositionSelector", "start": 3, "end": 1}]}),
    ] {
        assert!(serde_json::from_value::<TextAnchor>(bad).is_err());
    }
}
