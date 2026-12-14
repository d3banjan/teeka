//! The store stays inside the workspace: it never follows a symlink out of
//! `.teeka/`.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use teeka_store::{Error, STORE_DIR, Store};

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
