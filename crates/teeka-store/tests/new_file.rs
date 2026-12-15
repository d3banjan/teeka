//! New files on a proposal: an import adds notes for approval, like any
//! other change.

use teeka_store::{Channel, Error, HashCheck, STORE_DIR, Store};

const NOTE: &str = "# Trap methodology\nCheck the baseline first.\n";

#[test]
fn a_new_file_shows_on_its_proposal_and_reaches_main_on_approve() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("README.md", "# Workspace\n").unwrap();
    let p = store
        .open_proposal("Import research-notes@3f1c2ab")
        .unwrap();
    let hash = store
        .stage_new(p, "projects/research-notes/memory/trap.md", NOTE)
        .unwrap();

    let path = "projects/research-notes/memory/trap.md";
    assert_eq!(
        store.render(path, Channel::Proposal(p)).unwrap().text(),
        NOTE
    );
    assert!(matches!(
        store.render(path, Channel::Main),
        Err(Error::NotTracked(_))
    ));
    assert_eq!(store.proposal(p).unwrap().patches, [hash]);

    assert_eq!(store.approve(p).unwrap(), [hash]);
    assert_eq!(store.render(path, Channel::Main).unwrap().text(), NOTE);
    assert_eq!(store.log().unwrap().len(), 2);
}

#[test]
fn a_tracked_path_cannot_be_added_again() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", "a\n").unwrap();
    let p = store.open_proposal("Add").unwrap();
    assert!(matches!(
        store.stage_new(p, "a.md", "b\n"),
        Err(Error::AlreadyTracked(_))
    ));
    store.stage_new(p, "b.md", "b\n").unwrap();
    assert!(matches!(
        store.stage_new(p, "b.md", "c\n"),
        Err(Error::AlreadyTracked(_))
    ));
}

#[test]
fn a_denied_new_file_is_gone_and_can_be_added_again() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Add").unwrap();
    store.stage_new(p, "notes/a.md", NOTE).unwrap();
    store.deny(p).unwrap();
    assert!(matches!(
        store.render("notes/a.md", Channel::Main),
        Err(Error::NotTracked(_))
    ));
    let q = store.open_proposal("Add again").unwrap();
    store.stage_new(q, "notes/a.md", "other\n").unwrap();
    assert_eq!(
        store
            .render("notes/a.md", Channel::Proposal(q))
            .unwrap()
            .text(),
        "other\n"
    );
}

#[test]
fn a_new_file_on_an_open_proposal_survives_a_rebuild() {
    let ws = tempfile::tempdir().unwrap();
    let p = {
        let mut store = Store::open(ws.path()).unwrap();
        let p = store.open_proposal("Add").unwrap();
        store.stage_new(p, "notes/a.md", NOTE).unwrap();
        p
    };
    std::fs::remove_dir_all(ws.path().join(STORE_DIR).join("pristine")).unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    assert_eq!(
        store
            .render("notes/a.md", Channel::Proposal(p))
            .unwrap()
            .text(),
        NOTE
    );
    store.approve(p).unwrap();
    assert_eq!(
        store.render("notes/a.md", Channel::Main).unwrap().text(),
        NOTE
    );
}

#[test]
fn the_store_lists_tracked_files_and_the_files_a_proposal_changes() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", "a\n").unwrap();
    store.track("notes/b.md", "b\n").unwrap();
    let p = store.open_proposal("Edit and add").unwrap();
    store.stage_text(p, "notes/b.md", "b, edited\n").unwrap();
    store.stage_new(p, "notes/c.md", "c\n").unwrap();

    assert_eq!(store.tracked().unwrap(), ["a.md", "notes/b.md"]);
    assert_eq!(
        store.changed_paths(p).unwrap(),
        ["notes/b.md", "notes/c.md"]
    );
    store.approve(p).unwrap();
    assert_eq!(
        store.tracked().unwrap(),
        ["a.md", "notes/b.md", "notes/c.md"]
    );
}

