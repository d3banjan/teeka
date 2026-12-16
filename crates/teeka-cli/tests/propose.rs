//! `teeka propose -m INTENT DIR`: open one proposal that brings the files
//! under DIR into the workspace at the same relative paths. A tool that
//! writes notes (a marking plugin, say) hands its output to teeka this way
//! and a person approves or denies it like any other proposal.

use std::path::Path;
use std::process::Command;
use teeka_cli::{propose, workspace};
use teeka_store::Store;

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn new_files_are_proposed_at_their_relative_paths() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(
        from.path(),
        "markers/2026-12-16.jsonl",
        "{\"label\":\"DECISION\"}\n",
    );
    write(from.path(), "markers/README.md", "# Markers\n");

    let done = propose::propose(ws.path(), "markers: 16 Dec", from.path()).unwrap();
    assert_eq!(
        done.added,
        ["markers/2026-12-16.jsonl", "markers/README.md"]
    );
    assert!(done.changed.is_empty());

    let status = workspace::status(ws.path()).unwrap();
    assert_eq!(
        status.proposals,
        [(done.proposal, "markers: 16 Dec".to_string())]
    );
    workspace::approve(ws.path(), done.proposal).unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.path().join("markers/README.md")).unwrap(),
        "# Markers\n"
    );
}

#[test]
fn a_tracked_file_with_new_text_is_proposed_as_an_edit() {
    let ws = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    write(first.path(), "markers/state.json", "{\"seen\":1}\n");
    let p = propose::propose(ws.path(), "markers: 15 Dec", first.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();

    let next = tempfile::tempdir().unwrap();
    write(next.path(), "markers/state.json", "{\"seen\":2}\n");
    write(next.path(), "markers/2026-12-16.jsonl", "{}\n");
    let done = propose::propose(ws.path(), "markers: 16 Dec", next.path()).unwrap();
    assert_eq!(done.added, ["markers/2026-12-16.jsonl"]);
    assert_eq!(done.changed, ["markers/state.json"]);

    workspace::approve(ws.path(), done.proposal).unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.path().join("markers/state.json")).unwrap(),
        "{\"seen\":2}\n"
    );
}

