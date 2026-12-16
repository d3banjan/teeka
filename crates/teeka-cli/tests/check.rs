//! `teeka check`: every citation in the approved notes, checked against
//! the workspace and, for imported notes, against the source repository
//! at the commit they were imported from. Read-only, no models. A citation
//! is a Markdown link, a wikilink, inline code that is wholly a
//! path (with optional lines), a link to a commit of the source, or a
//! fenced block that names the file it quotes (` ```py quote=a.py `).
//! Paths in prose are read;
//! hashes only as commit links.

use std::path::Path;
use std::process::Command;
use teeka_cli::check::{self, Problem};
use teeka_cli::import::{self, ImportId};
use teeka_cli::workspace;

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

const CODE: &str = "def area(r):\n    return 3.14 * r * r\n\ndef unused():\n    pass\n";

/// The remote every test source has, as commit links name it.
const REMOTE: &str = "https://github.com/o/r";

/// A source repository with `notes`, plus `src/geometry.py` (cited, not
/// copied), imported into `research/` and approved. Its remote is
/// [`REMOTE`]. Returns the workspace, the source and the import commit.
fn imported(notes: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir, String) {
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    git(
        src.path(),
        &["remote", "add", "origin", &format!("{REMOTE}.git")],
    );
    write(src.path(), "src/geometry.py", CODE);
    write(src.path(), "docs/other.md", "# Other\n");
    for (path, text) in notes {
        write(src.path(), path, text);
    }
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    let commit = git(src.path(), &["rev-parse", "HEAD"]).trim().to_string();
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src.path(), Path::new("research")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    workspace::approve(ws.path(), done.proposal).unwrap();
    (ws, src, commit)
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
fn a_workspace_whose_references_all_resolve_has_no_problems() {
    let note = "# Plan\n\nSee [the other note](other.md) and `src/geometry.py`.\n\
                The area is in `../src/geometry.py:2`, and [[other]] says more.\n\
                Upstream: https://example.org/x/missing.py\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_link_to_a_note_that_is_not_there_is_missing() {
    let (ws, _src, _) = imported(&[(
        "docs/plan.md",
        "# Plan\n\nIntro.\n\nSee [gone](gone.md) and [[nowhere]].\n",
    )]);
    assert_eq!(
        problems(ws.path()),
        [
            (
                "research/docs/plan.md".into(),
                5,
                Problem::Missing,
                "gone.md".into()
            ),
            (
                "research/docs/plan.md".into(),
                5,
                Problem::Missing,
                "nowhere".into()
            ),
        ]
    );
}

#[test]
fn absolute_paths_and_links_out_of_the_workspace_are_flagged() {
    let (ws, _src, _) = imported(&[(
        "docs/plan.md",
        "[mine](/home/someone/notes/a.md) and [up](../../../../outside.md)\n",
    )]);
    let got: Vec<Problem> = problems(ws.path()).into_iter().map(|p| p.2).collect();
    assert_eq!(got, [Problem::Absolute, Problem::Outside]);
}

#[test]
fn a_cited_file_the_source_never_had_is_missing() {
    let (ws, _src, _) = imported(&[(
        "docs/plan.md",
        "Uses `src/geometry.py` and `src/topology.py`.\n",
    )]);
    assert_eq!(
        problems(ws.path()),
        [(
            "research/docs/plan.md".into(),
            1,
            Problem::Missing,
            "src/topology.py".into()
        )]
    );
}

#[test]
fn a_line_past_the_end_of_its_file_is_out_of_range() {
    let (ws, _src, _) = imported(&[(
        "docs/plan.md",
        "Area at `src/geometry.py:2`, helper at `src/geometry.py:40-42`.\n",
    )]);
    assert_eq!(
        problems(ws.path()),
        [(
            "research/docs/plan.md".into(),
            1,
            Problem::LineOutOfRange,
            "src/geometry.py:40-42".into()
        )]
    );
}

#[test]
fn a_commit_the_source_does_not_know_is_flagged() {
    let (ws, src, commit) = imported(&[("docs/plan.md", "placeholder\n")]);
    let short = &commit[..9];
    // A second import of a note linking one real and one made-up commit
    // of its source, a commit of another repository, and a bare hash.
    write(
        src.path(),
        "docs/log.md",
        &format!(
            "Fixed in [{short}]({REMOTE}/commit/{short}); reverted in \
             [abc](https://GitHub.com/o/r/commit/abc1234def#diff).\n\
             Upstream [x](https://github.com/x/y/commit/abc1234def), \
             session `abc1234def`.\n"
        ),
    );
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "log"]);
    import::plan(ws.path(), src.path(), Path::new("again")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(2)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    workspace::approve(ws.path(), done.proposal).unwrap();
    let got: Vec<_> = problems(ws.path())
        .into_iter()
        .filter(|p| p.0 == "again/docs/log.md")
        .collect();
    assert_eq!(
        got,
        [(
            "again/docs/log.md".into(),
            1,
            Problem::UnknownCommit,
            "https://GitHub.com/o/r/commit/abc1234def#diff".into()
        )]
    );
}

