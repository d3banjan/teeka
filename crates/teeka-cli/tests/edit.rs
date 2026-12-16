//! `teeka edit`: a person edits a note in their editor, and the saved text
//! becomes a proposal (or joins an open one) like any other change. The
//! approved file is never written by the edit.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::Command;
use teeka_cli::edit::{Edited, Outcome, Target, edit};
use teeka_cli::{propose, workspace};
use teeka_store::{Channel, Store};

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A workspace holding `files`, approved and written.
fn workspace_with(files: &[(&str, &str)]) -> tempfile::TempDir {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        write(from.path(), rel, text);
    }
    let p = propose::propose(ws.path(), "start", from.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();
    ws
}

/// An editor that replaces the file's text with `text`, and remembers
/// what it was given.
fn saving(
    text: &str,
    seen: &Cell<Option<(PathBuf, String)>>,
) -> impl FnOnce(&Path) -> Result<(), String> {
    move |file: &Path| {
        let before = std::fs::read_to_string(file).unwrap();
        seen.set(Some((file.to_path_buf(), before)));
        std::fs::write(file, text).map_err(|e| e.to_string())
    }
}

fn proposal_text(ws: &Path, edited: &Edited) -> String {
    Store::open(ws)
        .unwrap()
        .render(&edited.path, Channel::Proposal(edited.proposal.unwrap()))
        .unwrap()
        .text()
}

fn pending_is_empty(ws: &Path) -> bool {
    let pending = ws.join(".teeka/pending");
    !pending.exists() || std::fs::read_dir(&pending).unwrap().next().is_none()
}

#[test]
fn a_saved_change_opens_a_proposal_and_leaves_the_approved_file() {
    let ws = workspace_with(&[("notes/a.md", "# A\n\nold line\n")]);
    let seen = Cell::new(None);
    let done = edit(
        ws.path(),
        Target::New("Fix the line in A"),
        "notes/a.md",
        saving("# A\n\nnew line\n", &seen),
    )
    .unwrap();

    assert_eq!(done.outcome, Outcome::Changed);
    assert_eq!(done.path, "notes/a.md");
    let p = done.proposal.unwrap();
    assert_eq!(proposal_text(ws.path(), &done), "# A\n\nnew line\n");
    // The editor got the approved text, in a writable file with the same
    // name, so syntax highlighting still works.
    let (file, before) = seen.take().unwrap();
    assert_eq!(before, "# A\n\nold line\n");
    assert!(file.ends_with("notes/a.md"));
    assert!(file.starts_with(ws.path().join(".teeka/pending")));
    // The approved file is as it was, and the copy is gone.
    assert_eq!(
        std::fs::read_to_string(ws.path().join("notes/a.md")).unwrap(),
        "# A\n\nold line\n"
    );
    assert!(pending_is_empty(ws.path()));
    let status = workspace::status(ws.path()).unwrap();
    assert_eq!(status.proposals, [(p, "Fix the line in A".to_string())]);
    assert!(status.files.is_empty());

    workspace::approve(ws.path(), p).unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.path().join("notes/a.md")).unwrap(),
        "# A\n\nnew line\n"
    );
}

#[test]
fn the_copy_is_writable_while_the_approved_file_is_not() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let writable = Cell::new(false);
    edit(ws.path(), Target::New("why"), "a.md", |file: &Path| {
        writable.set(!std::fs::metadata(file).unwrap().permissions().readonly());
        Ok(())
    })
    .unwrap();
    assert!(writable.get());
    assert!(
        std::fs::metadata(ws.path().join("a.md"))
            .unwrap()
            .permissions()
            .readonly()
    );
}

#[test]
fn saving_without_a_change_opens_no_proposal() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let done = edit(ws.path(), Target::New("why"), "a.md", |_: &Path| Ok(())).unwrap();
    assert_eq!(done.outcome, Outcome::Unchanged);
    assert_eq!(done.proposal, None);
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
    assert!(pending_is_empty(ws.path()));
}

