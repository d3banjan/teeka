//! `teeka check` in a workspace that sits inside a git repository, such
//! as a code repository whose notes a coding agent keeps with teeka: the
//! repository is a source for every note that no import copied in. A
//! cited path resolves at the repository's HEAD first, then as a file in
//! its working tree that git does not ignore; lines and quotes are read
//! from the working copy, so an edit counts before it is committed. A
//! cited file git ignores is a warning of its own.

use std::path::Path;
use std::process::Command;
use teeka_cli::check::{self, Problem};
use teeka_cli::{propose, workspace};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A git repository with `src/a.py` (3 lines) committed and `results/`
/// ignored. Returns it and its HEAD.
fn repo() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    write(repo.path(), "src/a.py", "one = 1\ntwo = 2\nthree = 3\n");
    write(repo.path(), ".gitignore", "results/\n.teeka/\n");
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-q", "-m", "first"]);
    let head = git(repo.path(), &["rev-parse", "HEAD"]).trim().to_string();
    (repo, head)
}

/// Approve `notes` into the workspace at `ws`.
fn notes(ws: &Path, notes: &[(&str, &str)]) {
    let from = tempfile::tempdir().unwrap();
    for (path, text) in notes {
        write(from.path(), path, text);
    }
    let p = propose::propose(ws, "notes", from.path()).unwrap().proposal;
    workspace::approve(ws, p).unwrap();
}

fn problems(ws: &Path) -> Vec<(String, usize, Problem, String)> {
    check::check(ws)
        .unwrap()
        .findings
        .into_iter()
        .map(|f| (f.note, f.line, f.problem, f.reference))
        .collect()
}

#[test]
fn a_cited_file_resolves_at_head() {
    let (repo, _) = repo();
    notes(
        repo.path(),
        &[(
            "why.md",
            "Set in `src/a.py:2`.\nNot past `src/a.py:40`.\nNor `src/gone.py`.\n",
        )],
    );
    assert_eq!(
        problems(repo.path()),
        [
            (
                "why.md".into(),
                2,
                Problem::LineOutOfRange,
                "src/a.py:40".into()
            ),
            ("why.md".into(), 3, Problem::Missing, "src/gone.py".into()),
        ]
    );
}

#[test]
fn an_uncommitted_file_counts_and_lines_are_read_from_the_working_copy() {
    let (repo, _) = repo();
    write(repo.path(), "src/new.py", "x = 1\n");
    // Edited, not committed: two lines left.
    write(repo.path(), "src/a.py", "one = 1\ntwo = 2\n");
    notes(
        repo.path(),
        &[(
            "why.md",
            "New in `src/new.py:1`.\nGone from `src/a.py:3`.\n",
        )],
    );
    assert_eq!(
        problems(repo.path()),
        [(
            "why.md".into(),
            2,
            Problem::LineOutOfRange,
            "src/a.py:3".into()
        )]
    );
}

#[test]
fn a_file_git_ignores_is_a_warning_of_its_own() {
    let (repo, _) = repo();
    write(repo.path(), "results/run.json", "{}\n");
    notes(
        repo.path(),
        &[("why.md", "Measured in `results/run.json`.\n")],
    );
    let found = problems(repo.path());
    assert_eq!(
        found,
        [(
            "why.md".into(),
            1,
            Problem::Ignored,
            "results/run.json".into()
        )]
    );
    assert!(!Problem::Ignored.breaks());
    assert_eq!(Problem::Ignored.key(), "ignored");
}

#[test]
fn a_workspace_in_a_subfolder_cites_from_its_place_in_the_repository() {
    let (repo, _) = repo();
    let ws = repo.path().join("notes");
    std::fs::create_dir(&ws).unwrap();
    notes(
        &ws,
        &[(
            "why.md",
            "See [a](../src/a.py#L2), [root](/src/a.py) and `src/a.py:2`.\n",
        )],
    );
    assert_eq!(problems(&ws), []);
}

