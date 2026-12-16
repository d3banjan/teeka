//! `--json` on `teeka check`, `teeka show` and `teeka status`, for coding
//! agents that want structure: one JSON document on stdout, and an error
//! as JSON on stderr with its class and, where there is one, the command
//! to run next. Exit codes are the same as without `--json`.

use serde_json::{Value, json};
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

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(bytes)))
}

#[test]
fn status_lists_open_proposals_and_files_not_as_approved() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n"), ("b.md", "bee\n")]);
    let p = proposed(ws.path(), "Fix A\nfully", &[("a.md", "two\n")]);
    std::fs::remove_file(ws.path().join("b.md")).unwrap();
    let out = teeka(ws.path(), &["status", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        parsed(&out.stdout),
        json!({
            "proposals": [{"id": p.to_string(), "intent": "Fix A\nfully"}],
            "files": [{"path": "b.md", "state": "missing"}],
        })
    );
}

#[test]
fn show_gives_the_intent_each_file_and_its_diff() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let late = proposed(ws.path(), "Fix A", &[("a.md", "two\n"), ("b.md", "bee\n")]);
    let early = proposed(ws.path(), "Early", &[("a.md", "early\n")]);
    workspace::approve(ws.path(), early).unwrap();
    let out = teeka(ws.path(), &["show", "--json", &late.to_string()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    // What approving would refuse is in the document, not a stderr line.
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(
        parsed(&out.stdout),
        json!({
            "proposal": late.to_string(),
            "intent": "Fix A",
            // Each diff is against the approved text, now `early`.
            "files": [
                {"path": "a.md", "kind": "changed",
                 "diff": "--- a/a.md\n+++ b/a.md\n@@ -1 +1 @@\n-early\n+two\n"},
                {"path": "b.md", "kind": "added",
                 "diff": "--- /dev/null\n+++ b/b.md\n@@ -0,0 +1 @@\n+bee\n"},
            ],
            "approved_since": ["a.md"],
        })
    );
}

#[test]
fn check_gives_each_finding_and_fails_on_a_broken_one() {
    let ws = tempfile::tempdir().unwrap();
    approved(
        ws.path(),
        &[
            ("a.md", "See [b](b.md) and [c](c.md).\n"),
            ("b.md", "# B\n"),
        ],
    );
    let out = teeka(ws.path(), &["check", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        parsed(&out.stdout),
        json!({
            "findings": [{
                "note": "a.md", "line": 1, "problem": "missing", "breaks": true,
                "reference": "c.md", "detail": "",
            }],
            "unchecked": [],
            "unreadable_flags": [],
        })
    );
}

#[test]
fn a_clean_check_is_an_empty_report() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "See [a](a.md).\n")]);
    let out = teeka(ws.path(), &["check", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        parsed(&out.stdout),
        json!({"findings": [], "unchecked": [], "unreadable_flags": []})
    );
}

#[test]
fn an_unknown_proposal_is_not_found_and_names_what_to_run() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let out = teeka(ws.path(), &["show", "p9", "--json"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(out.stdout, b"");
    assert_eq!(
        parsed(&out.stderr),
        json!({"error": {
            "class": "not_found",
            "message": "no open proposal p9",
            "next": "teeka status",
        }})
    );
}

#[test]
fn a_file_the_proposal_does_not_change_is_not_found() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Fix A", &[("a.md", "two\n")]);
    let out = teeka(ws.path(), &["show", "--json", &p.to_string(), "z.md"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(
        parsed(&out.stderr),
        json!({"error": {
            "class": "not_found",
            "message": format!("{p} does not change z.md"),
            "next": format!("teeka show {p}"),
        }})
    );
}

#[test]
fn bad_usage_is_class_usage_and_exits_2() {
    let ws = tempfile::tempdir().unwrap();
    for args in [
        &["show", "nine", "--json"][..],
        // --json only where it is offered.
        &["approve", "p1", "--json"],
        &["status", "--json", "--json"],
        &["frobnicate", "--json"],
    ] {
        let out = teeka(ws.path(), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let err = parsed(&out.stderr);
        assert_eq!(err["error"]["class"], "usage", "{args:?}");
        assert!(err["error"]["message"].is_string(), "{args:?}");
        assert!(err["error"].get("next").is_none(), "{args:?}");
    }
}

#[test]
fn a_failure_is_class_failed_and_exits_5() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Fix A", &[("a.md", "two\n")]);
    std::fs::write(
        ws.path().join(format!(".teeka/proposals/{p}.md")),
        "not a proposal",
    )
    .unwrap();
    let out = teeka(ws.path(), &["show", "--json", &p.to_string()]);
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    assert_eq!(parsed(&out.stderr)["error"]["class"], "failed");
}

#[test]
fn json_may_come_first_but_is_never_taken_from_an_intent() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let out = teeka(ws.path(), &["--json", "status"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(parsed(&out.stdout), json!({"proposals": [], "files": []}));
    // After -m it is the intent, so propose runs and takes it as such.
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "two\n");
    let out = teeka(
        ws.path(),
        &["propose", "-m", "--json", from.path().to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        workspace::status(ws.path()).unwrap().proposals[0].1,
        "--json"
    );
}

#[cfg(unix)]
#[test]
fn a_reader_that_stops_early_does_not_make_teeka_panic() {
    use std::process::Stdio;
    let ws = tempfile::tempdir().unwrap();
    let long: String = (0..20_000).map(|n| format!("line {n}\n")).collect();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Long", &[("a.md", &long)]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_teeka"))
        // Plain text: the pipe is every command's, not only --json's.
        .args(["show", &p.to_string()])
        .current_dir(ws.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert_ne!(out.status.code(), Some(101), "{out:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("panicked"),
        "{out:?}"
    );
}

#[test]
fn every_usage_error_reads_as_one_with_or_without_json() {
    let ws = tempfile::tempdir().unwrap();
    let out = teeka(ws.path(), &["frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.starts_with("teeka: usage:\n"), "{err}");
}
