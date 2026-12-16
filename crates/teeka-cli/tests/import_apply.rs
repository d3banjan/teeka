//! `teeka import apply`: one proposal that adds the notes a plan copies.

use std::path::Path;
use std::process::Command;
use teeka_cli::import::{self, Action, ImportId};
use teeka_store::{Channel, Store};

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        // Hermetic: not a repository named by the environment (as inside
        // a git hook), nor the developer's own git config.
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

fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A small project: notes, code, data, an ignored cache, and work not yet
/// committed.
fn project() -> tempfile::TempDir {
    let src = tempfile::tempdir().unwrap();
    let d = src.path();
    git(d, &["init", "-q"]);
    write(d, "AGENTS.md", "# Agents\n");
    write(d, "memory/trap.md", "Check the baseline first.\n");
    write(d, "src/Basic.lean", "theorem t : True := trivial\n");
    write(d, "data/run.csv", "a,b\n1,2\n");
    write(d, ".gitignore", "cache/\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "start"]);
    write(d, "memory/trap.md", "Check the baseline first, always.\n");
    write(d, "scratch/idea.md", "untracked idea\n");
    write(d, "cache/blob.bin", "ignored\n");
    src
}

/// Plan `src` into `projects/demo` and settle the review row as `copy`.
fn settled_plan(ws: &Path, src: &Path) -> import::Plan {
    import::plan(ws, src, Path::new("projects/demo")).unwrap();
    let file = ws.join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("review\tscratch/", "copy\tscratch/")).unwrap();
    import::read_plan(ws, ImportId(1)).unwrap()
}

#[test]
fn apply_opens_one_proposal_with_the_copies_and_a_source_note() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    let before = std::fs::read_to_string(src.path().join("memory/trap.md")).unwrap();

    let done = import::apply(ws.path(), &plan).unwrap();
    assert_eq!((done.copied, done.cited), (3, 3));

    let store = Store::open(ws.path()).unwrap();
    let p = done.proposal;
    let commit = plan.source.commit.as_deref().unwrap();
    let name = src.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(
        store.proposal(p).unwrap().intent,
        format!("Import {name}@{}", &commit[..7])
    );
    let at = Channel::Proposal(p);
    // Copies come from the working tree, uncommitted changes included.
    assert_eq!(
        store
            .render("projects/demo/memory/trap.md", at)
            .unwrap()
            .text(),
        before
    );
    assert_eq!(
        store.changed_paths(p).unwrap(),
        [
            "projects/demo/AGENTS.md",
            "projects/demo/SOURCE.md",
            "projects/demo/memory/trap.md",
            "projects/demo/scratch/idea.md",
        ]
    );
    let note = store.render("projects/demo/SOURCE.md", at).unwrap().text();
    for expected in [
        commit,
        "memory/trap.md",
        "src/Basic.lean",
        "data/run.csv",
        src.path().canonicalize().unwrap().to_str().unwrap(),
    ] {
        assert!(note.contains(expected), "{expected} missing from:\n{note}");
    }
    // Nothing is approved, nothing written, and the source is untouched.
    assert!(store.tracked().unwrap().is_empty());
    assert!(!ws.path().join("projects").exists());
    assert_eq!(
        std::fs::read_to_string(src.path().join("memory/trap.md")).unwrap(),
        before
    );
}

#[test]
fn apply_refuses_a_plan_with_rows_left_to_review() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("review"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_failed_apply_leaves_no_proposal_behind() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let mut plan = settled_plan(ws.path(), src.path());
    // A copy row whose file is gone fails after other files were staged.
    plan.rows.push(import::Row {
        path: "zz-gone.md".into(),
        action: import::Action::Copy,
        reason: "prose note".into(),
    });
    assert!(import::apply(ws.path(), &plan).is_err());
    let store = Store::open(ws.path()).unwrap();
    assert!(store.proposals().unwrap().is_empty());
    // And the same plan, fixed, applies.
    plan.rows.pop();
    import::apply(ws.path(), &plan).unwrap();
}

