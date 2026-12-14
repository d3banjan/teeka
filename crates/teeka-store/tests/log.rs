//! The approved log: patch hashes in the order they were applied to `main`.

use pijul_core::pristine::Base32;
use teeka_store::{STORE_DIR, Store};

#[test]
fn approved_patches_are_logged_in_apply_order() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let a = store.track("a.md", "# A\none\n").unwrap();
    let b = store.track("b.md", "# B\ntwo\n").unwrap();
    let a2 = store
        .record_external("a.md", "# A\none, edited\n")
        .unwrap()
        .unwrap();
    // An unchanged text records nothing, so it logs nothing.
    assert!(
        store
            .record_external("b.md", "# B\ntwo\n")
            .unwrap()
            .is_none()
    );

    assert_eq!(store.log().unwrap(), [a, b, a2]);
    let on_disk = std::fs::read_to_string(ws.path().join(STORE_DIR).join("log")).unwrap();
    let expected: String = [a, b, a2].iter().map(|h| h.to_base32() + "\n").collect();
    assert_eq!(on_disk, expected);

    drop(store);
    assert_eq!(Store::open(ws.path()).unwrap().log().unwrap(), [a, b, a2]);
}

#[test]
fn a_fresh_store_has_an_empty_log() {
    let ws = tempfile::tempdir().unwrap();
    assert!(Store::open(ws.path()).unwrap().log().unwrap().is_empty());
}

#[test]
fn a_torn_last_line_is_ignored_and_the_store_still_opens() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let a = store.track("a.md", "# A\none\n").unwrap();
    let b = store
        .record_external("a.md", "# A\ntwo\n")
        .unwrap()
        .unwrap();
    drop(store);
    // An append cut short after the pristine committed: half of b's line.
    let log = ws.path().join(STORE_DIR).join("log");
    let torn = format!("{}\n{}", a.to_base32(), &b.to_base32()[..20]);
    std::fs::write(&log, torn).unwrap();

    let mut store = Store::open(ws.path()).unwrap();
    assert_eq!(store.log().unwrap(), [a]);
    let c = store
        .record_external("a.md", "# A\nthree\n")
        .unwrap()
        .unwrap();
    assert_eq!(store.log().unwrap(), [a, c]);
}
