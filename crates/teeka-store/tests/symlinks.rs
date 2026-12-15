//! The store stays inside the workspace: it never follows a symlink out of
//! `.teeka/`.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use teeka_store::{Error, HashCheck, STORE_DIR, Store};

#[test]
fn a_symlinked_store_directory_is_refused() {
    for part in [
        "",
        "pristine",
        "changes",
        "proposals",
        "sidecars",
        "log",
        "cache",
        "imports",
    ] {
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = ws.path().join(STORE_DIR);
        if part.is_empty() {
            symlink(outside.path(), &dir).unwrap();
        } else {
            std::fs::create_dir(&dir).unwrap();
            symlink(outside.path(), dir.join(part)).unwrap();
        }
        assert!(
            matches!(Store::open(ws.path()), Err(Error::Symlink(_))),
            "{part:?}"
        );
        assert_eq!(
            std::fs::read_dir(outside.path()).unwrap().count(),
            0,
            "{part:?}"
        );
    }
}

#[test]
fn a_sidecar_is_never_written_through_a_symlink() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    std::fs::create_dir_all(ws.path().join(STORE_DIR).join("sidecars")).unwrap();
    symlink(
        outside.path(),
        ws.path().join(STORE_DIR).join("sidecars/notes"),
    )
    .unwrap();
    assert!(matches!(
        store.track("notes/a.md", "a\n"),
        Err(Error::Symlink(_))
    ));
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    // Refused before anything was recorded.
    assert!(store.tracked().unwrap().is_empty());
}

#[test]
fn a_symlink_in_a_document_s_place_is_not_teeka_s() {
    // Even one that points at the approved text: teeka wrote a file there.
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", "a\n").unwrap();
    std::fs::write(ws.path().join("a.md"), "a\n").unwrap();
    store.baked("a.md").unwrap();
    std::fs::write(outside.path().join("a.md"), "a\n").unwrap();
    std::fs::remove_file(ws.path().join("a.md")).unwrap();
    symlink(outside.path().join("a.md"), ws.path().join("a.md")).unwrap();
    assert_eq!(
        store.check("a.md").unwrap(),
        teeka_store::HashCheck::External
    );
    assert!(matches!(store.baked("a.md"), Err(Error::Symlink(_))));
}

#[test]
fn a_document_under_a_symlinked_folder_is_not_teeka_s() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join("notes")).unwrap();
    std::fs::write(ws.path().join("notes/a.md"), "one\n").unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes/a.md", "one\n").unwrap();
    // The folder is swapped for a symlink to a copy of itself: status
    // reports the file as changed outside teeka, and does not fail.
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(elsewhere.path().join("notes")).unwrap();
    std::fs::write(elsewhere.path().join("notes/a.md"), "one\n").unwrap();
    std::fs::remove_dir_all(ws.path().join("notes")).unwrap();
    symlink(elsewhere.path().join("notes"), ws.path().join("notes")).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::External);
}