#[test]
fn a_cited_file_changed_in_the_source_since_the_import_is_flagged() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Area in `src/geometry.py`.\n")]);
    assert_eq!(problems(ws.path()), []);
    write(
        src.path(),
        "src/geometry.py",
        "def area(r):\n    return 3.1416 * r * r\n",
    );
    git(src.path(), &["commit", "-q", "-am", "pi"]);
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].problem, Problem::Changed);
    assert_eq!(found[0].reference, "src/geometry.py");
    assert!(!found[0].problem.breaks());
}

#[test]
fn a_quoted_block_that_no_longer_matches_its_file_is_drifted() {
    let note = "From the code:\n\n```python quote=src/geometry.py\ndef area(r):\n    return 3.0 * r * r\n```\n\n\
                And:\n\n```python quote=src/geometry.py\ndef unused():\n    pass\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::DriftedQuote);
    assert_eq!(found[0].line, 3);
    assert_eq!(found[0].detail, "1 of 2 lines found in src/geometry.py");
}

#[test]
fn references_inside_code_blocks_are_not_read_as_citations() {
    let note = "Example:\n\n```text\nsee missing/file.py and [x](gone.md)\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn notes_added_by_propose_are_checked_against_the_workspace() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "a.md", "See [b](b.md) and [c](c.md).\n");
    write(from.path(), "b.md", "# B\n");
    let p = teeka_cli::propose::propose(ws.path(), "notes", from.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();
    assert_eq!(
        problems(ws.path()),
        [("a.md".into(), 1, Problem::Missing, "c.md".into())]
    );
}

#[test]
fn the_command_prints_one_line_per_problem_and_fails() {
    let (ws, _src, _) = imported(&[("docs/plan.md", "Intro.\nSee [gone](gone.md).\n")]);
    let out = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .arg("check")
        .current_dir(ws.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "research/docs/plan.md:2: missing: gone.md\n"
    );
}

/// Imports `notes` like `imported`, with `extra` files in the source
/// that are not notes.
fn imported_with(
    notes: &[(&str, &str)],
    extra: &[(&str, &str)],
) -> (tempfile::TempDir, tempfile::TempDir, String) {
    let mut all: Vec<(&str, &str)> = extra.to_vec();
    all.extend_from_slice(notes);
    imported(&all)
}

fn breaking(ws: &Path) -> Vec<(String, usize, Problem, String)> {
    problems(ws).into_iter().filter(|p| p.2.breaks()).collect()
}

#[test]
fn a_source_that_cannot_be_read_leaves_its_citations_unchecked() {
    let (ws, src, _) = imported(&[(
        "docs/plan.md",
        "Uses `src/geometry.py` and `src/topology.py`, see [other](other.md).\n",
    )]);
    let src_path = src.path().to_path_buf();
    drop(src);
    assert!(!src_path.exists());
    let report = check::check(ws.path()).unwrap();
    assert_eq!(report.findings, []);
    assert_eq!(report.unchecked, [src_path.display().to_string()]);
}

#[test]
fn an_unchecked_source_is_not_a_pass_but_a_broken_citation_still_exits_1() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py`.\n")]);
    let src_path = src.path().to_path_buf();
    drop(src);
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_teeka"))
            .arg("check")
            .current_dir(ws.path())
            .output()
            .unwrap()
    };
    let unread = format!(
        "teeka: source {} could not be read; references into it were not checked\n",
        src_path.display()
    );
    // Nothing found, but the source's citations went unchecked: not 0.
    let out = check();
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    assert_eq!(out.stdout, b"");
    assert_eq!(String::from_utf8_lossy(&out.stderr), unread);
    // A note of the workspace's own, which the check can still answer,
    // with a broken citation: 1 says what to fix, and the source is
    // still named.
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "mine.md", "See [gone](gone.md).\n");
    let p = teeka_cli::propose::propose(ws.path(), "Mine", from.path())
        .unwrap()
        .proposal;
    workspace::approve(ws.path(), p).unwrap();
    let out = check();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "mine.md:1: missing: gone.md\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), unread);
}

#[test]
fn an_unreadable_flag_with_an_unchecked_source_exits_1_in_both_forms() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py`.\n")]);
    let src_path = src.path().to_path_buf();
    drop(src);
    let flags = ws.path().join(".teeka/flags");
    std::fs::create_dir_all(&flags).unwrap();
    std::fs::write(flags.join("f0123456789.json"), "garbage").unwrap();
    let check = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_teeka"))
            .arg("check")
            .args(args)
            .current_dir(ws.path())
            .output()
            .unwrap()
    };
    // The unreadable flag may have been a blocker: 1, and both are named.
    let out = check(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "teeka: flag file .teeka/flags/f0123456789.json could not be read; left out\n\
             teeka: source {} could not be read; references into it were not checked\n",
            src_path.display()
        )
    );
    // With --json the report on stdout lists both, and stderr is not a
    // second account that disagrees with the exit code.
    let out = check(&["--json"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["unreadable_flags"],
        serde_json::json!([".teeka/flags/f0123456789.json"])
    );
    assert_eq!(
        report["unchecked"],
        serde_json::json!([src_path.display().to_string()])
    );
}

