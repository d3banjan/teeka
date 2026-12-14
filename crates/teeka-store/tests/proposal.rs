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

#[test]
fn approving_moves_the_patches_onto_main_and_the_log() {
    let (ws, mut store) = store_with_doc();
    let p = store.open_proposal("Fix the second line").unwrap();
    let edited = "# Notes\nfirst\nsecond, fixed\n";
    let a = store.stage_text(p, "notes.md", edited).unwrap().unwrap();
    let staged = store.render("notes.md", Channel::Proposal(p)).unwrap();

    assert_eq!(store.approve(p).unwrap(), [a]);
    // Same text and the same line IDs as on the proposal.
    assert_eq!(store.render("notes.md", Channel::Main).unwrap(), staged);
    assert_eq!(store.log().unwrap().last(), Some(&a));
    // The proposal is closed.
    assert!(store.proposals().unwrap().is_empty());
    assert!(matches!(store.proposal(p), Err(Error::NoProposal(_))));
    assert!(matches!(
        store.render("notes.md", Channel::Proposal(p)),
        Err(Error::NoProposal(_))
    ));
    drop(store);
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.render("notes.md", Channel::Main).unwrap(), staged);
}

#[test]
fn approving_after_main_moved_needs_a_merge() {
    let (_ws, mut store) = store_with_doc();
    let p = store.open_proposal("Fix the second line").unwrap();
    store
        .stage_text(p, "notes.md", "# Notes\nfirst\nsecond, fixed\n")
        .unwrap();
    store
        .record_external("notes.md", "# Notes\nfirst, edited outside\nsecond\n")
        .unwrap();
    let main = store.render("notes.md", Channel::Main).unwrap();

    assert!(matches!(store.approve(p), Err(Error::NeedsMerge(_))));
    // Nothing changed: main as it was, the proposal still open.
    assert_eq!(store.render("notes.md", Channel::Main).unwrap(), main);
    assert_eq!(store.proposals().unwrap(), [p]);
}

#[test]
fn denying_drops_the_proposal_and_leaves_main_alone() {
    let (ws, mut store) = store_with_doc();
    let p = store.open_proposal("Not wanted").unwrap();
    let hash = store
        .stage_text(p, "notes.md", "# Notes\n")
        .unwrap()
        .unwrap();
    store.deny(p).unwrap();

    assert_eq!(store.render("notes.md", Channel::Main).unwrap().text(), DOC);
    assert!(store.proposals().unwrap().is_empty());
    assert_eq!(store.log().unwrap().len(), 1);
    assert!(matches!(store.deny(p), Err(Error::NoProposal(_))));
    // The change file stays, for pruning later.
    let s = hash.to_base32();
    let file = ws
        .path()
        .join(STORE_DIR)
        .join("changes")
        .join(&s[..2])
        .join(format!("{}.change", &s[2..]));
    assert!(file.is_file(), "{}", file.display());
}

#[test]
fn a_proposal_left_behind_after_its_patches_were_logged_is_closed_on_open() {
    let (ws, mut store) = store_with_doc();
    let p = store.open_proposal("Fix the second line").unwrap();
    store
        .stage_text(p, "notes.md", "# Notes\nfirst\nsecond, fixed\n")
        .unwrap();
    let file = ws
        .path()
        .join(STORE_DIR)
        .join("proposals")
        .join(format!("{p}.md"));
    let saved = std::fs::read(&file).unwrap();
    store.approve(p).unwrap();
    drop(store);
    // As if approve stopped after logging, before closing the proposal.
    std::fs::write(&file, saved).unwrap();

    let store = Store::open(ws.path()).unwrap();
    assert!(store.proposals().unwrap().is_empty());
    assert_eq!(
        store.render("notes.md", Channel::Main).unwrap().text(),
        "# Notes\nfirst\nsecond, fixed\n"
    );
}

#[test]
fn a_proposal_on_another_document_is_approved_after_main_moved() {
    let (_ws, mut store) = store_with_doc();
    store.track("b.md", "# B\nbee\n").unwrap();
    let p1 = store.open_proposal("Fix notes").unwrap();
    store
        .stage_text(p1, "notes.md", "# Notes\nfirst\nsecond, fixed\n")
        .unwrap();
    let p2 = store.open_proposal("Typo in b").unwrap();
    let b2 = store
        .stage_text(p2, "b.md", "# B\nbees\n")
        .unwrap()
        .unwrap();
    store.approve(p1).unwrap();

    // Nothing approved since p2's base touched b.md.
    assert_eq!(store.approve(p2).unwrap(), [b2]);
    assert_eq!(
        store.render("b.md", Channel::Main).unwrap().text(),
        "# B\nbees\n"
    );
    assert_eq!(
        store.render("notes.md", Channel::Main).unwrap().text(),
        "# Notes\nfirst\nsecond, fixed\n"
    );
    assert_eq!(store.log().unwrap().last(), Some(&b2));
}

#[test]
fn a_proposal_whose_document_changed_since_its_base_needs_a_merge() {
    let (_ws, mut store) = store_with_doc();
    store.track("b.md", "# B\nbee\n").unwrap();
    let p1 = store.open_proposal("Fix notes").unwrap();
    store
        .stage_text(p1, "notes.md", "# Notes\nfirst\n")
        .unwrap();
    let p2 = store.open_proposal("Notes and b").unwrap();
    store.stage_text(p2, "b.md", "# B\nbees\n").unwrap();
    store
        .stage_text(p2, "notes.md", "# Notes\nsecond\n")
        .unwrap();
    store.approve(p1).unwrap();

    // p2 also edits notes.md, which p1 changed after p2 was opened.
    assert!(matches!(store.approve(p2), Err(Error::NeedsMerge(_))));
    assert_eq!(
        store.render("b.md", Channel::Main).unwrap().text(),
        "# B\nbee\n"
    );
}