#[test]
fn an_editor_that_fails_stages_nothing() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let err = edit(ws.path(), Target::New("why"), "a.md", |_: &Path| {
        Err("the editor exited with status 1".to_string())
    })
    .unwrap_err();
    assert!(err.message.contains("exited with status 1"), "{err}");
    assert!(err.message.contains("nothing staged"), "{err}");
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
    assert!(pending_is_empty(ws.path()));
}

#[test]
fn an_editor_that_fails_after_saving_keeps_the_save() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let err = edit(ws.path(), Target::New("why"), "a.md", |file: &Path| {
        std::fs::write(file, "half done\n").unwrap();
        Err("the editor exited with status 1".to_string())
    })
    .unwrap_err();
    assert!(err.message.contains("nothing staged"), "{err}");
    assert!(err.message.contains(".teeka/pending/new/a.md"), "{err}");
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
    assert_eq!(
        std::fs::read_to_string(ws.path().join(".teeka/pending/new/a.md")).unwrap(),
        "half done\n"
    );
}

#[test]
fn a_change_approved_while_the_editor_is_open_is_never_undone() {
    let ws = workspace_with(&[("a.md", "one\ntwo\nthree\n")]);
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "ONE\ntwo\nthree\n");
    let other = propose::propose(ws.path(), "other", from.path())
        .unwrap()
        .proposal;
    let err = edit(ws.path(), Target::New("mine"), "a.md", |file: &Path| {
        workspace::approve(ws.path(), other).unwrap();
        std::fs::write(file, "one\ntwo\nthree, mine\n").map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(err.message.contains("approved while you edited"), "{err}");
    assert!(err.message.contains(".teeka/pending/new/a.md"), "{err}");
    // No proposal is left open, and the approved change stands.
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
    assert_eq!(
        std::fs::read_to_string(ws.path().join("a.md")).unwrap(),
        "ONE\ntwo\nthree\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws.path().join(".teeka/pending/new/a.md")).unwrap(),
        "one\ntwo\nthree, mine\n"
    );
}

#[test]
fn a_file_approved_after_a_proposal_opened_is_named_as_such() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let first = edit(ws.path(), Target::New("first"), "a.md", |file: &Path| {
        std::fs::write(file, "two\n").map_err(|e| e.to_string())
    })
    .unwrap();
    let p = first.proposal.unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "b.md", "bee\n");
    let q = propose::propose(ws.path(), "add b", from.path())
        .unwrap()
        .proposal;
    workspace::approve(ws.path(), q).unwrap();
    let err = refused_before_the_editor(ws.path(), Target::Open(p), "b.md");
    assert!(
        err.message
            .contains(&format!("b.md was approved after {p} was opened")),
        "{err}"
    );
}

#[test]
fn an_edit_joins_an_open_proposal_and_starts_from_its_text() {
    let ws = workspace_with(&[("a.md", "one\n"), ("b.md", "bee\n")]);
    let first = edit(
        ws.path(),
        Target::New("Two edits"),
        "a.md",
        |file: &Path| std::fs::write(file, "two\n").map_err(|e| e.to_string()),
    )
    .unwrap();
    let p = first.proposal.unwrap();

    // The same file again: the editor sees the proposal's text, not the
    // approved one.
    let seen = Cell::new(None);
    let again = edit(ws.path(), Target::Open(p), "a.md", saving("three\n", &seen)).unwrap();
    assert_eq!(seen.take().unwrap().1, "two\n");
    assert_eq!(again.proposal, Some(p));
    assert_eq!(proposal_text(ws.path(), &again), "three\n");

    // Another file joins the same proposal.
    let other = edit(ws.path(), Target::Open(p), "b.md", |file: &Path| {
        std::fs::write(file, "wasp\n").map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(other.proposal, Some(p));
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.changed_paths(p).unwrap(), ["a.md", "b.md"]);
    assert_eq!(store.proposals().unwrap(), [p]);
}

#[test]
fn a_file_teeka_does_not_have_is_added_from_empty() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let seen = Cell::new(None);
    let done = edit(
        ws.path(),
        Target::New("Start notes on B"),
        "notes/b.md",
        saving("# B\n", &seen),
    )
    .unwrap();
    assert_eq!(seen.take().unwrap().1, "");
    assert_eq!(done.outcome, Outcome::Added);
    assert_eq!(proposal_text(ws.path(), &done), "# B\n");
    assert!(!ws.path().join("notes/b.md").exists());
}

