//! `teeka show PROPOSAL [PATH]`: what a proposal would change, read before
//! approving it: its intent, its files, and a unified diff of each against
//! the approved text.

use std::path::Path;
use std::process::Command;
use teeka_cli::edit::{Target, edit};
use teeka_cli::show::{Kind, show};
use teeka_cli::{propose, workspace};
use teeka_store::ProposalId;

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Propose `files` as one proposal; returns it.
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

fn saves(text: &'static str) -> impl FnOnce(&Path) -> Result<(), String> {
    move |file: &Path| std::fs::write(file, text).map_err(|e| e.to_string())
}

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";

#[test]
fn a_changed_file_shows_as_a_unified_diff_with_three_lines_of_context() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", TEN)]);
    let p = proposed(
        ws.path(),
        "Change two lines",
        &[("a.md", "1\n2\n3\n4\nfive\n6\n7\n8\n9\nten\n")],
    );
    let shown = show(ws.path(), p, None).unwrap();
    assert_eq!(shown.intent, "Change two lines");
    assert!(shown.approved_since.is_empty());
    assert_eq!(shown.files.len(), 1);
    assert_eq!(shown.files[0].path, "a.md");
    assert_eq!(shown.files[0].kind, Kind::Changed);
    assert_eq!(
        shown.files[0].diff,
        "--- a/a.md\n+++ b/a.md\n\
         @@ -2,9 +2,9 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n 9\n-10\n+ten\n"
    );
}

#[test]
fn changes_far_apart_get_hunks_of_their_own() {
    let ws = tempfile::tempdir().unwrap();
    let long: String = (1..=20).map(|n| format!("{n}\n")).collect();
    approved(ws.path(), &[("a.md", &long)]);
    let edited = long
        .replacen("2\n", "two\n", 1)
        .replace("19\n", "nineteen\n");
    let p = proposed(ws.path(), "why", &[("a.md", &edited)]);
    let diff = &show(ws.path(), p, None).unwrap().files[0].diff;
    assert_eq!(
        diff,
        "--- a/a.md\n+++ b/a.md\n\
         @@ -1,5 +1,5 @@\n 1\n-2\n+two\n 3\n 4\n 5\n\
         @@ -16,5 +16,5 @@\n 16\n 17\n 18\n-19\n+nineteen\n 20\n"
    );
}

#[test]
fn a_new_file_shows_against_nothing() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(ws.path(), "Add B", &[("notes/b.md", "# B\n\nbee\n")]);
    let shown = show(ws.path(), p, None).unwrap();
    assert_eq!(shown.files[0].kind, Kind::Added);
    assert_eq!(
        shown.files[0].diff,
        "--- /dev/null\n+++ b/notes/b.md\n@@ -0,0 +1,3 @@\n+# B\n+\n+bee\n"
    );
}

#[test]
fn a_missing_final_newline_is_marked_as_git_marks_it() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\ntwo")]);
    let p = proposed(ws.path(), "why", &[("a.md", "one\ntwo\n")]);
    assert_eq!(
        show(ws.path(), p, None).unwrap().files[0].diff,
        "--- a/a.md\n+++ b/a.md\n@@ -1,2 +1,2 @@\n one\n-two\n\\ No newline at end of file\n+two\n"
    );
}

#[test]
fn every_file_is_shown_in_path_order_or_just_the_one_asked_for() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("b.md", "bee\n"), ("c.md", "sea\n")]);
    let p = proposed(
        ws.path(),
        "Three files",
        &[("c.md", "see\n"), ("a.md", "ay\n"), ("b.md", "be\n")],
    );
    let shown = show(ws.path(), p, None).unwrap();
    let files: Vec<(&str, Kind)> = shown
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.kind))
        .collect();
    assert_eq!(
        files,
        [
            ("a.md", Kind::Added),
            ("b.md", Kind::Changed),
            ("c.md", Kind::Changed)
        ]
    );
    let one = show(ws.path(), p, Some("./b.md")).unwrap();
    assert_eq!(one.files.len(), 1);
    assert_eq!(one.files[0].path, "b.md");
    let err = show(ws.path(), p, Some("d.md")).unwrap_err();
    assert!(err.message.contains("p2 does not change d.md"), "{err}");
}