#[test]
fn a_newer_plan_that_was_never_applied_does_not_change_the_answer() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py:2`.\n")]);
    std::fs::remove_file(src.path().join("src/geometry.py")).unwrap();
    git(src.path(), &["commit", "-q", "-am", "drop geometry"]);
    import::plan(ws.path(), src.path(), Path::new("research")).unwrap();
    assert_eq!(breaking(ws.path()), []);
    // The file is gone at the source's HEAD: a warning, not a failure.
    let got: Vec<Problem> = problems(ws.path()).into_iter().map(|p| p.2).collect();
    assert_eq!(got, [Problem::Deleted]);
}

#[test]
fn a_bare_name_that_several_files_share_gives_the_same_answer_every_run() {
    let long = "x = 1\n".repeat(60);
    let (ws, _src, _) = imported_with(
        &[("docs/plan.md", "Helper at `util.py:50`.\n")],
        &[
            ("a/util.py", "x = 1\n"),
            ("b/util.py", &long),
            ("c/util.py", "x = 1\n"),
        ],
    );
    let first = problems(ws.path());
    assert_eq!(first, []);
    for _ in 0..5 {
        assert_eq!(problems(ws.path()), first);
    }
}

#[test]
fn a_block_that_names_no_file_is_not_a_quote() {
    // A plan block that says what to write looks like a drifted quote of
    // the file cited above it; only the author can say it quotes.
    let note = "Change `src/geometry.py` to:\n\n\
                ```python\ndef area(r):\n    return 3.0 * r * r\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_quote_names_its_file_like_inline_code_and_the_file_is_checked() {
    let note = "```python quote=geometry.py:1-2\ndef area(r):\n    return 3.14 * r * r\n```\n\n\
                ```python quote=src/gone.py\nx = 1\n```\n\n\
                ```python quote=src/geometry.py\nx = 1\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<(usize, Problem, String)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.1, p.2, p.3))
        .collect();
    // A block that says what it quotes drifts even when no line is left.
    assert_eq!(
        got,
        [
            (6, Problem::Missing, "src/gone.py".into()),
            (10, Problem::DriftedQuote, "src/geometry.py".into()),
        ]
    );
}

#[test]
fn words_in_prose_and_code_that_is_not_a_citation_are_not_read() {
    let note = "Built on Node.js and D3.js; see util.py.\n\
                The committee met; checksum 0a1b2c3d4e5f.\n\
                Shell `[[ -f x ]]`, index `a[i](x)`, call `np.mean`, id `550e8400-e29b-41d4`.\n\
                A list [[1, 2], [3, 4]] in prose.\n\
                Upstream [fix](https://example.org/o/r/commit/abc1234def5).\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn links_are_read_the_way_markdown_reads_them() {
    let note = "[a](my%20note.md), [b](<other.md>), [c](other.md?x=1), \
                [[Other]], [[docs/other]], [d](./other.md#intro).\n\
                | [[other\\|alias]] | x |\n| --- | --- |\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note), ("docs/my note.md", "# Mine\n")]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn line_numbers_on_links_are_checked_and_line_zero_means_the_whole_file() {
    let note = "[area](../src/geometry.py#L999) and `src/geometry.py:0` \
                and `src/geometry.py:2:5`.\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<(Problem, String)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.2, p.3))
        .collect();
    assert_eq!(
        got,
        [(Problem::LineOutOfRange, "../src/geometry.py#L999".into()),]
    );
}

#[test]
fn a_quote_with_lines_is_matched_against_those_lines_only() {
    // Line 2 of src/geometry.py is the return; line 5 is `pass`.
    let note = "~~~python linenos quote=src/geometry.py:2\n    return 3.14 * r * r\n~~~\n\n\
                ~~~python quote=src/geometry.py#L1-L2 linenos\n    pass\n~~~\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<(usize, Problem)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.1, p.2))
        .collect();
    assert_eq!(got, [(5, Problem::DriftedQuote)]);
}

#[test]
fn a_quote_must_name_a_file_on_this_workspace() {
    let note = "```py quote=/home/someone/a.py\nx = 1\n```\n\n\
                ```py quote=src/\nx = 1\n```\n\n\
                ```py quote=src\nx = 1\n```\n\n\
                ```py quote=https://example.org/a.py\nx = 1\n```\n\n\
                ```py quote=:3\nx = 1\n```\n\n\
                ```py,quote=src/gone.py\nx = 1\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<(usize, Problem)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.1, p.2))
        .collect();
    // `src` without the slash is the folder too.
    assert_eq!(
        got,
        [
            (1, Problem::Absolute),
            (5, Problem::Missing),
            (9, Problem::Missing),
            (17, Problem::Missing),
            (21, Problem::Missing)
        ]
    );
}

