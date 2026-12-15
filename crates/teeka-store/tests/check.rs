//! The hash check: each document's sidecar holds the hash of the file as
//! teeka last wrote or read it, so a write that bypasses teeka is caught.

use teeka_store::{Channel, Error, HashCheck, Store};

const DOC: &str = "# Notes\nfirst\nsecond\n";

/// A workspace with `notes/a.md` on disk and tracked, as the CLI would do.
fn tracked() -> (tempfile::TempDir, Store) {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("notes")).unwrap();
    std::fs::write(ws.path().join("notes/a.md"), DOC).unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes/a.md", DOC).unwrap();
    (ws, store)
}

#[test]
fn a_tracked_file_checks_clean() {
    let (ws, store) = tracked();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Clean);
    drop(store);
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Clean);
}

#[test]
fn a_write_that_bypasses_teeka_is_caught() {
    let (ws, mut store) = tracked();
    let edited = "# Notes\nfirst\nsecond, edited by hand\n";
    std::fs::write(ws.path().join("notes/a.md"), edited).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::External);

    // Recording the edit brings the file back in step.
    store.record_external("notes/a.md", edited).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Clean);
}

#[test]
fn a_deleted_file_is_missing() {
    let (ws, store) = tracked();
    std::fs::remove_file(ws.path().join("notes/a.md")).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Missing);
}

#[test]
fn an_approved_proposal_waits_to_be_baked() {
    let (ws, mut store) = tracked();
    let p = store.open_proposal("Fix the second line").unwrap();
    store
        .stage_text(p, "notes/a.md", "# Notes\nfirst\nsecond, fixed\n")
        .unwrap();
    // Staging alone leaves the file as approved.
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Clean);
    store.approve(p).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Unbaked);

    // Baking is not done yet, so the store refuses to record it.
    assert!(matches!(store.baked("notes/a.md"), Err(Error::NotBaked(_))));
    // The CLI writes the approved text, then tells the store.
    let text = store.render("notes/a.md", Channel::Main).unwrap().text();
    std::fs::write(ws.path().join("notes/a.md"), text).unwrap();
    store.baked("notes/a.md").unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Clean);
}

#[test]
fn checking_an_untracked_file_fails() {
    let (_ws, store) = tracked();
    assert!(matches!(store.check("other.md"), Err(Error::NotTracked(_))));
}

#[test]
fn a_hand_edit_back_to_the_approved_text_can_be_recorded_as_clean() {
    let (ws, mut store) = tracked();
    let p = store.open_proposal("Fix the second line").unwrap();
    let fixed = "# Notes\nfirst\nsecond, fixed\n";
    store.stage_text(p, "notes/a.md", fixed).unwrap();
    store.approve(p).unwrap();
    // Someone writes the approved text by hand instead of letting teeka bake it.
    std::fs::write(ws.path().join("notes/a.md"), fixed).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::External);

    // Nothing new to record, but the sidecar learns the file's hash.
    assert!(
        store
            .record_external("notes/a.md", fixed)
            .unwrap()
            .is_none()
    );
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Clean);
}

#[test]
fn check_and_baked_refuse_paths_outside_the_workspace() {
    let (_ws, mut store) = tracked();
    assert!(matches!(store.check("../a.md"), Err(Error::BadPath(_))));
    assert!(matches!(store.baked("/etc/a.md"), Err(Error::BadPath(_))));
}

#[test]
fn an_empty_document_that_is_missing_is_not_baked() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("e.md"), "").unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("e.md", "").unwrap();
    std::fs::remove_file(ws.path().join("e.md")).unwrap();
    assert!(matches!(store.baked("e.md"), Err(Error::NotBaked(_))));
}

#[test]
fn a_store_opens_in_a_workspace_that_does_not_exist_yet() {
    let parent = tempfile::tempdir().unwrap();
    let ws = parent.path().join("new/ws");
    Store::open(&ws).unwrap();
    assert!(ws.join(".teeka").is_dir());
}
