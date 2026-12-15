//! A `Root` acts relative to one open folder and never through a symlink.

#![cfg(unix)]

use std::os::unix::fs::symlink;
use teeka_store::handle::{Root, not_a_file_in, symlink_in};

#[test]
fn a_folder_swapped_for_a_symlink_after_a_check_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join("notes")).unwrap();
    let root = Root::open(ws.path()).unwrap();
    // Checked: a plain folder, nothing in it yet.
    assert!(root.metadata("notes/a.md").unwrap().is_none());
    // Swapped before the write.
    std::fs::rename(ws.path().join("notes"), ws.path().join("old")).unwrap();
    symlink(outside.path(), ws.path().join("notes")).unwrap();
    let err = root.create_new("notes/a.md", b"x\n", true).unwrap_err();
    assert!(symlink_in(&err).is_some(), "{err}");
    let err = root.write("notes/a.md", b"x\n").unwrap_err();
    assert!(symlink_in(&err).is_some(), "{err}");
    assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
}

#[test]
fn reads_never_follow_a_symlink() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.md"), "s\n").unwrap();
    symlink(outside.path(), ws.path().join("dir")).unwrap();
    symlink(outside.path().join("secret.md"), ws.path().join("file.md")).unwrap();
    let root = Root::open(ws.path()).unwrap();
    for rel in ["dir/secret.md", "file.md"] {
        let err = root.read(rel).unwrap_err();
        assert!(symlink_in(&err).is_some(), "{rel}: {err}");
    }
    assert!(root.read("missing/x.md").unwrap().is_none());
}

#[test]
fn a_symlinked_root_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let link = ws.path().join("link");
    std::fs::create_dir(ws.path().join("real")).unwrap();
    symlink(ws.path().join("real"), &link).unwrap();
    assert!(symlink_in(&Root::open(&link).unwrap_err()).is_some());
}

#[test]
fn files_are_created_replaced_moved_and_removed_in_place() {
    let ws = tempfile::tempdir().unwrap();
    let root = Root::open(ws.path()).unwrap();
    root.create_new("a/b/new.md", b"one\n", true).unwrap();
    assert!(
        std::fs::metadata(ws.path().join("a/b/new.md"))
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(root.create_new("a/b/new.md", b"again\n", false).is_err());
    root.write("a/log", b"1\n").unwrap();
    root.write("a/log", b"2\n").unwrap();
    assert_eq!(root.read("a/log").unwrap().unwrap(), b"2\n");
    root.create_new("a/b/.tmp", b"two\n", true).unwrap();
    root.rename("a/b/.tmp", "a/b/new.md").unwrap();
    assert_eq!(root.read_to_string("a/b/new.md").unwrap().unwrap(), "two\n");
    assert_eq!(root.names("a/b").unwrap(), ["new.md"]);
    root.remove_file("a/b/new.md").unwrap();
    assert!(root.read("a/b/new.md").unwrap().is_none());
    assert!(root.names("nowhere").unwrap().is_empty());
}

#[test]
fn only_plain_relative_paths_are_taken() {
    let ws = tempfile::tempdir().unwrap();
    let root = Root::open(ws.path()).unwrap();
    for rel in [
        "", "../x", "a/../x", "a//x", "./x", "/x", "a\\..\\x", "a\\x",
    ] {
        let e = root.read(rel).unwrap_err();
        // A bad path is not mistaken for a file of the wrong kind.
        assert!(not_a_file_in(&e).is_none(), "{rel:?}");
    }
}

#[test]
fn a_root_is_made_when_missing_but_never_through_a_symlink() {
    let ws = tempfile::tempdir().unwrap();
    let root = Root::create(&ws.path().join("new/ws")).unwrap();
    root.create_new("a.md", b"one\n", false).unwrap();
    assert!(ws.path().join("new/ws/a.md").is_file());

    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), ws.path().join("link")).unwrap();
    assert!(symlink_in(&Root::create(&ws.path().join("link")).unwrap_err()).is_some());
}

#[test]
fn a_symlink_above_the_root_is_not_the_root_s_concern() {
    // Only the root itself is guarded; a home folder reached through a
    // symlink still opens.
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("real/sub")).unwrap();
    symlink(ws.path().join("real"), ws.path().join("link")).unwrap();
    Root::open(&ws.path().join("link/sub")).unwrap();
}

#[test]
fn a_fifo_is_named_as_not_a_file() {
    let ws = tempfile::tempdir().unwrap();
    let ok = std::process::Command::new("mkfifo")
        .arg(ws.path().join("pipe"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let root = Root::open(ws.path()).unwrap();
    assert!(not_a_file_in(&root.read("pipe").unwrap_err()).is_some());
}

#[test]
fn a_symlinked_temp_name_is_named_and_a_failed_write_leaves_no_temp() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path().join("t"), ws.path().join(".teeka-tmp.a.md")).unwrap();
    let root = Root::open(ws.path()).unwrap();
    let e = root.write("a.md", b"one\n").unwrap_err();
    assert_eq!(
        symlink_in(&e).unwrap(),
        ws.path().join(".teeka-tmp.a.md").as_path()
    );
    assert!(!outside.path().join("t").exists());

    // A folder in the way: the rename fails and the temp goes with it.
    std::fs::create_dir_all(ws.path().join("b.md/inner")).unwrap();
    assert!(root.write("b.md", b"one\n").is_err());
    assert!(!ws.path().join(".teeka-tmp.b.md").exists());
}

#[test]
fn a_rename_into_a_missing_folder_fails_and_makes_none() {
    let ws = tempfile::tempdir().unwrap();
    let root = Root::open(ws.path()).unwrap();
    root.create_new("a.md", b"one\n", false).unwrap();
    assert!(root.rename("a.md", "missing/a.md").is_err());
    assert!(!ws.path().join("missing").exists());
    assert!(ws.path().join("a.md").is_file());
}