#[test]
fn lines_and_quotes_of_workspace_notes_are_checked_too() {
    let note = "See `other.md:99`, and:\n\n```md quote=other.md\n# Other\nNot in it.\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<Problem> = problems(ws.path()).into_iter().map(|p| p.2).collect();
    assert_eq!(got, [Problem::LineOutOfRange, Problem::DriftedQuote]);
}

#[test]
fn a_renamed_source_file_counts_as_deleted() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Area in `src/geometry.py`.\n")]);
    git(src.path(), &["mv", "src/geometry.py", "src/geo.py"]);
    git(src.path(), &["commit", "-q", "-m", "rename"]);
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Deleted);
    assert_eq!(found[0].problem.key(), "deleted");
    assert!(!found[0].problem.breaks());
}

#[test]
fn fences_close_only_on_their_own_kind() {
    let note = "```\n~~~\n[x](gone.md)\n```\n\n````\n```\n[y](gone.md)\n```\n````\n\n\
                [z](gone.md)\n\n```\n[w](gone.md) is never closed\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<usize> = problems(ws.path()).into_iter().map(|p| p.1).collect();
    assert_eq!(got, [12]);
}

#[test]
fn a_cited_file_only_in_the_source_working_tree_is_a_warning() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Numbers in `results/run1.csv`.\n")]);
    write(src.path(), ".gitignore", "results/\n");
    write(src.path(), "results/run1.csv", "a,b\n1,2\n");
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Untracked);
    assert!(!found[0].problem.breaks());
}

#[test]
fn warnings_alone_do_not_fail_the_command_and_say_they_are_warnings() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Area in `src/geometry.py`.\n")]);
    write(
        src.path(),
        "src/geometry.py",
        "def area(r):\n    return 0\n",
    );
    git(src.path(), &["commit", "-q", "-am", "zero"]);
    let out = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .arg("check")
        .current_dir(ws.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "research/docs/plan.md:1: warning: changed since import: src/geometry.py \
         (src/geometry.py differs from the import commit)\n"
    );
}

#[test]
fn paths_named_in_prose_are_read_and_hashes_are_not() {
    // A hash in prose is not a commit: session IDs and checksums look the
    // same. A path in prose is read, as it is how most notes cite.
    let note = "Area in src/geometry.py:40, notes in gone/file.md (see geometry.py).\n\
                Fixed in commit abc1234def; data at /home/someone/run.csv.\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<(usize, Problem, String)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.1, p.2, p.3))
        .collect();
    assert_eq!(
        got,
        [
            (1, Problem::LineOutOfRange, "src/geometry.py:40".into()),
            (1, Problem::Missing, "gone/file.md".into()),
            (2, Problem::Absolute, "/home/someone/run.csv".into()),
        ]
    );
}

#[test]
fn a_path_in_prose_split_by_an_escape_is_read_whole() {
    let (ws, _src, _) = imported(&[(
        "docs/plan.md",
        "Gone: docs/gone\\_file.md and docs/a\\_x/other.md here.\n",
    )]);
    let got: Vec<(Problem, String)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.2, p.3))
        .collect();
    assert_eq!(
        got,
        [
            (Problem::Missing, "docs/gone_file.md".into()),
            (Problem::Missing, "docs/a_x/other.md".into()),
        ]
    );
}

#[test]
fn a_note_proposed_later_into_an_import_folder_is_not_read_against_its_source() {
    let (ws, _src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py`.\n")]);
    // A folder mirrors the workspace: research/new.md lands beside the
    // imported notes.
    let from = tempfile::tempdir().unwrap();
    write(from.path(), "research/new.md", "Uses `src/geometry.py`.\n");
    let p = teeka_cli::propose::propose(ws.path(), "notes", from.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();
    let got: Vec<(String, Problem)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.0, p.2))
        .collect();
    assert_eq!(got, [("research/new.md".into(), Problem::Missing)]);
}

#[test]
fn a_later_plan_at_the_same_commit_does_not_change_which_notes_were_imported() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py:2`.\n")]);
    // Plan again at the same commit and mark the note `cite`: never
    // applied, so the approved import is unchanged.
    import::plan(ws.path(), src.path(), Path::new("research")).unwrap();
    let path = ws.path().join(".teeka/imports/i2.tsv");
    let text = std::fs::read_to_string(&path).unwrap();
    let text = text.replace("copy\tdocs/plan.md", "cite\tdocs/plan.md");
    std::fs::write(&path, text).unwrap();
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_link_from_the_root_is_resolved_like_any_other_path() {
    let note = "[other](/docs/../docs/other.md) and [up](/../outside.md)\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<Problem> = problems(ws.path()).into_iter().map(|p| p.2).collect();
    assert_eq!(got, [Problem::Outside]);
}

#[test]
fn a_partial_path_that_ends_exactly_one_file_is_found() {
    let note = "See `shapes/circle.py:2`, `shapes/square.py` and `lib/shapes/circle.py:9`.\n";
    let (ws, _src, _) = imported_with(
        &[("docs/plan.md", note)],
        &[("lib/shapes/circle.py", "r = 1\narea = 3.14\n")],
    );
    let got: Vec<(Problem, String)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.2, p.3))
        .collect();
    assert_eq!(
        got,
        [
            (Problem::Missing, "shapes/square.py".into()),
            (Problem::LineOutOfRange, "lib/shapes/circle.py:9".into()),
        ]
    );
}