#[test]
fn a_new_file_left_empty_opens_no_proposal() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let done = edit(ws.path(), Target::New("why"), "b.md", |_: &Path| Ok(())).unwrap();
    assert_eq!(done.outcome, Outcome::Unchanged);
    assert_eq!(done.proposal, None);
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
}

/// Refusals that need no editing come before the editor opens.
fn refused_before_the_editor(ws: &Path, target: Target, path: &str) -> teeka_cli::error::Error {
    let opened = Cell::new(false);
    let err = edit(ws, target, path, |_: &Path| {
        opened.set(true);
        Ok(())
    })
    .unwrap_err();
    assert!(!opened.get(), "the editor opened for {path}: {err}");
    assert!(
        workspace::status(ws).unwrap().proposals.is_empty() || matches!(target, Target::Open(_))
    );
    err
}

#[test]
fn an_empty_intent_is_refused_before_the_editor_opens() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let err = refused_before_the_editor(ws.path(), Target::New("  "), "a.md");
    assert!(err.message.contains("intent"), "{err}");
}

#[test]
fn a_proposal_that_is_not_open_is_refused_before_the_editor_opens() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let err =
        refused_before_the_editor(ws.path(), Target::Open(teeka_store::ProposalId(9)), "a.md");
    assert!(err.message.contains("p9"), "{err}");
}

#[test]
fn paths_teeka_cannot_hold_are_refused_before_the_editor_opens() {
    let ws = workspace_with(&[("notes/a.md", "one\n")]);
    for (path, says) in [
        ("../out.md", "not a plain path"),
        ("/etc/passwd", "not a plain path"),
        (".teeka/log", "not a plain path"),
        ("", "not a plain path"),
        ("notes", "is a folder"),
        ("notes/a.md/x.md", "is a file"),
    ] {
        let err = refused_before_the_editor(ws.path(), Target::New("why"), path);
        assert!(err.message.contains(says), "{path}: {err}");
    }
}

#[test]
fn a_path_in_another_unicode_form_names_the_same_file() {
    // `café` with a combining accent (NFD), as macOS may spell it.
    let ws = workspace_with(&[("caf\u{e9}.md", "one\n")]);
    let done = edit(
        ws.path(),
        Target::New("why"),
        "cafe\u{301}.md",
        |file: &Path| std::fs::write(file, "two\n").map_err(|e| e.to_string()),
    )
    .unwrap();
    assert_eq!(done.path, "caf\u{e9}.md");
    assert_eq!(done.outcome, Outcome::Changed);
}

#[test]
fn a_leading_dot_slash_names_the_same_file() {
    let ws = workspace_with(&[("notes/a.md", "one\n")]);
    let done = edit(
        ws.path(),
        Target::New("why"),
        "./notes/a.md",
        |file: &Path| std::fs::write(file, "two\n").map_err(|e| e.to_string()),
    )
    .unwrap();
    assert_eq!(done.path, "notes/a.md");
    assert_eq!(done.outcome, Outcome::Changed);
}

#[test]
fn a_new_file_another_proposal_adds_is_refused_before_the_editor_opens() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let first = edit(ws.path(), Target::New("add b"), "b.md", |file: &Path| {
        std::fs::write(file, "bee\n").map_err(|e| e.to_string())
    })
    .unwrap();
    let opened = Cell::new(false);
    let err = edit(ws.path(), Target::New("add b too"), "b.md", |_: &Path| {
        opened.set(true);
        Ok(())
    })
    .unwrap_err();
    assert!(!opened.get());
    assert!(err.message.contains("b.md"), "{err}");
    assert_eq!(
        workspace::status(ws.path()).unwrap().proposals,
        [(first.proposal.unwrap(), "add b".to_string())]
    );
}

