//! The per-document cache of known line IDs: `view` reads only the patches
//! logged since the cache was written, and the cache can always be rebuilt.

use pijul_core::pristine::Base32;
use teeka_core::pointer::{LineGraph, LineState};
use teeka_store::{Channel, STORE_DIR, Store, StoreView, markdown_heading};

const DOC: &str = "# Notes\nfirst\nsecond\n";

fn view(store: &Store, path: &str) -> StoreView {
    store.view(path, Channel::Main, markdown_heading).unwrap()
}

fn change_file(ws: &std::path::Path, hash: &pijul_core::Hash) -> std::path::PathBuf {
    let s = hash.to_base32();
    ws.join(STORE_DIR)
        .join("changes")
        .join(&s[..2])
        .join(format!("{}.change", &s[2..]))
}

#[test]
fn view_reads_only_patches_logged_since_the_cache() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let other = store.track("b.md", "# B\nbee\n").unwrap();
    let v0 = view(&store, "a.md");
    let second = v0.lines()[2].id.clone();

    // Without the cache, telling tombstones apart would need this patch.
    std::fs::remove_file(change_file(ws.path(), &other)).unwrap();

    store
        .record_external("a.md", "# Notes\nfirst\nsecond, edited\n")
        .unwrap();
    let v1 = view(&store, "a.md");
    assert_eq!(v1.state(&second), LineState::Tombstoned);
    assert_eq!(v1.state(&v0.lines()[1].id), LineState::Alive(1));
}

#[test]
fn a_deleted_or_stale_cache_gives_the_same_view() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes/a.md", DOC).unwrap();
    let v0 = view(&store, "notes/a.md");
    store
        .record_external("notes/a.md", "# Notes\nfirst\nsecond, edited\n")
        .unwrap();
    let ids = |v: &StoreView| {
        v0.lines()
            .iter()
            .map(|l| v.state(&l.id))
            .collect::<Vec<_>>()
    };
    let expected = ids(&view(&store, "notes/a.md"));
    let cache = ws.path().join(STORE_DIR).join("ids");
    // One flat folder, each cache named by its path's hash.
    let file = cache.join(format!("{}.ids", blake3::hash(b"notes/a.md").to_hex()));
    assert!(file.is_file());

    std::fs::remove_dir_all(&cache).unwrap();
    assert_eq!(ids(&view(&store, "notes/a.md")), expected);

    // A cache that claims a log the store does not have is thrown away.
    std::fs::write(&file, "log 1 NOTAHASH\nNOTAHASH 0\n").unwrap();
    assert_eq!(ids(&view(&store, "notes/a.md")), expected);
}

#[test]
fn a_proposal_view_knows_its_own_and_mains_lines() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    let v0 = view(&store, "a.md");
    let p = store.open_proposal("Drop the second line").unwrap();
    store
        .stage_text(p, "a.md", "# Notes\nfirst\nnew\n")
        .unwrap();
    let vp = store
        .view("a.md", Channel::Proposal(p), markdown_heading)
        .unwrap();
    let new = vp.lines()[2].id.clone();
    store.stage_text(p, "a.md", "# Notes\nfirst\n").unwrap();

    let vp = store
        .view("a.md", Channel::Proposal(p), markdown_heading)
        .unwrap();
    assert_eq!(vp.state(&v0.lines()[2].id), LineState::Tombstoned);
    assert_eq!(vp.state(&new), LineState::Tombstoned);
    // main never saw the proposal's line.
    assert_eq!(view(&store, "a.md").state(&new), LineState::Unknown);
}

#[test]
fn a_document_named_like_another_s_cache_folder_can_be_viewed() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", "# A\n").unwrap();
    store.track("a.md.ids/x.md", "# X\n").unwrap();
    store.view("a.md", Channel::Main, markdown_heading).unwrap();
    store
        .view("a.md.ids/x.md", Channel::Main, markdown_heading)
        .unwrap();
}

#[test]
fn caches_from_the_old_layout_never_get_in_the_way() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes.md", DOC).unwrap();
    let expected: Vec<_> = {
        let v = view(&store, "notes.md");
        v.lines().iter().map(|l| v.state(&l.id)).collect()
    };
    let hash = blake3::hash(b"notes.md").to_hex();
    // The old layout named caches by path: a document `<hash>.ids/x.md`
    // left a folder where a hash-named cache would go, and a root
    // document named `<hash>` left a file with a header that matched.
    let old = ws.path().join(STORE_DIR).join("cache");
    std::fs::create_dir_all(old.join(format!("{hash}.ids/x.md.ids"))).unwrap();
    std::fs::remove_dir_all(ws.path().join(STORE_DIR).join("ids")).unwrap();
    let v = view(&store, "notes.md");
    let got: Vec<_> = v.lines().iter().map(|l| v.state(&l.id)).collect();
    assert_eq!(got, expected);

    // A cache with an older header is rebuilt, never read.
    let file = ws
        .path()
        .join(STORE_DIR)
        .join("ids")
        .join(format!("{hash}.ids"));
    let log = std::fs::read_to_string(ws.path().join(STORE_DIR).join("log")).unwrap();
    let last = log.lines().last().unwrap();
    std::fs::write(&file, format!("v2 log 1 {last}\nmove {last} {last}\n")).unwrap();
    let v = view(&store, "notes.md");
    let got: Vec<_> = v.lines().iter().map(|l| v.state(&l.id)).collect();
    assert_eq!(got, expected);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .starts_with("v3 log ")
    );
}

#[test]
fn a_cache_that_cannot_be_written_only_costs_time() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", DOC).unwrap();
    // Something that is not a folder where the caches go.
    let ids = ws.path().join(STORE_DIR).join("ids");
    let _ = std::fs::remove_dir_all(&ids);
    std::fs::write(&ids, "").unwrap();
    view(&store, "a.md");
}