/// Imports the git repository at `src` into `research/` and approves it.
fn import_repo(src: &Path) -> tempfile::TempDir {
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src, Path::new("research")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    workspace::approve(ws.path(), done.proposal).unwrap();
    ws
}

#[test]
fn a_partial_folder_path_that_ends_exactly_one_folder_is_found() {
    let (ws, _src, _) = imported_with(
        &[(
            "docs/plan.md",
            "Shapes live in `shapes/`, not `polygons/`.\n",
        )],
        &[("lib/shapes/circle.py", "r = 1\n")],
    );
    let got: Vec<String> = problems(ws.path()).into_iter().map(|p| p.3).collect();
    assert_eq!(got, ["polygons/"]);
}

#[test]
fn a_name_in_prose_that_the_source_once_had_is_missing() {
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write(src.path(), "results/old_run.json", "{}\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "run"]);
    git(src.path(), &["rm", "-q", "results/old_run.json"]);
    write(
        src.path(),
        "docs/plan.md",
        "Numbers from old_run.json, built on Node.js.\n",
    );
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "drop the run"]);
    let ws = import_repo(src.path());
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Missing);
    assert_eq!(found[0].reference, "old_run.json");
    assert_eq!(
        found[0].detail,
        "in the source's history, not at the import commit"
    );
}

#[test]
fn a_commit_link_is_checked_in_any_link_form_against_any_remote() {
    let note = "<https://github.com/o/r/commit/abc1234def>\n\n\
                [gl](https://gitlab.com/g/o/r/-/commit/bcd2345ef0.diff)\n";
    let (ws, src, _) = imported(&[("docs/plan.md", note)]);
    git(
        src.path(),
        &["remote", "add", "gl", "git@gitlab.com:g/o/r.git"],
    );
    let got: Vec<(usize, Problem)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.1, p.2))
        .collect();
    assert_eq!(
        got,
        [(1, Problem::UnknownCommit), (3, Problem::UnknownCommit)]
    );
}

#[test]
fn commit_links_are_not_checked_without_a_source_remote_to_match() {
    // A source with no remote: no link can be said to be into it.
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write(
        src.path(),
        "docs/plan.md",
        "[c](https://github.com/o/r/commit/abc1234def)\n",
    );
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    let ws = import_repo(src.path());
    assert_eq!(problems(ws.path()), []);
    // A note that came in by propose has no source at all.
    let from = tempfile::tempdir().unwrap();
    write(
        from.path(),
        "notes/new.md",
        "[c](https://github.com/o/r/commit/abc1234def)\n",
    );
    let p = teeka_cli::propose::propose(ws.path(), "notes", from.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_bare_hash_is_not_read_as_a_commit() {
    // Session IDs and model snapshot hashes look like commits; only a
    // link says which repository a commit is in.
    let note = "Session `72e6b23f`, snapshot `6d84c48581ece794365f2b8e9cfb043c68ade9c5`.\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn paths_in_indented_code_blocks_are_not_read() {
    let note = "Example:\n\n    see missing/file.py and gone/thing.md\n\nEnd.\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_note_from_a_folder_spelt_another_way_finds_its_neighbours() {
    // "café" in NFD: e + combining acute. teeka keeps the NFC name.
    let folder = "cafe\u{301}";
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write(src.path(), &format!("{folder}/helper.py"), "x = 1\n");
    write(
        src.path(),
        &format!("{folder}/plan.md"),
        "See [code](helper.py).\n",
    );
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    let ws = import_repo(src.path());
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn the_import_commit_and_its_history_stay_known_after_a_history_rewrite() {
    let (ws, src, commit) = imported(&[("docs/plan.md", "placeholder\n")]);
    let first = commit.clone();
    // A second import whose note cites the first commit...
    write(
        src.path(),
        "docs/log.md",
        &format!("Started at [{0}]({REMOTE}/commit/{0}).\n", &first[..10]),
    );
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "log"]);
    import::plan(ws.path(), src.path(), Path::new("again")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(2)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    workspace::approve(ws.path(), done.proposal).unwrap();
    // ...then every branch is replaced by unrelated history.
    let branch = git(src.path(), &["symbolic-ref", "--short", "HEAD"]);
    git(src.path(), &["checkout", "-q", "--orphan", "fresh"]);
    git(src.path(), &["commit", "-q", "-m", "fresh"]);
    git(src.path(), &["branch", "-q", "-D", branch.trim()]);
    let got: Vec<Problem> = problems(ws.path())
        .into_iter()
        .filter(|p| p.0.starts_with("again/"))
        .map(|p| p.2)
        .collect();
    assert_eq!(got, []);
}

#[test]
fn links_to_the_root_and_any_spelling_of_a_name_resolve() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    // The link spells "café" in NFD; teeka names the file in NFC.
    write(
        from.path(),
        "a.md",
        "[root](.), [top](/), [cafe](cafe\u{301}.md), [[Other.MD]].\n",
    );
    write(from.path(), "café.md", "# Café\n");
    write(from.path(), "Other.md", "# Other\n");
    let p = teeka_cli::propose::propose(ws.path(), "notes", from.path()).unwrap();
    workspace::approve(ws.path(), p.proposal).unwrap();
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn drifted_quotes_and_unknown_commits_are_warnings() {
    let note = "Fixed in [abc](https://github.com/o/r/commit/abc1234def). \
                From the code:\n\n\
                ```python quote=src/geometry.py\ndef area(r):\n    return 3.0 * r * r\n```\n";
    let (ws, _src, _) = imported(&[("docs/plan.md", note)]);
    let got: Vec<(Problem, bool)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.2, p.2.breaks()))
        .collect();
    assert_eq!(
        got,
        [
            (Problem::UnknownCommit, false),
            (Problem::DriftedQuote, false)
        ]
    );
    let out = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .arg("check")
        .current_dir(ws.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.lines().all(|l| l.contains(": warning: ")),
        "{stdout}"
    );
}

