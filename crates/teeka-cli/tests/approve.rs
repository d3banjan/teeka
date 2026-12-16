//! `teeka approve` writes the approved files, read-only; `teeka status`
//! shows what waits and what changed outside teeka.

use teeka_cli::workspace::{self, FileState};
use teeka_store::{HashCheck, Store};

fn proposal_with_new_note(ws: &std::path::Path) -> teeka_store::ProposalId {
    let mut store = Store::open(ws).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    store
        .stage_new(p, "projects/demo/notes.md", "# Notes\nfirst\n")
        .unwrap();
    p
}

#[test]
fn approve_writes_the_files_read_only_and_status_is_then_clean() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());

    let status = workspace::status(ws.path()).unwrap();
    assert_eq!(status.proposals.len(), 1);
    assert_eq!(status.proposals[0].0, p);
    assert_eq!(status.proposals[0].1, "Import demo@1234567");
    assert!(status.files.is_empty());

    assert_eq!(
        workspace::approve(ws.path(), p).unwrap(),
        ["projects/demo/notes.md"]
    );
    let file = ws.path().join("projects/demo/notes.md");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes\nfirst\n");
    assert!(std::fs::metadata(&file).unwrap().permissions().readonly());
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(
        store.check("projects/demo/notes.md").unwrap(),
        HashCheck::Clean
    );
    let status = workspace::status(ws.path()).unwrap();
    assert!(status.proposals.is_empty() && status.files.is_empty());
}

#[test]
fn status_shows_a_file_changed_outside_teeka() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    workspace::approve(ws.path(), p).unwrap();
    let file = ws.path().join("projects/demo/notes.md");
    let mut perms = std::fs::metadata(&file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&file, perms).unwrap();
    std::fs::write(&file, "edited by hand\n").unwrap();

    let status = workspace::status(ws.path()).unwrap();
    assert_eq!(
        status.files,
        [("projects/demo/notes.md".to_string(), FileState::External)]
    );
}

#[test]
fn approve_refuses_to_overwrite_a_file_teeka_does_not_know() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    let file = ws.path().join("projects/demo/notes.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "someone else's\n").unwrap();

    let err = workspace::approve(ws.path(), p).unwrap_err();
    assert!(err.message.contains("projects/demo/notes.md"), "{err}");
    // Nothing was approved, and the file is as it was.
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.proposals().unwrap(), [p]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "someone else's\n");
}

#[cfg(unix)]
#[test]
fn approve_refuses_to_write_through_a_symlink() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    std::os::unix::fs::symlink(outside.path(), ws.path().join("projects")).unwrap();

    let err = workspace::approve(ws.path(), p).unwrap_err();
    assert!(err.message.contains("symlink"), "{err}");
    // Nothing was approved, and nothing was written outside the workspace.
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.proposals().unwrap(), [p]);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn a_failed_write_approves_nothing() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    store.stage_new(p, "projects/demo/a.md", "first\n").unwrap();
    store
        .stage_new(p, "projects/demo/b.md", "second\n")
        .unwrap();
    drop(store);
    // Something in the way of writing b.md, which the checks before
    // approving can't see.
    std::fs::create_dir_all(ws.path().join("projects/demo/.teeka-new.b.md/x")).unwrap();

    assert!(workspace::approve(ws.path(), p).is_err());
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.proposals().unwrap(), [p]);
    assert!(store.tracked().unwrap().is_empty());
    assert!(!ws.path().join("projects/demo/a.md").exists());
    assert!(!ws.path().join("projects/demo/.teeka-new.a.md").exists());
}

