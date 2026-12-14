//! Store behaviour on temporary workspaces with synthetic text.

use pijul_core::pristine::Base32;
use teeka_store::{Channel, STORE_DIR, Store};

#[test]
fn open_creates_the_store_layout_and_reopens() {
    let ws = tempfile::tempdir().unwrap();
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.root(), ws.path());
    let dir = ws.path().join(STORE_DIR);
    assert!(dir.join("pristine/db").is_file());
    assert!(dir.join("changes").is_dir());
    drop(store);
    Store::open(ws.path()).unwrap();
}

const DOC: &str =
    "# Notes\nRust 1.80 stabilised LazyCell.\nThe source says 2024-07-25.\n## Later\nTail.\n";

#[test]
fn tracked_text_renders_back_with_one_id_per_line() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let hash = store.track("notes.md", DOC).unwrap();
    let r = store.render("notes.md", Channel::Main).unwrap();
    assert_eq!(r.text(), DOC);
    assert_eq!(r.lines.len(), 5);
    // Every line of the first version comes from the tracking patch.
    assert!(r.lines.iter().all(|(id, _)| id.change == hash.to_base32()));
    let ids: std::collections::HashSet<_> = r.lines.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(ids.len(), 5);
}

#[test]
fn ids_survive_edits_and_reopening() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes.md", DOC).unwrap();
    let before = store.render("notes.md", Channel::Main).unwrap();

    let edited = "# Notes\nAdded above.\nRust 1.80 stabilised LazyCell.\nThe source says 2024-07-26.\n## Later\nTail.\n";
    let hash = store.record_external("notes.md", edited).unwrap().unwrap();
    drop(store);
    let store = Store::open(ws.path()).unwrap();
    let after = store.render("notes.md", Channel::Main).unwrap();
    assert_eq!(after.text(), edited);

    let id = |r: &teeka_store::Rendered, text: &str| {
        r.lines
            .iter()
            .find(|(_, l)| l == text)
            .map(|(id, _)| id.clone())
            .unwrap()
    };
    // Untouched lines keep their IDs; the rewritten and added lines are new.
    for kept in [
        "# Notes",
        "Rust 1.80 stabilised LazyCell.",
        "## Later",
        "Tail.",
    ] {
        assert_eq!(id(&before, kept), id(&after, kept), "{kept}");
    }
    assert_eq!(id(&after, "Added above.").change, hash.to_base32());
    assert_eq!(
        id(&after, "The source says 2024-07-26.").change,
        hash.to_base32()
    );
}

#[test]
fn documents_in_one_workspace_do_not_disturb_each_other() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes/a.md", DOC).unwrap();
    store.track("notes/b.md", "# B\nbee\n").unwrap();
    store.track("c.md", "# C\nsea\n").unwrap();
    store
        .record_external("notes/a.md", "# Notes\nshort\n")
        .unwrap();
    store.record_external("c.md", "# C\nocean\n").unwrap();
    let text = |p| store.render(p, Channel::Main).unwrap().text();
    assert_eq!(text("notes/a.md"), "# Notes\nshort\n");
    assert_eq!(text("notes/b.md"), "# B\nbee\n");
    assert_eq!(text("c.md"), "# C\nocean\n");
}

#[test]
fn text_without_a_final_newline_round_trips() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let text = "# Notes\nno newline at the end";
    store.track("notes.md", text).unwrap();
    assert_eq!(
        store.render("notes.md", Channel::Main).unwrap().text(),
        text
    );
    assert!(store.record_external("notes.md", text).unwrap().is_none());
    store
        .record_external("notes.md", "# Notes\nnow with one\n")
        .unwrap();
    let r = store.render("notes.md", Channel::Main).unwrap();
    assert_eq!(r.text(), "# Notes\nnow with one\n");
}

#[test]
fn unchanged_text_records_nothing_and_tracking_twice_fails() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes.md", DOC).unwrap();
    assert!(store.record_external("notes.md", DOC).unwrap().is_none());
    assert!(matches!(
        store.track("notes.md", DOC),
        Err(teeka_store::Error::AlreadyTracked(_))
    ));
    assert!(matches!(
        store.render("other.md", Channel::Main),
        Err(teeka_store::Error::NotTracked(_))
    ));
}

mod view {
    use super::DOC;
    use teeka_core::pointer::{LineGraph, LineId, LineState};
    use teeka_store::{Channel, Store, markdown_heading};

    #[test]
    fn live_removed_and_foreign_ids_are_told_apart() {
        let ws = tempfile::tempdir().unwrap();
        let mut store = Store::open(ws.path()).unwrap();
        store.track("notes.md", DOC).unwrap();
        store
            .track("other.md", "# Other\nSomething else.\n")
            .unwrap();
        let v0 = store
            .view("notes.md", Channel::Main, markdown_heading)
            .unwrap();
        let rewritten = v0.lines()[2].id.clone();
        let other = store
            .view("other.md", Channel::Main, markdown_heading)
            .unwrap();
        let foreign = other.lines()[1].id.clone();

        let edited = DOC.replace("2024-07-25", "2024-07-26");
        store.record_external("notes.md", &edited).unwrap();
        let v1 = store
            .view("notes.md", Channel::Main, markdown_heading)
            .unwrap();

        assert_eq!(v1.state(&v0.lines()[1].id), LineState::Alive(1));
        assert_eq!(v1.state(&rewritten), LineState::Tombstoned);
        // A line of another document, and an ID no patch made, are unknown here.
        assert_eq!(v1.state(&foreign), LineState::Unknown);
        assert_eq!(
            v1.state(&LineId::new("NOSUCHCHANGE", 0)),
            LineState::Unknown
        );
        assert_eq!(
            v1.state(&LineId::new(rewritten.change.clone(), 1)),
            LineState::Unknown
        );
    }

    #[test]
    fn headings_are_classified_by_the_given_function() {
        let ws = tempfile::tempdir().unwrap();
        let mut store = Store::open(ws.path()).unwrap();
        store.track("notes.md", DOC).unwrap();
        let v = store
            .view("notes.md", Channel::Main, markdown_heading)
            .unwrap();
        let levels: Vec<_> = v.lines().iter().map(|l| l.heading).collect();
        assert_eq!(levels, [Some(1), None, None, Some(2), None]);
    }

    #[test]
    fn markdown_headings() {
        assert_eq!(markdown_heading("# A"), Some(1));
        assert_eq!(markdown_heading("   ###### F"), Some(6));
        assert_eq!(markdown_heading("##"), Some(2));
        assert_eq!(markdown_heading("####### seven"), None);
        assert_eq!(markdown_heading("#hashtag"), None);
        assert_eq!(markdown_heading("    # code"), None);
    }
}

#[test]
fn paths_must_stay_inside_the_workspace() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("escape.md"), "mine\n").unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    for bad in [
        "../../escape.md",
        "notes/../../x.md",
        "/etc/x.md",
        "./a.md",
        "",
        "notes//a.md",
        ".teeka/log",
        ".teeka",
        "notes/.teeka-tmp.a.md",
        "C:/x.md",
        "notes/a.md:stream",
    ] {
        assert!(
            matches!(store.track(bad, DOC), Err(teeka_store::Error::BadPath(_))),
            "{bad:?}"
        );
    }
    store.track("notes/a.md", DOC).unwrap();
    // Nothing the store wrote landed on the user's file.
    assert_eq!(
        std::fs::read_to_string(ws.path().join("escape.md")).unwrap(),
        "mine\n"
    );
}
