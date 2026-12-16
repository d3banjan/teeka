//! Exit codes a coding agent can act on without reading the output:
//! 0 ok, 1 `teeka check` found a broken citation, 2 bad arguments, 3 not
//! found, 4 refused by the workspace's state, 5 failed. A refusal says on
//! its last line which command to run next, where there is one.

use std::path::Path;
use std::process::{Command, Output};
use teeka_cli::{propose, workspace};
use teeka_store::ProposalId;

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn proposed(ws: &Path, intent: &str, files: &[(&str, &str)]) -> ProposalId {
    let from = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        write(from.path(), rel, text);
    }
    propose::propose(ws, intent, from.path()).unwrap().proposal
}

fn approved(ws: &Path, files: &[(&str, &str)]) {
    let p = proposed(ws, "start", files);
    workspace::approve(ws, p).unwrap();
}

fn teeka(ws: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(ws)
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn bad_arguments_exit_2() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "one\n");
    let from = from.path().to_str().unwrap();
    for args in [
        &["show", "nine"][..],
        &["approve", "P1"],
        &["deny", "1"],
        &["propose", "-m", " ", from],
    ] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
    }
}

#[test]
fn a_proposal_that_is_not_open_exits_3_and_names_where_to_look() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    for args in [&["show", "p9"][..], &["approve", "p9"], &["deny", "p9"]] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(3), "{args:?}: {}", stderr(&out));
        assert_eq!(
            stderr(&out),
            "teeka: no open proposal p9\nnext: teeka status\n",
            "{args:?}"
        );
    }
}

#[test]
fn a_file_a_proposal_does_not_change_exits_3() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Fix A", &[("a.md", "two\n")]);
    let out = teeka(ws.path(), &["show", &p.to_string(), "z.md"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert_eq!(
        stderr(&out),
        format!("teeka: {p} does not change z.md\nnext: teeka show {p}\n")
    );
}

#[test]
fn approving_over_a_hand_edit_exits_4() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Fix A", &[("a.md", "two\n")]);
    let file = ws.path().join("a.md");
    let mut perms = std::fs::metadata(&file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&file, perms).unwrap();
    std::fs::write(&file, "by hand\n").unwrap();
    let out = teeka(ws.path(), &["approve", &p.to_string()]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(
        stderr(&out).ends_with("\nnext: teeka status\n"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn approving_a_proposal_another_one_overtook_exits_4_and_says_to_deny_it() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let late = proposed(ws.path(), "Late", &[("a.md", "late\n")]);
    let early = proposed(ws.path(), "Early", &[("a.md", "early\n")]);
    workspace::approve(ws.path(), early).unwrap();
    let out = teeka(ws.path(), &["approve", &late.to_string()]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(
        stderr(&out).ends_with(&format!("\nnext: teeka deny {late}\n")),
        "{}",
        stderr(&out)
    );
}

#[test]
fn proposing_a_file_another_open_proposal_adds_exits_4() {
    let ws = tempfile::tempdir().unwrap();
    proposed(ws.path(), "First", &[("a.md", "one\n")]);
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "other\n");
    let out = teeka(
        ws.path(),
        &["propose", "-m", "Second", from.path().to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(stderr(&out).contains("open proposal"), "{}", stderr(&out));
}

#[test]
fn a_damaged_store_exits_5() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Fix A", &[("a.md", "two\n")]);
    std::fs::write(
        ws.path().join(format!(".teeka/proposals/{p}.md")),
        "not a proposal",
    )
    .unwrap();
    let out = teeka(ws.path(), &["show", &p.to_string()]);
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
}

#[test]
fn a_bad_setting_name_or_value_is_bad_usage() {
    let ws = tempfile::tempdir().unwrap();
    for args in [
        &["settings", "get", "no.such.key"][..],
        &[
            "settings",
            "set",
            "dedupe.similarity_cutoff",
            "99",
            "-m",
            "why",
        ],
        &["settings", "unset", "dedupe.similarity_cutoff", "-m", "why"],
    ] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
    }
}

#[test]
fn an_import_plan_or_source_that_is_not_there_exits_3() {
    let ws = tempfile::tempdir().unwrap();
    let gone = ws.path().join("no-such-source");
    for args in [
        &["import", "apply", "i9"][..],
        &["import", "plan", gone.to_str().unwrap(), "--into", "x"],
    ] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(3), "{args:?}: {}", stderr(&out));
    }
}

#[test]
fn proposing_a_file_instead_of_a_folder_is_bad_usage() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "one\n");
    let file = from.path().join("a.md");
    let out = teeka(ws.path(), &["propose", "-m", "why", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

/// A read that fails is a failure (5), not a refusal (4): nothing about
/// the workspace or the call would fix it. Root reads any file, so this
/// needs an ordinary user (as CI runs).
#[cfg(unix)]
#[test]
fn a_scratch_file_that_cannot_be_read_exits_5() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "one\n");
    write(from.path(), "sub/b.md", "two\n");
    let a = from.path().join("a.md");
    std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o000)).unwrap();
    let out = teeka(
        ws.path(),
        &["propose", "-m", "why", from.path().to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
    std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o644)).unwrap();
    // A folder that can't be listed: the same.
    let sub = from.path().join("sub");
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
    let out = teeka(
        ws.path(),
        &["propose", "-m", "why", from.path().to_str().unwrap()],
    );
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
}