#[cfg(unix)]
#[test]
fn approve_never_writes_through_a_file_left_at_its_temp_path() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("victim.md");
    std::fs::write(&target, "keep me\n").unwrap();
    let p = proposal_with_new_note(ws.path());
    let dir = ws.path().join("projects/demo");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&target, dir.join(".teeka-new.notes.md")).unwrap();

    assert!(workspace::approve(ws.path(), p).is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep me\n");
    // What was there is left alone, and nothing was approved.
    assert!(
        std::fs::symlink_metadata(dir.join(".teeka-new.notes.md"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.proposals().unwrap(), [p]);
}

#[test]
fn a_document_named_like_an_old_temp_file_is_approved_too() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    store.stage_new(p, "notes/foo.md", "foo\n").unwrap();
    store
        .stage_new(p, "notes/.foo.md.teeka-new", "dot\n")
        .unwrap();
    drop(store);

    workspace::approve(ws.path(), p).unwrap();
    let read = |p: &str| std::fs::read_to_string(ws.path().join(p)).unwrap();
    assert_eq!(read("notes/foo.md"), "foo\n");
    assert_eq!(read("notes/.foo.md.teeka-new"), "dot\n");
}

#[test]
fn write_finishes_approved_files_that_are_not_on_disk() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    store.stage_new(p, "notes/a.md", "a\n").unwrap();
    store.stage_new(p, "notes/b.md", "b\n").unwrap();
    drop(store);
    workspace::approve(ws.path(), p).unwrap();
    // As if approve had stopped after writing a.md.
    std::fs::remove_file(ws.path().join("notes/b.md")).unwrap();
    // And a file changed by hand, which write must leave alone.
    let a = ws.path().join("notes/a.md");
    let mut perms = std::fs::metadata(&a).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&a, perms).unwrap();
    std::fs::write(&a, "by hand\n").unwrap();

    assert_eq!(workspace::write(ws.path()).unwrap(), ["notes/b.md"]);
    let b = ws.path().join("notes/b.md");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "b\n");
    assert!(std::fs::metadata(&b).unwrap().permissions().readonly());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "by hand\n");
    assert_eq!(
        workspace::status(ws.path()).unwrap().files,
        [("notes/a.md".to_string(), FileState::External)]
    );
    // Nothing left to write.
    assert!(workspace::write(ws.path()).unwrap().is_empty());
}

#[test]
fn a_file_in_the_way_of_a_temp_file_is_named_and_kept() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    let dir = ws.path().join("projects/demo");
    std::fs::create_dir_all(&dir).unwrap();
    // Left by a killed approve, or put there by someone: not teeka's to
    // delete.
    let tmp = dir.join(".teeka-new.notes.md");
    std::fs::write(&tmp, "half written").unwrap();

    let err = workspace::approve(ws.path(), p).unwrap_err();
    assert!(
        err.message.contains(".teeka-new.notes.md") && err.message.contains("remove"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&tmp).unwrap(), "half written");
    assert_eq!(Store::open(ws.path()).unwrap().proposals().unwrap(), [p]);

    // Once it is removed, approve goes through.
    std::fs::remove_file(&tmp).unwrap();
    workspace::approve(ws.path(), p).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("notes.md")).unwrap(),
        "# Notes\nfirst\n"
    );
}

#[test]
fn write_finishes_new_files_an_approve_never_wrote() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    // As if approve had stopped right after approving.
    Store::open(ws.path()).unwrap().approve(p).unwrap();
    assert_eq!(
        workspace::status(ws.path()).unwrap().files,
        [("projects/demo/notes.md".to_string(), FileState::Missing)]
    );
    assert_eq!(
        workspace::write(ws.path()).unwrap(),
        ["projects/demo/notes.md"]
    );
    assert!(workspace::status(ws.path()).unwrap().files.is_empty());
}

#[test]
fn write_records_files_an_approve_wrote_but_never_recorded() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    // As if approve had moved the file into place and stopped before
    // recording its hash.
    Store::open(ws.path()).unwrap().approve(p).unwrap();
    let file = ws.path().join("projects/demo/notes.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "# Notes\nfirst\n").unwrap();

    assert_eq!(
        workspace::write(ws.path()).unwrap(),
        ["projects/demo/notes.md"]
    );
    assert!(workspace::status(ws.path()).unwrap().files.is_empty());
    assert!(std::fs::metadata(&file).unwrap().permissions().readonly());
}

#[test]
fn every_file_in_the_way_is_named_at_once() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    for name in ["a", "b", "c"] {
        store
            .stage_new(p, &format!("projects/demo/{name}.md"), "x\n")
            .unwrap();
    }
    drop(store);
    let dir = ws.path().join("projects/demo");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["a", "b", "c"] {
        std::fs::write(dir.join(format!(".teeka-new.{name}.md")), "left").unwrap();
    }
    let err = workspace::approve(ws.path(), p).unwrap_err();
    for name in ["a", "b", "c"] {
        assert!(
            err.message.contains(&format!(".teeka-new.{name}.md")),
            "{err}"
        );
    }
    assert_eq!(Store::open(ws.path()).unwrap().proposals().unwrap(), [p]);
}