#[test]
fn a_rebuild_with_an_open_proposal_keeps_files_approved_after_its_base() {
    let ws = tempfile::tempdir().unwrap();
    let p2 = {
        let mut store = Store::open(ws.path()).unwrap();
        let p1 = store.open_proposal("Add a").unwrap();
        store.stage_new(p1, "a.md", "a\n").unwrap();
        store.approve(p1).unwrap();
        let p2 = store.open_proposal("Add c, left open").unwrap();
        store.stage_new(p2, "c.md", "c\n").unwrap();
        let p3 = store.open_proposal("Add b").unwrap();
        store.stage_new(p3, "b.md", "b\n").unwrap();
        store.approve(p3).unwrap();
        p2
    };
    std::fs::remove_dir_all(ws.path().join(STORE_DIR).join("pristine")).unwrap();
    let store = Store::open(ws.path()).unwrap();
    for (path, text) in [("a.md", "a\n"), ("b.md", "b\n")] {
        assert_eq!(store.render(path, Channel::Main).unwrap().text(), text);
    }
    assert_eq!(
        store.render("c.md", Channel::Proposal(p2)).unwrap().text(),
        "c\n"
    );
    assert!(matches!(
        store.render("c.md", Channel::Main),
        Err(Error::NotTracked(_))
    ));
}

#[test]
fn a_new_file_approved_but_not_yet_written_is_missing() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Add").unwrap();
    store.stage_new(p, "notes/a.md", NOTE).unwrap();
    store.approve(p).unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::Missing);
    // A file put there by someone else, before teeka wrote it, is not
    // teeka's.
    std::fs::create_dir_all(ws.path().join("notes")).unwrap();
    std::fs::write(ws.path().join("notes/a.md"), "someone else's\n").unwrap();
    assert_eq!(store.check("notes/a.md").unwrap(), HashCheck::External);
}

#[test]
fn a_path_another_open_proposal_adds_is_refused_with_its_own_error() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p1 = store.open_proposal("First").unwrap();
    store.stage_new(p1, "a.md", "one\n").unwrap();
    let p2 = store.open_proposal("Second").unwrap();
    assert!(matches!(
        store.stage_new(p2, "a.md", "two\n"),
        Err(Error::AddedOnAnotherProposal(_))
    ));
}

#[test]
fn two_proposals_adding_files_in_one_directory_both_approve() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("projects/README.md", "# Projects\n").unwrap();
    let a = store.open_proposal("Import a").unwrap();
    store.stage_new(a, "projects/a.md", "a\n").unwrap();
    let b = store.open_proposal("Import b").unwrap();
    store.stage_new(b, "projects/b/b.md", "b\n").unwrap();
    store.approve(a).unwrap();
    store.approve(b).unwrap();
    drop(store);
    std::fs::remove_dir_all(ws.path().join(STORE_DIR).join("pristine")).unwrap();
    let store = Store::open(ws.path()).unwrap();
    for (path, text) in [("projects/a.md", "a\n"), ("projects/b/b.md", "b\n")] {
        assert_eq!(store.render(path, Channel::Main).unwrap().text(), text);
    }
}

#[test]
fn a_directory_another_open_proposal_creates_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("README.md", "# Workspace\n").unwrap();
    let a = store.open_proposal("Import a").unwrap();
    store.stage_new(a, "projects/a/a.md", "a\n").unwrap();
    let b = store.open_proposal("Import b").unwrap();
    assert!(matches!(
        store.stage_new(b, "projects/b/b.md", "b\n"),
        Err(Error::AddedOnAnotherProposal(d)) if d == "projects"
    ));
    // Once the first is approved, the directory is on main.
    store.approve(a).unwrap();
    store.stage_new(b, "projects/b/b.md", "b\n").unwrap();
    store.approve(b).unwrap();
}

#[test]
fn a_second_import_into_an_empty_workspace_waits_for_the_first() {
    // Both would create the workspace root, and the second could then
    // never be approved (it needs a merge with the first's root), so it
    // is refused up front.
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let a = store.open_proposal("Import a").unwrap();
    store.stage_new(a, "a/x.md", "a\n").unwrap();
    let b = store.open_proposal("Import b").unwrap();
    assert!(matches!(
        store.stage_new(b, "b/y.md", "b\n"),
        Err(Error::AddedOnAnotherProposal(d)) if d == "the workspace root"
    ));
    // A proposal opened once the first is approved starts from a root
    // that exists, as a second `teeka import apply` would.
    store.deny(b).unwrap();
    store.approve(a).unwrap();
    let c = store.open_proposal("Import b").unwrap();
    store.stage_new(c, "b/y.md", "b\n").unwrap();
    store.approve(c).unwrap();
}

#[test]
fn nothing_can_be_added_under_a_tracked_file() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a", "a\n").unwrap();
    let p = store.open_proposal("x").unwrap();
    assert!(matches!(
        store.stage_new(p, "a/b.md", "b\n"),
        Err(Error::UnderAFile(f)) if f == "a"
    ));
    assert_eq!(store.render("a", Channel::Main).unwrap().text(), "a\n");
}