#[test]
fn approving_over_a_new_file_already_on_disk_exits_4_naming_no_command() {
    let ws = tempfile::tempdir().unwrap();
    let p = proposed(ws.path(), "Add B", &[("b.md", "bee\n")]);
    write(ws.path(), "b.md", "someone else's\n");
    let out = teeka(ws.path(), &["approve", &p.to_string()]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    // `teeka status` lists only files teeka tracks; it would not help.
    assert!(!stderr(&out).contains("next:"), "{}", stderr(&out));
}

#[cfg(unix)]
#[test]
fn an_edit_overtaken_while_the_editor_is_open_exits_4() {
    use std::os::unix::fs::PermissionsExt;
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let other = proposed(ws.path(), "Other", &[("a.md", "ONE\n")]);
    // An editor that, while open, sees another proposal approved.
    let bin = tempfile::tempdir().unwrap();
    let editor = bin.path().join("editor");
    std::fs::write(
        &editor,
        format!(
            "#!/bin/sh\n'{}' approve {other} >/dev/null && printf 'mine\\n' > \"$1\"\n",
            env!("CARGO_BIN_EXE_teeka")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(["edit", "-m", "mine", "a.md"])
        .current_dir(ws.path())
        .env("VISUAL", &editor)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
}

#[test]
fn a_source_changed_since_its_plan_names_a_command_that_runs_as_shown() {
    let git = |dir: &Path, args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    let ws = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write(src.path(), "a.md", "one\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    let source = src.path().to_str().unwrap();
    let out = teeka(ws.path(), &["import", "plan", source, "--into", "my notes"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    git(
        src.path(),
        &["commit", "-q", "--allow-empty", "-m", "later"],
    );
    let out = teeka(ws.path(), &["import", "apply", "i1"]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(
        stderr(&out).ends_with(&format!(
            "\nnext: teeka import plan {source} --into 'my notes'\n"
        )),
        "{}",
        stderr(&out)
    );
    // A path the shell needs a quote inside: still runs as shown.
    let odd = src.path().join("it's");
    std::fs::create_dir(&odd).unwrap();
    git(&odd, &["init", "-q"]);
    write(&odd, "a.md", "one\n");
    git(&odd, &["add", "-A"]);
    git(&odd, &["commit", "-q", "-m", "first"]);
    let ws = tempfile::tempdir().unwrap();
    let odd_s = odd.to_str().unwrap();
    let out = teeka(ws.path(), &["import", "plan", odd_s, "--into", "n"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    git(&odd, &["commit", "-q", "--allow-empty", "-m", "later"]);
    let out = teeka(ws.path(), &["import", "apply", "i1"]);
    let quoted = format!("'{}'", odd_s.replace('\'', "'\\''"));
    assert!(
        stderr(&out).ends_with(&format!("\nnext: teeka import plan {quoted} --into n\n")),
        "{}",
        stderr(&out)
    );
}

#[test]
fn help_and_version_succeed_on_stdout() {
    let ws = tempfile::tempdir().unwrap();
    for args in [&["--help"][..], &["-h"], &["help"]] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("usage:\n"));
    }
    for args in [&["--version"][..], &["-V"]] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("teeka {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
    // Neither makes a workspace.
    assert!(!ws.path().join(".teeka").exists());
}

#[test]
fn a_workspace_from_a_newer_teeka_is_refused_untouched() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let src = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(src.path())
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-q"]);
    write(src.path(), "n.md", "note\n");
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "-m",
        "one",
    ]);
    let src = src.path().to_str().unwrap();
    // A plan made before the store turned out newer, to apply after.
    assert!(
        teeka(ws.path(), &["import", "plan", src, "--into", "r"])
            .status
            .success()
    );
    let teeka_dir = ws.path().join(".teeka");
    let format = teeka_dir.join("format");
    std::fs::write(&format, "999\n").unwrap();
    let listing = || {
        let mut names: Vec<_> = walk(&teeka_dir);
        names.sort();
        names
    };
    let before = listing();
    for args in [
        &["status"][..],
        &["check"],
        &["settings", "show"],
        &[
            "settings",
            "set",
            "dedupe.similarity_cutoff",
            "0.5",
            "-m",
            "w",
        ],
        &["import", "plan", src, "--into", "s"],
        &["import", "apply", "i1"],
        &["flags"],
        &["flag", "a.md#L1", "-m", "odd", "--by", "t"],
    ] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(4), "{args:?}: {}", stderr(&out));
        assert!(
            stderr(&out).contains("format 999, made by a newer teeka"),
            "{args:?}: {}",
            stderr(&out)
        );
        assert_eq!(listing(), before, "{args:?} changed .teeka/");
    }
    assert_eq!(std::fs::read_to_string(&format).unwrap(), "999\n");
}

/// Every file under `dir`, relative to it, with its bytes.
fn walk(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path).into_iter().map(|(rel, b)| {
                let name = path.file_name().unwrap().to_string_lossy();
                (format!("{name}/{rel}"), b)
            }));
        } else {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            out.push((name, std::fs::read(&path).unwrap()));
        }
    }
    out
}

#[test]
fn an_unreadable_format_fails_and_says_not_to_delete_it() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    std::fs::write(ws.path().join(".teeka/format"), "").unwrap();
    let out = teeka(ws.path(), &["status"]);
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("do not delete it"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn the_first_command_that_writes_a_store_records_its_format() {
    let src = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(src.path())
            .output()
            .unwrap()
    };
    run_git(&["init", "-q"]);
    write(src.path(), "n.md", "note\n");
    run_git(&["add", "-A"]);
    run_git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "-m",
        "one",
    ]);
    let src = src.path().to_str().unwrap();
    for args in [
        &[
            "settings",
            "set",
            "dedupe.similarity_cutoff",
            "0.5",
            "-m",
            "w",
        ][..],
        &["import", "plan", src, "--into", "r"],
    ] {
        let ws = tempfile::tempdir().unwrap();
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        assert_eq!(
            std::fs::read_to_string(ws.path().join(".teeka/format")).unwrap(),
            "1\n",
            "{args:?}"
        );
    }
}
