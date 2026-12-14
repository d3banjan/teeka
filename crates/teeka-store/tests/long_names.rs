//! File names up to the usual 255-byte limit: the store's temp files must
//! not push them over it.

use teeka_store::{HashCheck, Store};

#[test]
fn a_file_with_a_name_near_the_limit_can_be_tracked_and_baked() {
    let ws = tempfile::tempdir().unwrap();
    let name = format!("{}.md", "n".repeat(250));
    let mut store = Store::open(ws.path()).unwrap();
    store.track(&name, "long\n").unwrap();
    std::fs::write(ws.path().join(&name), "long\n").unwrap();
    store.baked(&name).unwrap();
    assert_eq!(store.check(&name).unwrap(), HashCheck::Clean);
}