#[test]
fn a_copy_left_by_an_earlier_run_is_never_overwritten() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    // An earlier edit whose staging failed kept its copy here.
    write(ws.path(), ".teeka/pending/new/a.md", "work in progress\n");
    let err = refused_before_the_editor(ws.path(), Target::New("why"), "a.md");
    assert!(err.message.contains(".teeka/pending/new/a.md"), "{err}");
    assert_eq!(
        std::fs::read_to_string(ws.path().join(".teeka/pending/new/a.md")).unwrap(),
        "work in progress\n"
    );
}

#[test]
fn a_save_that_cannot_be_staged_is_kept_and_named() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let first = edit(ws.path(), Target::New("why"), "a.md", |file: &Path| {
        std::fs::write(file, "two\n").map_err(|e| e.to_string())
    })
    .unwrap();
    let p = first.proposal.unwrap();
    // The proposal is denied while the editor is open.
    let err = edit(ws.path(), Target::Open(p), "a.md", |file: &Path| {
        workspace::deny(ws.path(), p).unwrap();
        std::fs::write(file, "three\n").map_err(|e| e.to_string())
    })
    .unwrap_err();
    let kept = format!(".teeka/pending/{p}/a.md");
    assert!(err.message.contains(&kept), "{err}");
    assert_eq!(
        std::fs::read_to_string(ws.path().join(&kept)).unwrap(),
        "three\n"
    );
}