#[test]
fn links_with_any_uri_scheme_are_not_checked() {
    let (ws, _src, _) = imported(&[(
        "docs/plan.md",
        "[a](tel:12345) [b](data:text/plain;base64,AAAA) ![c](data:image/png;base64,AAAA)\n\
         [d](doi:10.1/x) [e](obsidian:open?x=1) [f](//example.org/x.md)\n",
    )]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_broken_plan_is_skipped_unless_an_import_rests_on_it() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py:2`.\n")]);
    import::plan(ws.path(), src.path(), Path::new("research")).unwrap();
    let plans = ws.path().join(".teeka/imports");
    std::fs::write(plans.join("i2.tsv"), "garbage\n").unwrap();
    assert_eq!(problems(ws.path()), []);
    std::fs::write(plans.join("i1.tsv"), "garbage\n").unwrap();
    let err = check::check(ws.path()).unwrap_err();
    assert!(err.message.contains("i1.tsv"), "{err}");
}

#[test]
fn a_file_committed_to_the_source_after_the_import_says_so() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Next: `src/later.py`.\n")]);
    write(src.path(), "src/later.py", "x = 1\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "later"]);
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::AddedLater);
    assert!(!found[0].problem.breaks());
}

#[test]
fn a_wikilink_finds_notes_with_any_note_extension() {
    let (ws, _src, _) = imported(&[
        ("docs/plan.md", "See [[thing]] and [[page]].\n"),
        ("docs/thing.markdown", "# Thing\n"),
        ("docs/page.mdx", "# Page\n"),
    ]);
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn lines_of_a_symlink_in_the_source_are_not_checked_against_its_target_path() {
    // `src/link.py` points at the five-line file; git stores only the
    // one-line target path.
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write(src.path(), "src/geometry.py", CODE);
    std::os::unix::fs::symlink("geometry.py", src.path().join("src/link.py")).unwrap();
    write(src.path(), "docs/plan.md", "Area at `src/link.py:4`.\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    let ws = import_repo(src.path());
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn an_import_whose_plan_is_gone_stops_the_check() {
    let (ws, _src, _) = imported(&[("docs/plan.md", "Uses `src/geometry.py:2`.\n")]);
    std::fs::remove_file(ws.path().join(".teeka/imports/i1.tsv")).unwrap();
    let err = check::check(ws.path()).unwrap_err();
    assert!(err.message.contains("i1"), "{err}");
}

#[test]
fn a_wikilink_names_a_note_or_a_file_by_its_whole_name() {
    // As in Obsidian: `[[geometry.py]]` is that file; `[[geometry]]` is a
    // note called geometry, which there is not.
    let (ws, _src, _) = imported(&[("docs/plan.md", "See [[geometry.py]] and [[geometry]].\n")]);
    let got: Vec<(Problem, String)> = problems(ws.path())
        .into_iter()
        .map(|p| (p.2, p.3))
        .collect();
    assert_eq!(got, [(Problem::Missing, "geometry".into())]);
}

#[test]
fn a_source_note_copied_by_an_import_is_not_read_as_an_import_record() {
    // The source itself was once an import: its own SOURCE.md is a note.
    let (ws, _src, _) = imported(&[
        ("docs/plan.md", "Uses `src/geometry.py:2`.\n"),
        (
            "docs/SOURCE.md",
            "# Source\n\nImported from elsewhere at commit `abc1234`, plan `i9`.\n",
        ),
    ]);
    assert_eq!(breaking(ws.path()), []);
}

#[test]
fn a_plan_never_applied_does_not_hide_an_import_record() {
    // An approved import into research/docs, whose plan is then lost, and
    // an unapplied plan into research that would copy docs/SOURCE.md.
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q"]);
    write(src.path(), "src/geometry.py", CODE);
    write(src.path(), "docs/SOURCE.md", "# Source\n");
    write(src.path(), "plan.md", "Uses `src/geometry.py:2`.\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src.path(), Path::new("research/docs")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    workspace::approve(ws.path(), done.proposal).unwrap();
    import::plan(ws.path(), src.path(), Path::new("research")).unwrap();
    std::fs::remove_file(ws.path().join(".teeka/imports/i1.tsv")).unwrap();
    let err = check::check(ws.path()).unwrap_err();
    assert!(err.message.contains("i1"), "{err}");
}

/// Commits each text in turn as `src/geometry.py`, then the findings for
/// a note citing `cite`.
fn after_commits(cite: &str, texts: &[&str]) -> Vec<check::Finding> {
    let note = format!("Area in `{cite}`.\n");
    let (ws, src, _) = imported(&[("docs/plan.md", note.as_str())]);
    for (i, text) in texts.iter().enumerate() {
        write(src.path(), "src/geometry.py", text);
        git(src.path(), &["commit", "-q", "-am", &format!("c{i}")]);
    }
    check::check(ws.path()).unwrap().findings
}

#[test]
fn cited_lines_left_alone_are_not_flagged_when_the_file_changes() {
    // A line appended below, then an edit to the function after them.
    let found = after_commits(
        "src/geometry.py:1-2",
        &[
            &format!("{CODE}\ndef extra():\n    pass\n"),
            "def area(r):\n    return 3.14 * r * r\n\ndef unused():\n    return None\n",
        ],
    );
    assert_eq!(found, []);
}

#[test]
fn cited_lines_pushed_down_are_moved_not_changed() {
    let found = after_commits("src/geometry.py:1-2", &[&format!("import math\n\n{CODE}")]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Moved);
    assert_eq!(
        found[0].detail,
        "lines 1-2 of src/geometry.py: now lines 3-4"
    );
    assert_eq!(found[0].problem.key(), "moved");
    assert!(!found[0].problem.breaks());
}

#[test]
fn cited_lines_edited_or_deleted_say_so() {
    let edited = after_commits(
        "src/geometry.py#L2",
        &["def area(r):\n    return 3.1416 * r * r\n\ndef unused():\n    pass\n"],
    );
    assert_eq!(edited.len(), 1, "{edited:?}");
    assert_eq!(edited[0].problem, Problem::Changed);
    assert!(
        edited[0]
            .detail
            .starts_with("line 2 of src/geometry.py: edited"),
        "{}",
        edited[0].detail
    );
    let deleted = after_commits(
        "src/geometry.py:4-5",
        &["def area(r):\n    return 3.14 * r * r\n"],
    );
    assert_eq!(deleted.len(), 1, "{deleted:?}");
    assert_eq!(deleted[0].problem, Problem::Changed);
    assert_eq!(deleted[0].detail, "lines 4-5 of src/geometry.py: deleted");
}

#[test]
fn cited_lines_are_followed_through_every_commit() {
    // Moved down, then a second copy of the function appears above them:
    // each commit alone tells the copies apart, the two ends alone do not.
    let moved = format!("import math\n\n{CODE}");
    let copied = format!("def area(r):\n    return 3.14 * r * r\n\n{moved}");
    let found = after_commits("src/geometry.py:1-2", &[&moved, &copied]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Moved);
    assert_eq!(
        found[0].detail,
        "lines 1-2 of src/geometry.py: now lines 6-7"
    );
}

#[test]
fn edits_not_committed_yet_are_seen() {
    let (ws, src, _) = imported(&[(
        "docs/plan.md",
        "Area in `src/geometry.py:1-2`; helper in `src/geometry.py:4-5`.\n",
    )]);
    write(
        src.path(),
        "src/geometry.py",
        "def area(r):\n    return 3.14 * r * r\n\ndef unused():\n    return None\n",
    );
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Changed);
    assert_eq!(found[0].reference, "src/geometry.py:4-5");
    std::fs::remove_file(src.path().join("src/geometry.py")).unwrap();
    let found = check::check(ws.path()).unwrap().findings;
    let got: Vec<Problem> = found.iter().map(|f| f.problem).collect();
    assert_eq!(got, [Problem::Deleted, Problem::Deleted], "{found:?}");
}

#[test]
fn text_added_on_a_cited_line_is_an_edit() {
    for (cite, text) in [
        (
            "src/geometry.py:1",
            CODE.replace("def area(r):", "async def area(r):"),
        ),
        (
            "src/geometry.py:2",
            CODE.replace("r * r\n", "r * r if r else None\n"),
        ),
        (
            "src/geometry.py:4-5",
            CODE.replace("    pass\n", "    pass or exit(1)\n"),
        ),
    ] {
        let found = after_commits(cite, &[&text]);
        assert_eq!(found.len(), 1, "{cite}: {found:?}");
        assert_eq!(found[0].problem, Problem::Changed, "{cite}");
        assert!(found[0].detail.contains(": edited"), "{}", found[0].detail);
    }
}

#[test]
fn two_changed_files_of_one_source_are_followed_apart() {
    let note = "See `src/a.py:2` and `src/b.py:2`.\n";
    let (ws, src, _) = imported_with(
        &[("docs/plan.md", note)],
        &[
            ("src/a.py", "# header\nsame line\n"),
            (
                "src/b.py",
                "# header\nsame line\nmore\nand more\nlast cited\n",
            ),
        ],
    );
    write(src.path(), "src/a.py", "# header\nsame line\nx\n");
    write(
        src.path(),
        "src/b.py",
        "1\n2\n3\n# header\nsame line\nmore\nand more\nlast cited\n",
    );
    git(src.path(), &["commit", "-q", "-am", "both"]);
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Moved);
    assert_eq!(found[0].detail, "line 2 of src/b.py: now line 5");
}

#[test]
fn lines_imported_from_a_merged_branch_are_followed_from_the_merge() {
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "-q", "-b", "main"]);
    write(src.path(), "src/geometry.py", CODE);
    write(src.path(), "docs/plan.md", "See `src/geometry.py:6-7`.\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "first"]);
    git(src.path(), &["checkout", "-q", "-b", "feature"]);
    write(
        src.path(),
        "src/geometry.py",
        &format!("{CODE}def more():\n    return 1\n"),
    );
    git(src.path(), &["commit", "-q", "-am", "more"]);
    // Imported at the feature branch's tip.
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src.path(), Path::new("research")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    workspace::approve(ws.path(), done.proposal).unwrap();
    git(src.path(), &["checkout", "-q", "main"]);
    write(
        src.path(),
        "src/geometry.py",
        &CODE.replace("3.14", "3.1416"),
    );
    git(src.path(), &["commit", "-q", "-am", "pi"]);
    git(
        src.path(),
        &["merge", "-q", "--no-ff", "-m", "merge", "feature"],
    );
    assert_eq!(problems(ws.path()), []);
}

#[test]
fn a_path_that_looks_like_pathspec_magic_is_still_followed() {
    // As in `cited_lines_are_followed_through_every_commit`: only the walk
    // through both commits tells the copies apart, so the path must reach
    // `git rev-list` as a path.
    let note = "See [m](../:m.py#L1-L2).\n";
    let (ws, src, _) = imported_with(&[("docs/plan.md", note)], &[(":m.py", CODE)]);
    let moved = format!("import math\n\n{CODE}");
    let copied = format!("def area(r):\n    return 3.14 * r * r\n\n{moved}");
    for (i, text) in [moved, copied].iter().enumerate() {
        write(src.path(), ":m.py", text);
        git(src.path(), &["commit", "-q", "-am", &format!("c{i}")]);
    }
    let found = check::check(ws.path()).unwrap().findings;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].detail, "lines 1-2 of :m.py: now lines 6-7");
}

#[test]
fn a_folder_replaced_by_a_file_counts_as_deleted() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Area in `src/geometry.py`.\n")]);
    std::fs::remove_dir_all(src.path().join("src")).unwrap();
    write(src.path(), "src", "now a file\n");
    let got: Vec<Problem> = problems(ws.path()).into_iter().map(|p| p.2).collect();
    assert_eq!(got, [Problem::Deleted]);
}

#[test]
fn a_cited_range_ending_on_a_blank_line_is_followed_whole() {
    // Line 3 of CODE is blank.
    let tail = format!("{CODE}# tail\n");
    assert_eq!(after_commits("src/geometry.py:1-3", &[&tail]), []);
    assert_eq!(after_commits("src/geometry.py:2-3", &[&tail]), []);
    let moved = after_commits("src/geometry.py:1-3", &[&format!("import math\n\n{CODE}")]);
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].problem, Problem::Moved);
    assert_eq!(
        moved[0].detail,
        "lines 1-3 of src/geometry.py: now lines 3-5"
    );
}

#[cfg(unix)]
#[test]
fn a_commit_that_made_the_file_a_symlink_is_skipped() {
    let (ws, src, _) = imported(&[("docs/plan.md", "Area in `src/geometry.py:2`.\n")]);
    let file = src.path().join("src/geometry.py");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("elsewhere.py", &file).unwrap();
    git(src.path(), &["commit", "-q", "-am", "link"]);
    std::fs::remove_file(&file).unwrap();
    write(src.path(), "src/geometry.py", &format!("{CODE}# tail\n"));
    git(src.path(), &["commit", "-q", "-am", "back"]);
    assert_eq!(check::check(ws.path()).unwrap().findings, []);
}

#[test]
fn text_on_a_blank_cited_line_is_an_edit() {
    // Line 3 of CODE is blank; text lands on it.
    let found = after_commits(
        "src/geometry.py:1-3",
        &["def area(r):\n    return 3.14 * r * r\ninjected\ndef unused():\n    pass\n"],
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].problem, Problem::Changed);
    let before = after_commits(
        "src/geometry.py:3-5",
        &["def area(r):\n    return 3.14 * r * r\ninjected\ndef unused():\n    pass\n"],
    );
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0].problem, Problem::Changed);
}