#[test]
fn several_edits_to_one_file_show_as_one_diff() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = edit(ws.path(), Target::New("why"), "a.md", saves("two\n"))
        .unwrap()
        .proposal
        .unwrap();
    edit(ws.path(), Target::Open(p), "a.md", saves("three\n")).unwrap();
    assert_eq!(
        show(ws.path(), p, None).unwrap().files[0].diff,
        "--- a/a.md\n+++ b/a.md\n@@ -1 +1 @@\n-one\n+three\n"
    );
}

#[test]
fn a_file_approved_since_the_proposal_opened_is_named() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n"), ("b.md", "bee\n")]);
    let late = proposed(ws.path(), "Late", &[("a.md", "late\n"), ("b.md", "be\n")]);
    let early = proposed(ws.path(), "Early", &[("a.md", "early\n")]);
    workspace::approve(ws.path(), early).unwrap();
    let shown = show(ws.path(), late, None).unwrap();
    assert_eq!(shown.approved_since, ["a.md"]);
    // Shown for one file too: approve refuses the whole proposal.
    let one = show(ws.path(), late, Some("b.md")).unwrap();
    assert_eq!(one.approved_since, ["a.md"]);
}

#[test]
fn a_proposal_that_is_not_open_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let err = show(ws.path(), ProposalId(1), None).unwrap_err();
    assert!(err.message.contains("p1"), "{err}");
}

fn teeka(ws: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(ws)
        .output()
        .unwrap()
}

#[test]
fn the_cli_prints_the_intent_the_files_then_each_diff() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let p = proposed(
        ws.path(),
        "Fix A\nand add B",
        &[("a.md", "two\n"), ("b.md", "bee\n")],
    );
    let out = teeka(ws.path(), &["show", &p.to_string()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "p2: Fix A\\nand add B\n\
         a.md\tchanged\n\
         b.md\tnew\n\
         \n\
         --- a/a.md\n+++ b/a.md\n@@ -1 +1 @@\n-one\n+two\n\
         --- /dev/null\n+++ b/b.md\n@@ -0,0 +1 @@\n+bee\n"
    );
    let out = teeka(ws.path(), &["show", "p2", "b.md"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "p2: Fix A\\nand add B\nb.md\tnew\n\n--- /dev/null\n+++ b/b.md\n@@ -0,0 +1 @@\n+bee\n"
    );
}

#[test]
fn the_cli_warns_when_approve_would_refuse() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    let late = proposed(ws.path(), "Late", &[("a.md", "late\n")]);
    let early = proposed(ws.path(), "Early", &[("a.md", "early\n")]);
    workspace::approve(ws.path(), early).unwrap();
    let out = teeka(ws.path(), &["show", &late.to_string()]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "teeka: a.md was approved by another proposal since {late} was opened; \
             approving {late} will be refused\n"
        )
    );
}

#[test]
fn terminal_controls_in_a_proposal_cannot_hide_what_it_changes() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "one\n")]);
    // A tool's output that would clear the screen, overwrite its own
    // line, and reverse the rest of a line.
    let p = proposed(
        ws.path(),
        "why",
        &[("a.md", "\u{1b}[2Jtwo\rone\tok\n\u{202e}evil\n")],
    );
    assert_eq!(
        show(ws.path(), p, None).unwrap().files[0].diff,
        "--- a/a.md\n+++ b/a.md\n@@ -1 +1,2 @@\n-one\n\
         +\\u{1b}[2Jtwo\\u{d}one\tok\n+\\u{202e}evil\n"
    );
}

#[test]
fn a_change_that_prints_as_nothing_is_still_seen() {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("a.md", "pay 100 to bob\n")]);
    let p = proposed(
        ws.path(),
        "why",
        &[("a.md", "pay 100\u{200b} to bob\u{feff}\u{fe0f}\n")],
    );
    assert!(
        show(ws.path(), p, None).unwrap().files[0]
            .diff
            .contains("+pay 100\\u{200b} to bob\\u{feff}\\u{fe0f}\n")
    );
}
