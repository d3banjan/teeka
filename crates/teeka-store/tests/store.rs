//! Store behaviour on temporary workspaces with synthetic text.

use teeka_store::{STORE_DIR, Store};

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