#[test]
fn apply_refuses_a_source_that_moved_on_since_the_plan() {
    // A new commit in the source.
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    git(src.path(), &["commit", "-q", "-am", "later"]);
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("plan again"), "{err}");

    // Another tracked file edited but not committed.
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    write(src.path(), "AGENTS.md", "# Agents, edited after the plan\n");
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("plan again"), "{err}");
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
fn apply_refuses_to_copy_through_a_symlink() {
    let src = project();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "private.md", "not part of the source\n");
    // An untracked symlink, settled as copy by hand.
    std::os::unix::fs::symlink(outside.path(), src.path().join("scratch/out")).unwrap();
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    assert_eq!(
        plan.rows
            .iter()
            .find(|r| r.path == Path::new("scratch/out"))
            .unwrap()
            .action,
        Action::Copy
    );
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("symlink"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_untracked_file_left_as_cite_is_not_claimed_to_be_at_the_commit() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("review\tscratch/", "cite\tscratch/")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();

    let done = import::apply(ws.path(), &plan).unwrap();
    let store = Store::open(ws.path()).unwrap();
    let note = store
        .render("projects/demo/SOURCE.md", Channel::Proposal(done.proposal))
        .unwrap()
        .text();
    let (at_commit, rest) = note
        .split_once("Not in that commit")
        .unwrap_or_else(|| panic!("no untracked section in:\n{note}"));
    assert!(!at_commit.contains("scratch/idea.md"), "{note}");
    assert!(rest.contains("scratch/idea.md"), "{note}");
    assert!(at_commit.contains("src/Basic.lean"), "{note}");
}

#[test]
fn a_staged_but_uncommitted_file_left_as_cite_is_not_claimed_to_be_at_the_commit() {
    let src = project();
    write(src.path(), "src/New.lean", "-- staged, not committed\n");
    git(src.path(), &["add", "src/New.lean"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    let done = import::apply(ws.path(), &plan).unwrap();
    let store = Store::open(ws.path()).unwrap();
    let note = store
        .render("projects/demo/SOURCE.md", Channel::Proposal(done.proposal))
        .unwrap()
        .text();
    let (at_commit, rest) = note
        .split_once("Not in that commit")
        .unwrap_or_else(|| panic!("no section for files outside the commit in:\n{note}"));
    assert!(!at_commit.contains("`src/New.lean` ("), "{note}");
    assert!(rest.contains("`src/New.lean` ("), "{note}");
}

#[test]
fn apply_refuses_when_a_file_outside_the_commit_changed_since_the_plan() {
    // An untracked file settled as copy, edited after the plan.
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    write(src.path(), "scratch/idea.md", "untracked idea, rewritten\n");
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("plan again"), "{err}");

    // A file already modified when planned, edited again.
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), src.path());
    write(
        src.path(),
        "memory/trap.md",
        "Check the baseline first, twice.\n",
    );
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("plan again"), "{err}");
}

#[test]
fn apply_refuses_a_plan_that_lost_a_row() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let mut plan = settled_plan(ws.path(), src.path());
    plan.rows.retain(|r| r.path != Path::new("data/run.csv"));
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("data/run.csv"), "{err}");
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn apply_refuses_a_plan_that_lost_the_row_of_a_file_deleted_in_the_index() {
    let src = project();
    git(src.path(), &["rm", "-q", "data/run.csv"]);
    let ws = tempfile::tempdir().unwrap();
    let mut plan = settled_plan(ws.path(), src.path());
    plan.rows.retain(|r| r.path != Path::new("data/run.csv"));
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("data/run.csv"), "{err}");
}

#[test]
fn apply_refuses_a_plan_without_its_commit_or_digest() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    settled_plan(ws.path(), src.path());
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    for header in ["# commit:", "# uncommitted:"] {
        let edited: String = text
            .lines()
            .filter(|l| !l.starts_with(header))
            .map(|l| format!("{l}\n"))
            .collect();
        std::fs::write(&file, edited).unwrap();
        let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
        let err = import::apply(ws.path(), &plan).unwrap_err();
        assert!(err.message.contains(header), "{err}");
    }
    assert!(
        Store::open(ws.path())
            .unwrap()
            .proposals()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_source_note_marks_a_copy_that_is_not_in_the_commit() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    // The settled plan copies the untracked scratch/idea.md.
    let plan = settled_plan(ws.path(), src.path());
    let done = import::apply(ws.path(), &plan).unwrap();
    let note = Store::open(ws.path())
        .unwrap()
        .render("projects/demo/SOURCE.md", Channel::Proposal(done.proposal))
        .unwrap()
        .text();
    let (_, copied) = note
        .split_once("Copied from the working tree, not in that commit")
        .unwrap_or_else(|| panic!("no section for such copies in:\n{note}"));
    let section = copied.split("\n\n").nth(1).unwrap();
    assert!(section.contains("`scratch/idea.md`"), "{note}");
    assert!(!section.contains("AGENTS.md"), "{note}");
}

#[cfg(unix)]
#[test]
fn apply_refuses_to_copy_a_fifo_rather_than_block_on_it() {
    let src = project();
    let d = src.path();
    std::fs::remove_file(d.join("AGENTS.md")).unwrap();
    let made = Command::new("mkfifo")
        .arg(d.join("AGENTS.md"))
        .status()
        .unwrap();
    assert!(made.success());
    let ws = tempfile::tempdir().unwrap();
    // Planned as cite; an edit to the plan sets it to copy.
    settled_plan(ws.path(), d);
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("cite\tAGENTS.md", "copy\tAGENTS.md")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    assert_eq!(
        plan.rows
            .iter()
            .find(|r| r.path == Path::new("AGENTS.md"))
            .unwrap()
            .action,
        Action::Copy
    );
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("not a regular file"), "{err}");
}

