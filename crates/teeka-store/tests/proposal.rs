//! Proposals: channels forked from `main` where patches wait for approval.

use pijul_core::pristine::Base32;
use teeka_store::{Channel, Error, STORE_DIR, Store};

const DOC: &str = "# Notes\nfirst\nsecond\n";

fn store_with_doc() -> (tempfile::TempDir, Store) {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes.md", DOC).unwrap();
    (ws, store)
}

#[test]
fn staged_text_shows_on_the_proposal_and_not_on_main() {
    let (_ws, mut store) = store_with_doc();
    let p = store.open_proposal("Fix the second line").unwrap();
    let edited = "# Notes\nfirst\nsecond, fixed\n";
    let hash = store.stage_text(p, "notes.md", edited).unwrap().unwrap();

    assert_eq!(
        store
            .render("notes.md", Channel::Proposal(p))
            .unwrap()
            .text(),
        edited
    );
    assert_eq!(store.render("notes.md", Channel::Main).unwrap().text(), DOC);
    // Unchanged lines keep their IDs on the proposal.
    let main = store.render("notes.md", Channel::Main).unwrap();
    let prop = store.render("notes.md", Channel::Proposal(p)).unwrap();
    assert_eq!(main.lines[..2], prop.lines[..2]);
    assert_eq!(prop.lines[2].0.change, hash.to_base32());
    // Staging is not approval: nothing reaches the log.
    assert_eq!(store.log().unwrap().len(), 1);
}

#[test]
fn a_proposal_keeps_its_intent_and_patches_across_reopening() {
    let (ws, mut store) = store_with_doc();
    let p = store.open_proposal("Tighten the notes").unwrap();
    let a = store
        .stage_text(p, "notes.md", "# Notes\nfirst\n")
        .unwrap()
        .unwrap();
    let b = store
        .stage_text(p, "notes.md", "# Notes\nfirst!\n")
        .unwrap()
        .unwrap();
    // Text equal to the proposal's current render stages nothing.
    assert!(
        store
            .stage_text(p, "notes.md", "# Notes\nfirst!\n")
            .unwrap()
            .is_none()
    );
    drop(store);

    let store = Store::open(ws.path()).unwrap();
    let proposal = store.proposal(p).unwrap();
    assert_eq!(proposal.intent, "Tighten the notes");
    assert_eq!(proposal.patches, [a, b]);
    assert_eq!(store.proposals().unwrap(), [p]);
    assert_eq!(
        store
            .render("notes.md", Channel::Proposal(p))
            .unwrap()
            .text(),
        "# Notes\nfirst!\n"
    );
    assert!(
        ws.path()
            .join(STORE_DIR)
            .join("proposals")
            .join(format!("{p}.md"))
            .is_file()
    );
}

#[test]
fn every_patch_carries_its_proposal_and_intent() {
    let (ws, mut store) = store_with_doc();
    let p = store.open_proposal("Say why").unwrap();
    let hash = store
        .stage_text(p, "notes.md", "# Notes\nfirst\n")
        .unwrap()
        .unwrap();
    let changes = pijul_core::changestore::filesystem::FileSystem::from_changes(
        ws.path().join(STORE_DIR).join("changes"),
        1,
    );
    use pijul_core::changestore::ChangeStore;
    let change = changes.get_change(&hash).unwrap();
    assert_eq!(change.hashed.header.message, "Say why");
    let meta: serde_json::Value = serde_json::from_slice(&change.hashed.metadata).unwrap();
    assert_eq!(meta["teeka"]["kind"], "edit");
    assert_eq!(meta["teeka"]["commit"], p.to_string());
}

#[test]
fn a_proposal_needs_an_intent() {
    let (_ws, mut store) = store_with_doc();
    assert!(matches!(store.open_proposal("  \n"), Err(Error::NoIntent)));
    assert!(store.proposals().unwrap().is_empty());
}

#[test]
fn proposals_get_distinct_ids() {
    let (_ws, mut store) = store_with_doc();
    let p = store.open_proposal("one").unwrap();
    let q = store.open_proposal("two").unwrap();
    assert_ne!(p, q);
    store.stage_text(q, "notes.md", "# Notes\n").unwrap();
    assert_eq!(
        store
            .render("notes.md", Channel::Proposal(p))
            .unwrap()
            .text(),
        DOC
    );
}