#[test]
fn an_unchanged_tracked_file_is_left_out() {
    let ws = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    write(first.path(), "notes.md", "same\n");
    let p = propose::propose(ws.path(), "first", first.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();

    let next = tempfile::tempdir().unwrap();
    write(next.path(), "notes.md", "same\n");
    write(next.path(), "more.md", "new\n");
    let done = propose::propose(ws.path(), "second", next.path()).unwrap();
    assert_eq!(done.added, ["more.md"]);
    assert!(done.changed.is_empty());
}

#[test]
fn nothing_to_propose_opens_nothing() {
    let ws = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    write(first.path(), "notes.md", "same\n");
    let p = propose::propose(ws.path(), "first", first.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();

    let err = propose::propose(ws.path(), "again", first.path()).unwrap_err();
    assert!(err.message.contains("nothing to propose"), "{err}");
    let empty = tempfile::tempdir().unwrap();
    let err = propose::propose(ws.path(), "empty", empty.path()).unwrap_err();
    assert!(err.message.contains("nothing to propose"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_intent_is_required() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "notes.md", "text\n");
    let err = propose::propose(ws.path(), "  ", from.path()).unwrap_err();
    assert!(err.message.contains("intent"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn one_bad_file_proposes_none_of_them() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "fine\n");
    std::fs::write(from.path().join("b.bin"), [0xff, 0xfe, 0x00]).unwrap();
    write(from.path(), "c.md", "fine\n");

    let err = propose::propose(ws.path(), "markers", from.path()).unwrap_err();
    assert!(
        err.message.contains("b.bin") && err.message.contains("UTF-8"),
        "{err}"
    );
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

// `con.md` is the console device on Windows, so no such file can be made.
#[cfg(not(windows))]
#[test]
fn a_name_teeka_cannot_store_proposes_nothing() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "fine\n");
    write(from.path(), "con.md", "a Windows device name\n");

    let err = propose::propose(ws.path(), "markers", from.path()).unwrap_err();
    assert!(err.message.contains("con.md"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_under_the_folder_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.md", "not for teeka\n");
    write(from.path(), "a.md", "fine\n");
    std::os::unix::fs::symlink(outside.path().join("secret.md"), from.path().join("b.md")).unwrap();

    let err = propose::propose(ws.path(), "markers", from.path()).unwrap_err();
    assert!(err.message.contains("b.md"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_command_line_needs_an_intent_and_names_the_proposal() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "markers/2026-12-16.jsonl", "{}\n");
    let teeka = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_teeka"));
        c.current_dir(ws.path());
        c
    };

    let without = teeka()
        .args(["propose", from.path().to_str().unwrap()])
        .status()
        .unwrap();
    assert_eq!(without.code(), Some(2));

    let out = teeka()
        .args([
            "propose",
            "-m",
            "markers: 16 Dec",
            from.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with("opened p1 \"markers: 16 Dec\": 1 new, 0 changed"),
        "{stdout}"
    );

    // -m may also come after DIR.
    write(from.path(), "markers/2026-12-17.jsonl", "{}\n");
    teeka().args(["deny", "p1"]).status().unwrap();
    let out = teeka()
        .args([
            "propose",
            from.path().to_str().unwrap(),
            "-m",
            "markers: 17 Dec",
        ])
        .output()
        .unwrap();
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .starts_with("opened p2"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn names_that_differ_only_in_letter_case_propose_nothing() {
    let ws = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    write(first.path(), "Notes.md", "first\n");
    let p = propose::propose(ws.path(), "first", first.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();

    let next = tempfile::tempdir().unwrap();
    write(next.path(), "notes.md", "one file on macOS and Windows\n");
    let err = propose::propose(ws.path(), "second", next.path()).unwrap_err();
    assert!(err.message.contains("letter case"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_file_another_open_proposal_adds_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "markers/2026-12-16.jsonl", "{}\n");
    propose::propose(ws.path(), "first", from.path()).unwrap();

    let err = propose::propose(ws.path(), "again", from.path()).unwrap_err();
    assert!(err.message.contains("markers/2026-12-16.jsonl"), "{err}");
    assert_eq!(
        Store::open(ws.path()).unwrap().proposals().unwrap().len(),
        1
    );
}

#[test]
fn names_that_differ_only_in_unicode_form_propose_nothing() {
    let ws = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    write(first.path(), "caf\u{e9}.md", "first\n");
    let p = propose::propose(ws.path(), "first", first.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();

    // Both name the tracked file once in NFC; which text wins would be
    // up to the order the folder lists them in.
    let next = tempfile::tempdir().unwrap();
    write(next.path(), "caf\u{e9}.md", "precomposed\n");
    write(next.path(), "cafe\u{301}.md", "decomposed\n");
    if std::fs::read_dir(next.path()).unwrap().count() < 2 {
        // This filesystem (macOS APFS, say) keeps one name for both
        // spellings, so the folder holds one changed file and that is fine.
        propose::propose(ws.path(), "second", next.path()).unwrap();
        return;
    }
    let err = propose::propose(ws.path(), "second", next.path()).unwrap_err();
    assert!(err.message.contains("NFC"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_utf8_is_refused_not_skipped() {
    use std::os::unix::ffi::OsStrExt;
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "fine.md", "fine\n");
    let odd = from
        .path()
        .join(std::ffi::OsStr::from_bytes(b"odd-\xff.md"));
    if std::fs::write(odd, "odd\n").is_err() {
        // macOS (APFS) refuses such a name, so there is nothing to skip.
        return;
    }
    let err = propose::propose(ws.path(), "both", from.path()).unwrap_err();
    assert!(err.message.contains("not UTF-8"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_folder_only_an_open_proposal_adds_is_refused_before_opening() {
    let ws = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    write(first.path(), "markers/2026-12-16.jsonl", "{}\n");
    propose::propose(ws.path(), "16 Dec", first.path()).unwrap();

    // Yesterday's proposal is still open and is the only one with markers/.
    let next = tempfile::tempdir().unwrap();
    write(next.path(), "markers/2026-12-17.jsonl", "{}\n");
    let err = propose::propose(ws.path(), "17 Dec", next.path()).unwrap_err();
    assert!(err.message.contains("open proposal"), "{err}");
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(store.proposals().unwrap().len(), 1);
    // Nothing was opened and denied: the next one is p2.
    workspace::approve(ws.path(), teeka_store::ProposalId(1)).unwrap();
    let done = propose::propose(ws.path(), "17 Dec", next.path()).unwrap();
    assert_eq!(done.proposal, teeka_store::ProposalId(2));
}

#[test]
fn a_git_folder_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "notes.md", "text\n");
    write(from.path(), ".git/HEAD", "ref: refs/heads/main\n");
    let err = propose::propose(ws.path(), "output", from.path()).unwrap_err();
    assert!(err.message.contains(".git: a git folder"), "{err}");
}

#[test]
fn a_long_list_of_refusals_is_cut_short() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    for i in 0..30 {
        std::fs::write(from.path().join(format!("bin{i}.dat")), [0xff, 0xfe]).unwrap();
    }
    let err = propose::propose(ws.path(), "binaries", from.path()).unwrap_err();
    assert_eq!(err.message.lines().count(), 11, "{err}");
    assert!(err.message.ends_with("... and 20 more"), "{err}");
}