/// Each edit adds a row the source does not list as its own.
#[test]
fn apply_refuses_a_row_for_a_file_the_source_does_not_have() {
    for (extra, expect) in [
        ("cite\tno/such/file.rs\tx\n", "no/such/file.rs"),
        ("cite\t../../etc/passwd\tx\n", "../../etc/passwd"),
        ("copy\tcache/blob.bin\tx\n", "cache/blob.bin"),
        ("cite\tAGENTS.md\tagain\n", "AGENTS.md"),
    ] {
        let src = project();
        let ws = tempfile::tempdir().unwrap();
        settled_plan(ws.path(), src.path());
        let file = ws.path().join(".teeka/imports/i1.tsv");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text += extra;
        std::fs::write(&file, text).unwrap();
        let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
        let err = import::apply(ws.path(), &plan).unwrap_err();
        assert!(err.message.contains(expect), "{extra:?}: {err}");
        assert!(
            Store::open(ws.path())
                .unwrap()
                .proposals()
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn the_source_note_keeps_odd_names_and_reasons_as_text() {
    let src = project();
    write(src.path(), "scratch/a`b.md", "odd name\n");
    write(src.path(), " edge/x.md ", "spaces at both ends\n");
    let ws = tempfile::tempdir().unwrap();
    settled_plan(ws.path(), src.path());
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace("review\t edge/", "cite\t edge/");
    let text = text.replace(
        "cite\tdata/run.csv\tcode, config or data",
        "cite\tdata/run.csv\tsee [x](http://e.invalid) <b>",
    );
    std::fs::write(&file, text).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    let note = Store::open(ws.path())
        .unwrap()
        .render("projects/demo/SOURCE.md", Channel::Proposal(done.proposal))
        .unwrap()
        .text();
    assert!(note.contains("- ``scratch/a`b.md``\n"), "{note}");
    // Markdown trims one space from each edge of such a span; pad it back.
    assert!(note.contains("- `  edge/x.md  ` (untracked)\n"), "{note}");
    assert!(
        note.contains(r"(see \[x\](http://e.invalid) \<b\>)"),
        "{note}"
    );
}

#[test]
fn apply_checks_a_change_git_diff_hides() {
    let src = project();
    let d = src.path();
    git(d, &["update-index", "--assume-unchanged", "AGENTS.md"]);
    write(d, "AGENTS.md", "# Agents, edited\n");
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), d);
    // Unchanged since the plan: applies, and the note says it is not as at
    // the commit.
    let done = import::apply(ws.path(), &plan).unwrap();
    let note = Store::open(ws.path())
        .unwrap()
        .render("projects/demo/SOURCE.md", Channel::Proposal(done.proposal))
        .unwrap()
        .text();
    let (_, after) = note.split_once("With uncommitted changes").unwrap();
    assert!(after.contains("AGENTS.md"), "{note}");

    // Changed again after planning: refused.
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), d);
    write(d, "AGENTS.md", "# Agents, edited twice\n");
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("plan again"), "{err}");
}

#[test]
fn apply_names_every_copy_it_cannot_make_at_once() {
    let src = project();
    let d = src.path();
    std::fs::write(d.join("one.md"), b"caf\xe9\n").unwrap();
    std::fs::write(d.join("two.md"), b"na\xefve\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "latin-1 notes"]);
    let ws = tempfile::tempdir().unwrap();
    settled_plan(ws.path(), d);
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("cite\tone.md", "copy\tone.md")
            .replace("cite\ttwo.md", "copy\ttwo.md"),
    )
    .unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(
        err.message.contains("one.md") && err.message.contains("two.md"),
        "{err}"
    );
}