#[test]
fn a_note_with_a_long_name_is_approved() {
    let ws = tempfile::tempdir().unwrap();
    // Too long to take the `.teeka-new.` prefix.
    let name = format!("projects/demo/{}.md", "n".repeat(250));
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    store.stage_new(p, &name, "long\n").unwrap();
    drop(store);
    workspace::approve(ws.path(), p).unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.path().join(&name)).unwrap(),
        "long\n"
    );
}

#[test]
fn write_keeps_going_past_a_file_it_cannot_write() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    let p = store.open_proposal("Import demo@1234567").unwrap();
    store.stage_new(p, "projects/demo/a.md", "a\n").unwrap();
    store.stage_new(p, "projects/demo/b.md", "b\n").unwrap();
    // As if approve had stopped right after approving.
    store.approve(p).unwrap();
    drop(store);
    // Something that is not a file sits where a.md goes.
    std::fs::create_dir_all(ws.path().join("projects/demo/a.md")).unwrap();

    let err = workspace::write(ws.path()).unwrap_err();
    assert!(err.message.contains("projects/demo/a.md"), "{err}");
    assert_eq!(
        std::fs::read_to_string(ws.path().join("projects/demo/b.md")).unwrap(),
        "b\n"
    );
}

#[test]
fn deny_closes_a_proposal_and_frees_its_paths() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    workspace::deny(ws.path(), p).unwrap();
    let status = workspace::status(ws.path()).unwrap();
    assert!(status.proposals.is_empty() && status.files.is_empty());
    assert!(!ws.path().join("projects/demo/notes.md").exists());
    // The path is free for another proposal.
    let q = proposal_with_new_note(ws.path());
    workspace::approve(ws.path(), q).unwrap();
}

#[test]
fn a_failed_approve_leaves_no_folders_it_made() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("a.md"), "one\n").unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", "one\n").unwrap();
    let first = store.open_proposal("Edit a").unwrap();
    store.stage_text(first, "a.md", "one, edited\n").unwrap();
    let second = store.open_proposal("Edit a and add a note").unwrap();
    store
        .stage_text(second, "a.md", "one, also edited\n")
        .unwrap();
    store.stage_new(second, "new/deep/b.md", "b\n").unwrap();
    drop(store);
    workspace::approve(ws.path(), first).unwrap();

    // The second proposal is behind the first on a.md: refused after its
    // files were staged, and the folders made for them go too.
    assert!(workspace::approve(ws.path(), second).is_err());
    assert!(!ws.path().join("new").exists());
}

/// Make `dir` read-only; `false` if that stops nothing (running as root).
#[cfg(unix)]
fn read_only_dir(dir: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let probe = dir.join(".probe");
    if std::fs::write(&probe, "").is_ok() {
        let _ = std::fs::remove_file(probe);
        return false;
    }
    true
}

#[cfg(unix)]
#[test]
fn an_approve_that_cannot_close_its_proposal_still_stands() {
    use std::os::unix::fs::PermissionsExt;
    let ws = tempfile::tempdir().unwrap();
    let p = proposal_with_new_note(ws.path());
    let proposals = ws.path().join(".teeka/proposals");
    if !read_only_dir(&proposals) {
        eprintln!("skipped: permissions do not apply to this user");
        return;
    }
    // Logged, then the proposal file cannot be removed.
    let err = workspace::approve(ws.path(), p).unwrap_err();
    std::fs::set_permissions(&proposals, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(err.message.contains("is approved"), "{err}");
    assert!(err.message.contains("teeka write"), "{err}");

    // The next run closes it and writes its files.
    assert_eq!(
        workspace::write(ws.path()).unwrap(),
        ["projects/demo/notes.md"]
    );
    let status = workspace::status(ws.path()).unwrap();
    assert!(status.proposals.is_empty() && status.files.is_empty());
}

#[test]
fn a_failed_approve_leaves_no_folder_someone_else_made() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("a.md"), "one\n").unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("a.md", "one\n").unwrap();
    let first = store.open_proposal("Edit a").unwrap();
    store.stage_text(first, "a.md", "one, edited\n").unwrap();
    let second = store.open_proposal("Edit a and add a note").unwrap();
    store
        .stage_text(second, "a.md", "one, also edited\n")
        .unwrap();
    store.stage_new(second, "kept/b.md", "b\n").unwrap();
    drop(store);
    workspace::approve(ws.path(), first).unwrap();
    // An empty folder that was there before approve is not approve's.
    std::fs::create_dir(ws.path().join("kept")).unwrap();
    assert!(workspace::approve(ws.path(), second).is_err());
    assert!(ws.path().join("kept").is_dir());
}
