//! The shapes a real notes repository holds: dotfiles, JSON records
//! without a final newline, a large tab-separated manifest, deep paths, an
//! escaped copy of another repo's AGENTS.md next to this repo's own. Each must survive
//! `import` and `propose` byte for byte, read-only once approved.

use std::path::Path;
use std::process::Command;
use teeka_cli::import::{self, ImportId};
use teeka_cli::{propose, workspace};

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// Path and exact bytes of each odd file.
fn shapes() -> Vec<(&'static str, String)> {
    let manifest: String = (0..3000)
        .map(|i| format!("copy\tnotes/runs/r{i}/record.json\texperiment record\n"))
        .collect();
    vec![
        (
            "AGENTS.md",
            "# Agents\n\nnotes/ holds read-only records.\n".into(),
        ),
        (
            "notes/AGENTS.upstream.md",
            "# AGENTS.md\n\nRun `make sync` before pushing.\n".into(),
        ),
        ("notes/.lintignore", "*\n".into()),
        ("notes/log/.drift.md", "# Drift\n".into()),
        (
            "notes/runs/r10_sweep_v1/record.json",
            "{\n  \"id\": \"r10\",\n  \"checksum\": \"ab12\"\n}".into(),
        ),
        (
            "notes/status/drafts/draft-a.yaml",
            "status: draft\nmacros: [values, tables]\n".into(),
        ),
        ("tools/list.tsv", manifest),
        (
            "tools/sort.py",
            "#!/usr/bin/env python3\nprint('dry run')\n".into(),
        ),
        (
            "notes/docs/plans/a/sub/deeper/2026-05-21-gate.md",
            "Δ +6.95, R₁ at 1,600 lines\n".into(),
        ),
    ]
}

fn write_all(dir: &Path) {
    for (path, text) in shapes() {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}

fn assert_written(ws: &Path, under: &str) {
    for (path, text) in shapes() {
        let file = ws.join(under).join(path);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{path}");
        assert!(
            std::fs::metadata(&file).unwrap().permissions().readonly(),
            "{path}"
        );
    }
}

#[test]
fn import_copies_every_shape_byte_for_byte() {
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write_all(src.path());
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "notes"]);
    let ws = tempfile::tempdir().unwrap();

    import::plan(ws.path(), src.path(), Path::new("notes-repo")).unwrap();
    // Only .md is copy by default; the notes repo copies its records too.
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("cite\ttools/list.tsv"), "{text}");
    assert!(text.contains("cite\tnotes/.lintignore"), "{text}");
    assert!(text.contains("copy\tnotes/log/.drift.md"), "{text}");
    let settled: String = text
        .lines()
        .map(|l| match l.strip_prefix("cite\t") {
            Some(rest) => format!("copy\t{rest}\n"),
            None => format!("{l}\n"),
        })
        .collect();
    std::fs::write(&file, settled).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();

    let done = import::apply(ws.path(), &plan).unwrap();
    assert_eq!(done.copied, shapes().len());
    workspace::approve(ws.path(), done.proposal).unwrap();
    assert_written(ws.path(), "notes-repo");
    assert!(workspace::status(ws.path()).unwrap().files.is_empty());
}

#[test]
fn propose_adds_and_edits_every_shape_byte_for_byte() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write_all(from.path());
    let done = propose::propose(ws.path(), "notes", from.path()).unwrap();
    assert_eq!(done.added.len(), shapes().len());
    workspace::approve(ws.path(), done.proposal).unwrap();
    assert_written(ws.path(), "");

    // An edit to a JSON record that ends without a newline keeps it so.
    let next = tempfile::tempdir().unwrap();
    write_all(next.path());
    let record = "notes/runs/r10_sweep_v1/record.json";
    let edited = "{\n  \"id\": \"r10\",\n  \"checksum\": \"cd34\"\n}";
    std::fs::write(next.path().join(record), edited).unwrap();
    let done = propose::propose(ws.path(), "fix a record", next.path()).unwrap();
    assert_eq!(done.changed, [record]);
    assert!(done.added.is_empty());
    workspace::approve(ws.path(), done.proposal).unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.path().join(record)).unwrap(),
        edited
    );
}