#[test]
fn a_file_cannot_be_added_over_a_folder() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("d/x.md", "x\n").unwrap();
    let p = store.open_proposal("x").unwrap();
    assert!(matches!(
        store.stage_new(p, "d", "d\n"),
        Err(Error::AFolder(d)) if d == "d"
    ));
}

#[test]
fn an_empty_new_file_is_among_the_changed_paths() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("README.md", "# Workspace\n").unwrap();
    let p = store.open_proposal("Add").unwrap();
    store.stage_new(p, "empty.md", "").unwrap();
    store.stage_new(p, "full.md", "x\n").unwrap();
    assert_eq!(store.changed_paths(p).unwrap(), ["empty.md", "full.md"]);
}

#[test]
fn new_files_staged_together_are_added_all_or_none() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("taken.md", "x\n").unwrap();
    let p = store.open_proposal("Import").unwrap();
    assert!(matches!(
        store.stage_new_files(p, &[("a.md", "a\n"), ("taken.md", "b\n")]),
        Err(Error::AlreadyTracked(_))
    ));
    assert!(store.proposal(p).unwrap().patches.is_empty());
    assert!(store.render("a.md", Channel::Proposal(p)).is_err());
    // Nothing of it survives a reopen either.
    drop(store);
    let mut store = Store::open(ws.path()).unwrap();
    assert!(store.proposal(p).unwrap().patches.is_empty());

    let hashes = store
        .stage_new_files(p, &[("a.md", "a\n"), ("b/c.md", "c\n")])
        .unwrap();
    assert_eq!(store.proposal(p).unwrap().patches, hashes);
    assert_eq!(
        store.render("b/c.md", Channel::Proposal(p)).unwrap().text(),
        "c\n"
    );
}

#[test]
fn new_files_and_edits_staged_together_are_kept_all_or_none() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("old.md", "old\n").unwrap();
    let p = store.open_proposal("Refresh").unwrap();
    // An edit to a file nobody tracks fails the whole call, adds included.
    assert!(matches!(
        store.stage_files(p, &[("a.md", "a\n")], &[("ghost.md", "g\n")]),
        Err(Error::NotTracked(_))
    ));
    drop(store);
    let mut store = Store::open(ws.path()).unwrap();
    assert!(store.proposal(p).unwrap().patches.is_empty());
    assert!(store.render("a.md", Channel::Proposal(p)).is_err());

    let hashes = store
        .stage_files(p, &[("a.md", "a\n")], &[("old.md", "new\n")])
        .unwrap();
    assert_eq!(hashes.len(), 2);
    assert_eq!(store.proposal(p).unwrap().patches, hashes);
    assert_eq!(
        store.render("old.md", Channel::Proposal(p)).unwrap().text(),
        "new\n"
    );
    store.approve(p).unwrap();
    assert_eq!(
        store.render("old.md", Channel::Main).unwrap().text(),
        "new\n"
    );
    assert_eq!(store.render("a.md", Channel::Main).unwrap().text(), "a\n");
}

#[test]
fn an_unchanged_edit_staged_with_new_files_is_left_out() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("old.md", "old\n").unwrap();
    let p = store.open_proposal("Refresh").unwrap();
    let hashes = store
        .stage_files(p, &[("a.md", "a\n")], &[("old.md", "old\n")])
        .unwrap();
    assert_eq!(hashes.len(), 1);
    assert_eq!(store.changed_paths(p).unwrap(), ["a.md"]);
}

#[test]
fn new_files_can_be_checked_before_a_proposal_is_opened() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("old.md", "old\n").unwrap();
    let p = store.open_proposal("First").unwrap();
    store.stage_new(p, "markers/a.jsonl", "{}\n").unwrap();

    store.check_new_files(&["notes/b.md"]).unwrap();
    assert!(matches!(
        store.check_new_files(&["old.md"]),
        Err(Error::AlreadyTracked(_))
    ));
    assert!(matches!(
        store.check_new_files(&["markers/a.jsonl"]),
        Err(Error::AddedOnAnotherProposal(_))
    ));
    // Only the open proposal makes markers/, so nothing else may go in it.
    assert!(matches!(
        store.check_new_files(&["markers/b.jsonl"]),
        Err(Error::AddedOnAnotherProposal(_))
    ));
    assert!(matches!(
        store.check_new_files(&["old.md/x.md"]),
        Err(Error::UnderAFile(_))
    ));
    assert_eq!(store.proposals().unwrap(), [p]);
}