#[test]
fn commits_are_checked_against_the_repository() {
    let (repo, head) = repo();
    git(
        repo.path(),
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    let url = "https://github.com/o/r/commit";
    notes(
        repo.path(),
        &[(
            "why.md",
            &format!(
                "Since [this]({url}/{}).\nNot [that]({url}/deadbeef1).\n",
                &head[..8]
            ),
        )],
    );
    assert_eq!(
        problems(repo.path()),
        [(
            "why.md".into(),
            2,
            Problem::UnknownCommit,
            format!("{url}/deadbeef1")
        )]
    );
}

#[test]
fn the_cli_passes_with_only_an_ignored_file_cited() {
    let (repo, _) = repo();
    write(repo.path(), "results/run.json", "{}\n");
    notes(
        repo.path(),
        &[("why.md", "Measured in `results/run.json`.\n")],
    );
    let out = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(["check"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "why.md:1: warning: ignored by git: results/run.json \
         (results/run.json is ignored by git: it can be read, not verified)\n"
    );
}

#[test]
fn a_staged_new_file_is_checked_like_any_other() {
    let (repo, _) = repo();
    write(repo.path(), "src/new.py", "x = 1\n");
    git(repo.path(), &["add", "src/new.py"]);
    notes(
        repo.path(),
        &[("why.md", "See `src/new.py:1`.\nNot `src/new.py:9`.\n")],
    );
    assert_eq!(
        problems(repo.path()),
        [(
            "why.md".into(),
            2,
            Problem::LineOutOfRange,
            "src/new.py:9".into()
        )]
    );
}

#[cfg(unix)]
#[test]
fn a_folder_turned_into_a_symlink_is_not_read_through() {
    let (repo, _) = repo();
    let outside = tempfile::tempdir().unwrap();
    // Ten lines, where the committed `src/a.py` has three.
    write(outside.path(), "a.py", &"x\n".repeat(10));
    std::fs::remove_dir_all(repo.path().join("src")).unwrap();
    std::os::unix::fs::symlink(outside.path(), repo.path().join("src")).unwrap();
    notes(repo.path(), &[("why.md", "See `src/a.py:9`.\n")]);
    // Not read through the link: its lines come from HEAD (three).
    assert_eq!(
        problems(repo.path()),
        [(
            "why.md".into(),
            1,
            Problem::LineOutOfRange,
            "src/a.py:9".into()
        )]
    );
}

#[test]
fn a_bare_file_name_is_checked_once_found_at_head() {
    let (repo, _) = repo();
    notes(repo.path(), &[("why.md", "See `a.py:9`.\n")]);
    assert_eq!(
        problems(repo.path()),
        [("why.md".into(), 1, Problem::LineOutOfRange, "a.py:9".into())]
    );
}

#[cfg(unix)]
#[test]
fn a_committed_symlink_replaced_by_a_file_is_checked_as_the_file() {
    let (repo, _) = repo();
    std::os::unix::fs::symlink("a.py", repo.path().join("src/b.py")).unwrap();
    git(repo.path(), &["add", "src/b.py"]);
    git(repo.path(), &["commit", "-q", "-m", "link"]);
    std::fs::remove_file(repo.path().join("src/b.py")).unwrap();
    write(repo.path(), "src/b.py", "only\n");
    notes(repo.path(), &[("why.md", "See `src/b.py:5`.\n")]);
    assert_eq!(
        problems(repo.path()),
        [(
            "why.md".into(),
            1,
            Problem::LineOutOfRange,
            "src/b.py:5".into()
        )]
    );
}

#[test]
fn an_empty_folder_git_does_not_ignore_is_not_an_ignored_file() {
    let (repo, _) = repo();
    std::fs::create_dir(repo.path().join("empty")).unwrap();
    notes(
        repo.path(),
        &[("why.md", "```py quote=empty/\nx = 1\n```\n")],
    );
    let found = problems(repo.path());
    assert!(
        !found.is_empty() && found.iter().all(|f| f.2 != Problem::Ignored),
        "{found:?}"
    );
}