/// On macOS and Windows `Notes.md` and `notes.md` are one file.
#[test]
fn apply_refuses_copies_whose_names_differ_only_in_case() {
    let src = project();
    let d = src.path();
    write(d, "Notes.md", "upper\n");
    write(d, "notes.md", "lower\n");
    write(d, "source.md", "named like the note\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "case"]);
    let ws = tempfile::tempdir().unwrap();
    let mut plan = settled_plan(ws.path(), d);
    let source = plan
        .rows
        .iter()
        .find(|r| r.path == Path::new("source.md"))
        .unwrap();
    assert_eq!(source.action, Action::Cite);
    // The plan cites the second; the person sets it to copy anyway.
    for row in &mut plan.rows {
        if row.path == Path::new("notes.md") {
            assert_eq!(row.action, Action::Cite);
            row.action = Action::Copy;
        }
    }
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(
        err.message.contains("Notes.md") && err.message.contains("notes.md"),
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

#[test]
fn apply_refuses_a_copy_whose_name_differs_from_a_tracked_file_only_in_case() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("projects/demo/agents.md", "mine\n").unwrap();
    drop(store);
    let plan = settled_plan(ws.path(), src.path());
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(
        err.message.contains("AGENTS.md") && err.message.contains("agents.md"),
        "{err}"
    );
}

#[test]
fn a_note_under_a_folder_named_like_the_source_note_is_cited() {
    let src = project();
    let d = src.path();
    write(d, "SOURCE.md/inner.md", "under the note's name\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "odd folder"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), d);
    let r = plan
        .rows
        .iter()
        .find(|r| r.path == Path::new("SOURCE.md/inner.md"))
        .unwrap();
    assert_eq!(r.action, Action::Cite);
    // Set to copy by hand: refused before staging, naming both.
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("cite\tSOURCE.md/inner.md", "copy\tSOURCE.md/inner.md"),
    )
    .unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("projects/demo/SOURCE.md"), "{err}");
}

#[test]
fn apply_refuses_a_copy_that_clashes_in_case_with_another_open_proposal() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("README.md", "# Workspace\n").unwrap();
    let p = store.open_proposal("Add").unwrap();
    store
        .stage_new(p, "projects/demo/agents.md", "mine\n")
        .unwrap();
    drop(store);
    let plan = settled_plan(ws.path(), src.path());
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(
        err.message.contains("AGENTS.md") && err.message.contains("agents.md"),
        "{err}"
    );
}

#[test]
fn apply_refuses_a_plan_edited_to_import_into_its_own_source() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    // A clone at the same commit, inside the workspace.
    let clone = ws.path().join("clone");
    git(
        ws.path(),
        &["clone", "-q", src.path().to_str().unwrap(), "clone"],
    );
    for path in ["memory/trap.md", "scratch/idea.md"] {
        let text = std::fs::read_to_string(src.path().join(path)).unwrap();
        write(&clone, path, &text);
    }
    import::plan(ws.path(), src.path(), Path::new("clone/notes")).unwrap();
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace("review\tscratch/", "copy\tscratch/").replace(
        &format!(
            "# source: {}",
            std::fs::canonicalize(src.path()).unwrap().display()
        ),
        &format!("# source: {}", clone.display()),
    );
    std::fs::write(&file, text).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(err.message.contains("overlap"), "{err}");
}

#[test]
fn importing_again_after_approval_says_the_files_are_already_there() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    settled_plan(ws.path(), src.path());
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let done = import::apply(ws.path(), &plan).unwrap();
    Store::open(ws.path())
        .unwrap()
        .approve(done.proposal)
        .unwrap();
    import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let file = ws.path().join(".teeka/imports/i2.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("review\tscratch/", "copy\tscratch/")).unwrap();
    let plan = import::read_plan(ws.path(), ImportId(2)).unwrap();
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(
        err.message
            .contains("projects/demo/SOURCE.md is already tracked"),
        "{err}"
    );
    assert!(!err.message.contains("twice"), "{err}");
}

#[test]
fn a_copy_is_stored_under_its_name_in_unicode_nfc() {
    let src = project();
    let d = src.path();
    write(d, "re\u{301}sume\u{301}.md", "decomposed\n");
    write(d, "cafe\u{301}.md", "decomposed\n");
    write(d, "caf\u{e9}.md", "composed\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "unicode"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = settled_plan(ws.path(), d);
    let done = import::apply(ws.path(), &plan).unwrap();
    let store = Store::open(ws.path()).unwrap();
    let changed = store.changed_paths(done.proposal).unwrap();
    assert!(
        changed.contains(&"projects/demo/r\u{e9}sum\u{e9}.md".to_string()),
        "{changed:?}"
    );
    // The source note keeps the name as the source spells it.
    let note = store
        .render("projects/demo/SOURCE.md", Channel::Proposal(done.proposal))
        .unwrap()
        .text();
    assert!(note.contains("re\u{301}sume\u{301}.md"), "{note}");

    // Both spellings of `café` set to copy would be one file on macOS.
    let ws = tempfile::tempdir().unwrap();
    let mut plan = settled_plan(ws.path(), d);
    for row in &mut plan.rows {
        if row.path == Path::new("caf\u{e9}.md") {
            row.action = Action::Copy;
        }
    }
    let err = import::apply(ws.path(), &plan).unwrap_err();
    assert!(
        err.message
            .contains("cafe\u{301}.md and caf\u{e9}.md differ only in Unicode form"),
        "{err}"
    );
}