#[test]
fn a_new_proposal_whose_save_cannot_be_staged_is_closed_again() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    // While the editor is open, another proposal adds the same new file.
    let err = edit(ws.path(), Target::New("mine"), "b.md", |file: &Path| {
        let from = tempfile::tempdir().unwrap();
        write(from.path(), "b.md", "theirs\n");
        propose::propose(ws.path(), "theirs", from.path()).unwrap();
        std::fs::write(file, "mine\n").map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(err.message.contains(".teeka/pending/new/b.md"), "{err}");
    let open: Vec<String> = workspace::status(ws.path())
        .unwrap()
        .proposals
        .into_iter()
        .map(|(_, intent)| intent)
        .collect();
    assert_eq!(open, ["theirs"]);
}

#[test]
fn a_save_that_is_not_utf8_is_kept_and_named() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let err = edit(ws.path(), Target::New("why"), "a.md", |file: &Path| {
        std::fs::write(file, b"\xff\xfe").map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(err.message.contains("UTF-8"), "{err}");
    assert!(err.message.contains(".teeka/pending/new/a.md"), "{err}");
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
}

#[test]
fn a_copy_the_editor_deleted_stages_nothing() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let err = edit(ws.path(), Target::New("why"), "a.md", |file: &Path| {
        std::fs::remove_file(file).map_err(|e| e.to_string())
    })
    .unwrap_err();
    assert!(err.message.contains("nothing staged"), "{err}");
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
}

// The command line, with `$EDITOR` set to a command that edits in place
// (`perl -pi`, which works alike on Linux and macOS, unlike `sed -i`).

fn teeka(ws: &Path, editor: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(ws)
        .env_remove("VISUAL")
        .env("EDITOR", editor)
        .output()
        .unwrap()
}

#[test]
fn the_cli_runs_editor_with_its_arguments_and_names_the_proposal() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let out = teeka(
        ws.path(),
        "perl -pi -e s/one/two/",
        &["edit", "-m", "Say two", "a.md"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        stdout,
        "opened p2 \"Say two\": a.md changed\nnext: teeka show p2, then teeka approve p2 or teeka deny p2\n"
    );
    // -m after the path opens another proposal, from the approved text.
    let out = teeka(
        ws.path(),
        "perl -pi -e s/one/three/",
        &["edit", "a.md", "-m", "Say three"],
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "opened p3 \"Say three\": a.md changed\nnext: teeka show p3, then teeka approve p3 or teeka deny p3\n"
    );
    // A proposal to add to.
    let out = teeka(
        ws.path(),
        "perl -pi -e s/two/four/",
        &["edit", "p2", "a.md"],
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "added to p2: a.md changed\nnext: teeka show p2, then teeka approve p2 or teeka deny p2\n"
    );
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(
        store
            .render("a.md", Channel::Proposal(teeka_store::ProposalId(2)))
            .unwrap()
            .text(),
        "four\n"
    );
}

#[test]
fn the_cli_says_when_nothing_changed_and_fails_with_the_editor() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let out = teeka(ws.path(), "true", &["edit", "-m", "why", "a.md"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "a.md: no change; nothing proposed\n"
    );
    let out = teeka(ws.path(), "false", &["edit", "-m", "why", "a.md"]);
    assert_eq!(out.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing staged"));
}

#[test]
fn the_cli_needs_an_intent_or_a_proposal() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let out = teeka(ws.path(), "true", &["edit", "a.md"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("teeka edit"));
}

#[test]
fn a_proposal_may_add_beside_its_own_new_files_and_no_one_else_may() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let first = edit(
        ws.path(),
        Target::New("Start a folder"),
        "new/x.md",
        |file: &Path| std::fs::write(file, "x\n").map_err(|e| e.to_string()),
    )
    .unwrap();
    let p = first.proposal.unwrap();
    // The folder is p's own, so p may add to it, ...
    let beside = edit(ws.path(), Target::Open(p), "new/y.md", |file: &Path| {
        std::fs::write(file, "y\n").map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(beside.outcome, Outcome::Added);
    // ... but not put a file where that folder is, or under a file, ...
    let err = refused_before_the_editor(ws.path(), Target::Open(p), "new");
    assert!(err.message.contains("is a folder"), "{err}");
    let err = refused_before_the_editor(ws.path(), Target::Open(p), "a.md/z.md");
    assert!(err.message.contains("is a file"), "{err}");
    // ... and a new proposal may not add into a folder only p adds.
    let opened = Cell::new(false);
    let err = edit(ws.path(), Target::New("other"), "new/z.md", |_: &Path| {
        opened.set(true);
        Ok(())
    })
    .unwrap_err();
    assert!(!opened.get());
    assert!(err.message.contains("new"), "{err}");
}

#[cfg(unix)]
#[test]
fn ctrl_c_while_the_editor_runs_goes_to_the_editor_not_to_teeka() {
    use std::os::unix::process::CommandExt;
    let ws = workspace_with(&[("a.md", "one\n")]);
    // The editor ignores Ctrl-C, sends one to its whole process group
    // (teeka included), then saves.
    let out = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(["edit", "-m", "why", "a.md"])
        .current_dir(ws.path())
        .env_remove("VISUAL")
        .env("EDITOR", "trap '' INT; kill -INT 0; perl -pi -e s/one/two/")
        .process_group(0)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?} {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("opened p2"));
}

#[test]
fn the_cli_names_a_mistyped_proposal() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let out = teeka(ws.path(), "true", &["edit", "P6", "a.md"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "teeka: not a proposal id: P6\n"
    );
}

#[test]
fn the_cli_prints_an_intent_on_one_line() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    let out = teeka(
        ws.path(),
        "perl -pi -e s/one/two/",
        &["edit", "-m", "Fix\nthis", "a.md"],
    );
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .starts_with("opened p2 \"Fix\\nthis\": a.md changed\n")
    );
}

#[test]
fn the_cli_shows_usage_for_an_edit_missing_its_path_or_intent() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    for args in [["edit", "-m", "why"], ["edit", "a.md", "-m"]] {
        let out = teeka(ws.path(), "true", &args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

// Reads the editor's signal mask from /proc, which only Linux has.
#[cfg(target_os = "linux")]
#[test]
fn an_editor_keeps_ctrl_c_ignored_when_teeka_was_started_so() {
    let ws = workspace_with(&[("a.md", "one\n")]);
    // teeka started with SIGINT ignored, as under nohup; the editor
    // checks it is still ignored before saving.
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "trap '' INT; exec {} edit -m why a.md",
            env!("CARGO_BIN_EXE_teeka")
        ))
        .current_dir(ws.path())
        .env_remove("VISUAL")
        .env(
            "EDITOR",
            "grep -q '^SigIgn:.*[2367abef]$' /proc/self/status && perl -pi -e s/one/two/",
        )
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with("opened p2"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
