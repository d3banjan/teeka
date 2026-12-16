//! Where a command runs. Only a command that writes a proposal or a
//! setting makes a folder a workspace; a command that reads one, run
//! where there is none, says so and creates nothing. Run in a folder
//! inside a workspace, every command is refused and names the workspace,
//! rather than make a second, empty one and report all in order.

use std::path::Path;
use std::process::{Command, Output};

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn teeka(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Commands that read or act on a workspace's contents.
const READERS: [&[&str]; 12] = [
    &["flag", "a.md#L1", "-m", "wrong", "--by", "tester"],
    &[
        "flag",
        "dismiss",
        "f0123456789",
        "-m",
        "fixed",
        "--by",
        "tester",
    ],
    &["flags"],
    &["status"],
    &["check"],
    &["show", "p1"],
    &["approve", "p1"],
    &["deny", "p1"],
    &["write"],
    &["import", "apply", "i1"],
    &["edit", "p1", "a.md"],
    &["status", "--json"],
];

#[test]
fn a_reading_command_outside_a_workspace_creates_nothing_and_exits_3() {
    for args in READERS {
        let dir = tempfile::tempdir().unwrap();
        let out = teeka(dir.path(), args);
        assert_eq!(out.status.code(), Some(3), "{args:?}: {}", stderr(&out));
        assert!(!dir.path().join(".teeka").exists(), "{args:?} made .teeka");
        if !args.contains(&"--json") {
            assert_eq!(
                stderr(&out),
                "teeka: no teeka workspace here: this folder has no .teeka/\n\
                 next: teeka import plan SOURCE --into DIR\n",
                "{args:?}"
            );
        }
    }
}

#[test]
fn a_bad_call_outside_a_workspace_is_still_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = teeka(dir.path(), &["show", "nine"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

#[test]
fn proposing_outside_a_workspace_makes_one() {
    let dir = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "one\n");
    let out = teeka(
        dir.path(),
        &["propose", "-m", "Start", from.path().to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(dir.path().join(".teeka").is_dir());
}

#[test]
fn every_command_in_a_folder_inside_a_workspace_is_refused_and_names_it() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "notes/a.md", "one\n");
    let from = from.path().to_str().unwrap();
    assert!(
        teeka(ws.path(), &["propose", "-m", "Start", from])
            .status
            .success()
    );
    assert!(teeka(ws.path(), &["approve", "p1"]).status.success());
    let sub = ws.path().join("notes");
    let root = ws.path().canonicalize().unwrap();
    let propose = ["propose", "-m", "More", from];
    let mut all: Vec<&[&str]> = READERS.to_vec();
    all.extend([
        &propose[..],
        &["edit", "-m", "Fix", "a.md"],
        &["settings", "show"],
    ]);
    for args in all {
        let out = teeka(&sub, args);
        assert_eq!(out.status.code(), Some(4), "{args:?}: {}", stderr(&out));
        assert!(!sub.join(".teeka").exists(), "{args:?} made notes/.teeka");
        if !args.contains(&"--json") {
            assert_eq!(
                stderr(&out),
                format!(
                    "teeka: this folder is inside the teeka workspace {0}; run teeka from \
                     there (if {0} is not a workspace, remove its .teeka/)\n\
                     next: cd {0}\n",
                    root.display()
                ),
                "{args:?}"
            );
        }
    }
}

#[test]
fn a_workspace_inside_another_is_refused_too() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "one\n");
    let from = from.path().to_str().unwrap();
    let inner = ws.path().join("inner");
    std::fs::create_dir(&inner).unwrap();
    // Made first, as an older teeka could, then the outer one.
    assert!(
        teeka(&inner, &["propose", "-m", "Inner", from])
            .status
            .success()
    );
    assert!(
        teeka(ws.path(), &["propose", "-m", "Outer", from])
            .status
            .success()
    );
    let out = teeka(&inner, &["status"]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
}

#[test]
fn an_empty_stray_teeka_folder_above_is_not_a_workspace() {
    let top = tempfile::tempdir().unwrap();
    std::fs::create_dir(top.path().join(".teeka")).unwrap();
    let dir = top.path().join("project");
    std::fs::create_dir(&dir).unwrap();
    let out = teeka(&dir, &["status"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
}

#[test]
fn a_teeka_that_is_a_file_is_named() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".teeka", "");
    for args in [&["status"][..], &["propose", "-m", "A", "."]] {
        let out = teeka(dir.path(), args);
        assert_eq!(out.status.code(), Some(4), "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(".teeka is not a folder"), "{args:?}");
    }
}

#[test]
fn proposing_a_folder_that_is_not_there_makes_no_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let out = teeka(dir.path(), &["propose", "-m", "A", "missing"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(!dir.path().join(".teeka").exists());
}

#[test]
fn a_bad_call_is_a_usage_error_before_any_workspace_check() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "notes/a.md", "one\n");
    assert!(
        teeka(
            ws.path(),
            &["propose", "-m", "A", from.path().to_str().unwrap()]
        )
        .status
        .success()
    );
    // Shapes that pass a loose check but are still wrong, and calls
    // whose arguments are bad, are usage errors before any workspace
    // check, whether the folder is inside a workspace or outside any.
    let outside = tempfile::tempdir().unwrap();
    let bad: [&[&str]; 10] = [
        &["settings", "bogus"],
        &["settings", "show", "a", "b"],
        &["settings", "set"],
        &["settings", "get", "nope"],
        &["settings", "set", "nope", "1", "-m", "why"],
        &["flag", "a.md#L1", "-m", " "],
        &["flag", "a.md#L1", "-m", "odd", "--by", "a,b"],
        &["flag", "dismiss", "NOPE", "-m", "x", "--by", "a"],
        &["flag", "dismiss", "f0123456789", "-m", " ", "--by", "a"],
        &["flag", "dismiss", "f0123456789", "-m", "x", "--by", "a,b"],
    ];
    for args in bad {
        for dir in [ws.path().join(".teeka"), outside.path().to_path_buf()] {
            let out = teeka(&dir, args);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        }
    }
}

#[test]
fn the_cd_it_names_is_one_shell_word() {
    let top = tempfile::tempdir().unwrap();
    let ws = top.path().join("my notes");
    let sub = ws.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "one\n");
    assert!(
        teeka(&ws, &["propose", "-m", "A", from.path().to_str().unwrap()])
            .status
            .success()
    );
    let out = teeka(&sub, &["status"]);
    let root = ws.canonicalize().unwrap();
    assert!(
        stderr(&out).ends_with(&format!("next: cd '{}'\n", root.display())),
        "{}",
        stderr(&out)
    );
}

#[cfg(unix)]
#[test]
fn an_outer_store_that_cannot_be_listed_still_counts_as_a_workspace() {
    use std::os::unix::fs::PermissionsExt;
    let ws = tempfile::tempdir().unwrap();
    let store = ws.path().join(".teeka");
    std::fs::create_dir(&store).unwrap();
    std::fs::write(store.join("format"), "1\n").unwrap();
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o300)).unwrap();
    let listable = std::fs::read_dir(&store).is_ok();
    let sub = ws.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let out = teeka(&sub, &["status"]);
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Root reads any folder, so the case only arises for other users.
    if !listable {
        assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    }
    assert!(!sub.join(".teeka").exists());
}
