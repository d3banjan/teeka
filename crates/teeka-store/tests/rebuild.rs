//! The pristine is a cache: it is rebuilt from `.teeka/log` and the change
//! files whenever it is missing or out of step with the log.

use teeka_store::{Channel, STORE_DIR, Store};

const DOC: &str = "# Notes\nfirst\nsecond\n";

fn pristine(ws: &std::path::Path) -> std::path::PathBuf {
    ws.join(STORE_DIR).join("pristine")
}

#[test]
fn a_deleted_pristine_is_rebuilt_with_the_same_ids_and_state() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes/a.md", DOC).unwrap();
    store.track("b.md", "# B\nbee\n").unwrap();
    store
        .record_external("notes/a.md", "# Notes\nfirst\nthird\n")
        .unwrap();
    let a = store.render("notes/a.md", Channel::Main).unwrap();
    let b = store.render("b.md", Channel::Main).unwrap();
    let state = store.state(Channel::Main).unwrap();
    drop(store);

    std::fs::remove_dir_all(pristine(ws.path())).unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    assert_eq!(store.render("notes/a.md", Channel::Main).unwrap(), a);
    assert_eq!(store.render("b.md", Channel::Main).unwrap(), b);
    assert_eq!(store.state(Channel::Main).unwrap(), state);

    // The rebuilt store keeps working.
    store.record_external("b.md", "# B\nbees\n").unwrap();
    assert_eq!(
        store.render("b.md", Channel::Main).unwrap().text(),
        "# B\nbees\n"
    );
}

#[test]
fn a_pristine_behind_the_log_is_rebuilt() {
    let ws = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    drop(store);
    // A pristine left over from before the later patches, as after a crash
    // or a sync that brought newer change files and log lines.
    let old = backup.path().join("db");
    std::fs::copy(pristine(ws.path()).join("db"), &old).unwrap();

    let mut store = Store::open(ws.path()).unwrap();
    store
        .record_external("a.md", "# Notes\nfirst\nchanged\n")
        .unwrap();
    let latest = store.render("a.md", Channel::Main).unwrap();
    let state = store.state(Channel::Main).unwrap();
    drop(store);
    std::fs::copy(&old, pristine(ws.path()).join("db")).unwrap();

    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.render("a.md", Channel::Main).unwrap(), latest);
    assert_eq!(store.state(Channel::Main).unwrap(), state);
}

#[test]
fn a_logged_patch_whose_change_file_has_not_arrived_is_named() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let late = store
        .record_external("a.md", "# Notes\nfirst\nlater\n")
        .unwrap()
        .unwrap();
    drop(store);
    // As when sync brings the log line before the change file.
    let s = pijul_core::pristine::Base32::to_base32(&late);
    let file = ws
        .path()
        .join(STORE_DIR)
        .join("changes")
        .join(&s[..2])
        .join(format!("{}.change", &s[2..]));
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir_all(pristine(ws.path())).unwrap();

    match Store::open(ws.path()) {
        Err(teeka_store::Error::MissingChange(h)) => assert_eq!(h, late),
        Err(e) => panic!("expected MissingChange, got {e}"),
        Ok(_) => panic!("expected MissingChange, got a store"),
    }
}

#[test]
fn open_proposals_are_rebuilt_from_their_base() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let p = store.open_proposal("Older proposal").unwrap();
    store.stage_text(p, "a.md", "# Notes\nfirst\n").unwrap();
    // main moves on after p was opened; q is opened on top of it.
    store
        .record_external("a.md", "# Notes\nfirst\nsecond\nthird\n")
        .unwrap();
    let q = store.open_proposal("Newer proposal").unwrap();
    store
        .stage_text(q, "a.md", "# Notes\nfirst\nsecond\nthird\nfourth\n")
        .unwrap();
    let rp = store.render("a.md", Channel::Proposal(p)).unwrap();
    let rq = store.render("a.md", Channel::Proposal(q)).unwrap();
    drop(store);

    std::fs::remove_dir_all(pristine(ws.path())).unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    // Each proposal is main as it was when it was opened, plus its patches.
    assert_eq!(store.render("a.md", Channel::Proposal(p)).unwrap(), rp);
    assert_eq!(store.render("a.md", Channel::Proposal(q)).unwrap(), rq);
    store.approve(q).unwrap();
    assert_eq!(store.render("a.md", Channel::Main).unwrap(), rq);
}

#[test]
fn a_pristine_missing_a_proposal_is_rebuilt() {
    let ws = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    drop(store);
    let old = backup.path().join("db");
    std::fs::copy(pristine(ws.path()).join("db"), &old).unwrap();

    // main is unchanged, but the old pristine has no channel for p.
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Shorten").unwrap();
    store.stage_text(p, "a.md", "# Notes\n").unwrap();
    drop(store);
    std::fs::copy(&old, pristine(ws.path()).join("db")).unwrap();

    let store = Store::open(ws.path()).unwrap();
    assert_eq!(
        store.render("a.md", Channel::Proposal(p)).unwrap().text(),
        "# Notes\n"
    );
}

/// Copy the pristine aside, run `f`, then put the old pristine back: the
/// state a crash leaves when the truth files were written but the pristine
/// transaction never committed.
fn with_old_pristine(ws: &std::path::Path, f: impl FnOnce()) {
    let backup = tempfile::tempdir().unwrap();
    let old = backup.path().join("db");
    std::fs::copy(pristine(ws).join("db"), &old).unwrap();
    f();
    std::fs::copy(&old, pristine(ws).join("db")).unwrap();
}

#[test]
fn a_denied_proposal_stays_closed_if_its_channel_survived() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let p = store.open_proposal("Not wanted").unwrap();
    store.stage_text(p, "a.md", "# Notes\n").unwrap();
    drop(store);
    with_old_pristine(ws.path(), || {
        Store::open(ws.path()).unwrap().deny(p).unwrap();
    });

    let store = Store::open(ws.path()).unwrap();
    assert!(store.proposals().unwrap().is_empty());
    assert!(matches!(
        store.render("a.md", Channel::Proposal(p)),
        Err(teeka_store::Error::NoProposal(_))
    ));
}

#[test]
fn an_approved_empty_proposal_stays_closed_if_its_channel_survived() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let p = store.open_proposal("Nothing yet").unwrap();
    drop(store);
    with_old_pristine(ws.path(), || {
        Store::open(ws.path()).unwrap().approve(p).unwrap();
    });

    let store = Store::open(ws.path()).unwrap();
    assert!(store.proposals().unwrap().is_empty());
    assert!(matches!(
        store.render("a.md", Channel::Proposal(p)),
        Err(teeka_store::Error::NoProposal(_))
    ));
}

#[test]
fn a_staged_patch_survives_a_pristine_that_missed_it() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let p = store.open_proposal("Shorten").unwrap();
    drop(store);
    with_old_pristine(ws.path(), || {
        Store::open(ws.path())
            .unwrap()
            .stage_text(p, "a.md", "# Notes\n")
            .unwrap();
    });

    let store = Store::open(ws.path()).unwrap();
    assert_eq!(
        store.render("a.md", Channel::Proposal(p)).unwrap().text(),
        "# Notes\n"
    );
}
