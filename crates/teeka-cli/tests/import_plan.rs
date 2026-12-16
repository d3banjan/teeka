//! `teeka import plan`: a dry run that gives every source file an action.

use std::path::{Path, PathBuf};
use std::process::Command;
use teeka_cli::import::{self, Action, ImportId};

/// git in `dir`, hermetic: not a repository named by the environment (as
/// inside a git hook), nor the developer's own git config.
fn git_command(dir: &Path) -> Command {
    let mut git = Command::new("git");
    git.arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"]);
    git
}

fn git(dir: &Path, args: &[&str]) {
    let ok = git_command(dir).args(args).status().unwrap().success();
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

fn row<'a>(plan: &'a import::Plan, path: &str) -> &'a import::Row {
    plan.rows
        .iter()
        .find(|r| r.path == Path::new(path))
        .unwrap_or_else(|| panic!("no row for {path}"))
}

#[test]
fn a_plan_gives_every_file_an_action_and_copies_nothing() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();

    assert_eq!(plan.id, ImportId(1));
    assert_eq!(plan.into, PathBuf::from("projects/demo"));
    assert_eq!(row(&plan, "AGENTS.md").action, Action::Copy);
    assert_eq!(row(&plan, "memory/trap.md").action, Action::Copy);
    assert_eq!(row(&plan, "src/Basic.lean").action, Action::Cite);
    assert_eq!(row(&plan, "data/run.csv").action, Action::Cite);
    assert_eq!(row(&plan, ".gitignore").action, Action::Cite);
    assert_eq!(row(&plan, "scratch/idea.md").action, Action::Review);
    assert!(plan.rows.iter().all(|r| !r.path.starts_with("cache")));
    assert_eq!(plan.source.modified, [PathBuf::from("memory/trap.md")]);
    assert_eq!(plan.source.commit.as_deref().map(str::len), Some(40));

    // The plan is written down, and nothing else is.
    let file = ws.path().join(".teeka/imports/i1.tsv");
    assert!(file.is_file());
    assert!(!ws.path().join("projects").exists());
    assert_eq!(import::read_plan(ws.path(), ImportId(1)).unwrap(), plan);
}

#[cfg(unix)]
#[test]
fn a_plan_that_cannot_be_written_leaves_no_plan_file() {
    let src = project();
    write(src.path(), "we\tird.txt", "a tab in its name\n");
    let ws = tempfile::tempdir().unwrap();
    let err = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap_err();
    assert!(err.message.contains("tab"), "{err}");
    assert!(!ws.path().join(".teeka/imports/i1.tsv").exists());
}

#[test]
fn an_edited_plan_is_read_back_as_edited() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("review\tscratch/idea.md\tuntracked\n"),
        "{text}"
    );
    std::fs::write(
        &file,
        text.replace(
            "review\tscratch/idea.md\tuntracked",
            "copy\tscratch/idea.md\tkeep this idea",
        ),
    )
    .unwrap();
    let plan = import::read_plan(ws.path(), ImportId(1)).unwrap();
    let r = row(&plan, "scratch/idea.md");
    assert_eq!(
        (r.action, r.reason.as_str()),
        (Action::Copy, "keep this idea")
    );

    // A second plan gets the next number.
    let next = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    assert_eq!(next.id, ImportId(2));
}

#[test]
fn a_plan_refuses_a_destination_outside_the_workspace() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    for into in [
        "../elsewhere",
        "/abs",
        "projects/../../x",
        ".teeka/x",
        ".Teeka/x",
        ".TEEKA",
    ] {
        assert!(
            import::plan(ws.path(), src.path(), Path::new(into)).is_err(),
            "{into}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_note_is_cited_not_copied() {
    let src = project();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "private.md", "not part of the source\n");
    std::os::unix::fs::symlink(
        outside.path().join("private.md"),
        src.path().join("linked.md"),
    )
    .unwrap();
    git(src.path(), &["add", "linked.md"]);
    git(src.path(), &["commit", "-q", "-m", "link"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let linked = row(&plan, "linked.md");
    assert_eq!(linked.action, Action::Cite);
    assert_eq!(linked.reason, "symlink");
}

#[test]
fn a_note_deleted_in_the_working_tree_is_cited_not_copied() {
    let src = project();
    std::fs::remove_file(src.path().join("AGENTS.md")).unwrap();
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let gone = row(&plan, "AGENTS.md");
    assert_eq!(gone.action, Action::Cite);
    assert_eq!(gone.reason, "deleted in the working tree");
}

#[test]
fn a_note_with_an_unresolved_merge_conflict_gets_one_cited_row() {
    let src = project();
    let d = src.path();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "more"]);
    git(d, &["checkout", "-q", "-b", "other"]);
    write(d, "AGENTS.md", "# Agents, theirs\n");
    git(d, &["commit", "-q", "-am", "theirs"]);
    git(d, &["checkout", "-q", "-"]);
    write(d, "AGENTS.md", "# Agents, ours\n");
    git(d, &["commit", "-q", "-am", "ours"]);
    let merged = git_command(d)
        .args(["merge", "-q", "other"])
        .output()
        .unwrap();
    assert!(!merged.status.success(), "the merge must conflict");

    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), d, Path::new("projects/demo")).unwrap();

    let rows: Vec<_> = plan
        .rows
        .iter()
        .filter(|r| r.path == Path::new("AGENTS.md"))
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    // The working copy holds conflict markers, so there is no note to copy.
    assert_eq!(rows[0].action, Action::Cite);
    assert_eq!(rows[0].reason, "unmerged");
}

#[test]
fn a_note_deleted_in_the_index_is_cited_not_left_out() {
    let src = project();
    git(src.path(), &["rm", "-q", "AGENTS.md"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();

    // Still in the commit, so it can be cited; there is nothing to copy.
    let r = row(&plan, "AGENTS.md");
    assert_eq!(r.action, Action::Cite);
    assert_eq!(r.reason, "deleted in the index");
    assert_eq!(
        plan.rows
            .iter()
            .filter(|r| r.path == Path::new("AGENTS.md"))
            .count(),
        1
    );
}

#[test]
fn a_note_removed_from_the_index_but_kept_on_disk_gets_one_row() {
    let src = project();
    git(src.path(), &["rm", "-q", "--cached", "AGENTS.md"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();

    // Git now calls it untracked, so it is left for review, once.
    assert_eq!(row(&plan, "AGENTS.md").action, Action::Review);
    assert_eq!(
        plan.rows
            .iter()
            .filter(|r| r.path == Path::new("AGENTS.md"))
            .count(),
        1
    );
}

#[test]
fn a_note_path_that_is_now_a_directory_is_cited_not_copied() {
    let src = project();
    std::fs::remove_file(src.path().join("AGENTS.md")).unwrap();
    std::fs::create_dir(src.path().join("AGENTS.md")).unwrap();
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();

    let r = row(&plan, "AGENTS.md");
    assert_eq!(r.action, Action::Cite);
    assert_eq!(r.reason, "not a regular file in the working tree");
}

#[test]
fn a_plan_refuses_a_source_that_is_not_the_top_of_its_repository() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let err = import::plan(ws.path(), &src.path().join("memory"), Path::new("p/demo")).unwrap_err();
    assert!(err.message.contains("top of a git repository"), "{err}");
}

#[test]
fn a_plan_refuses_a_source_that_holds_the_workspace() {
    let src = project();
    let ws = src.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let err = import::plan(&ws, src.path(), Path::new("p/demo")).unwrap_err();
    assert!(err.message.contains("inside the source"), "{err}");
    let err = import::plan(src.path(), src.path(), Path::new("p/demo")).unwrap_err();
    assert!(err.message.contains("inside the source"), "{err}");
}

#[test]
fn a_plan_with_a_header_given_twice_is_refused() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    let file = ws.path().join(".teeka/imports/i1.tsv");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("# into: elsewhere\n{text}")).unwrap();
    let err = import::read_plan(ws.path(), ImportId(1)).unwrap_err();
    assert!(err.message.contains("into"), "{err}");
}

/// Changes git's own diff does not show: a file marked assume-unchanged,
/// and one whose line endings a filter hides.
#[test]
fn a_change_git_diff_hides_is_still_listed_as_modified() {
    let src = project();
    let d = src.path();
    git(d, &["update-index", "--assume-unchanged", "AGENTS.md"]);
    write(d, "AGENTS.md", "# Agents, edited\n");
    write(d, ".gitattributes", "*.csv text\n");
    git(d, &["add", ".gitattributes"]);
    git(d, &["commit", "-q", "-m", "attributes"]);
    write(d, "data/run.csv", "a,b\r\n1,2\r\n");
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), d, Path::new("projects/demo")).unwrap();
    for path in ["AGENTS.md", "data/run.csv"] {
        assert!(
            plan.source.modified.contains(&PathBuf::from(path)),
            "{path}: {:?}",
            plan.source.modified
        );
    }
}

/// Notes apply could not copy are planned as cite, with the reason.
#[test]
fn a_note_apply_could_not_copy_is_cited() {
    let src = project();
    let d = src.path();
    std::fs::write(d.join("latin1.md"), b"caf\xe9\n").unwrap();
    write(d, "SOURCE.md", "the source's own\n");
    write(d, "odd:name.md", "colon\n");
    write(d, ".teeka-notes/x.md", "reserved\n");
    write(d, "why?.md", "Windows cannot hold it\n");
    write(d, "nul .md", "a device name on Windows\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "odd notes"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), d, Path::new("projects/demo")).unwrap();
    for (path, reason) in [
        ("latin1.md", "not UTF-8 text"),
        ("SOURCE.md", "named like the source note"),
        ("odd:name.md", "a name teeka cannot store"),
        (".teeka-notes/x.md", "a name teeka cannot store"),
        ("why?.md", "a name teeka cannot store"),
        ("nul .md", "a name teeka cannot store"),
    ] {
        let r = row(&plan, path);
        assert_eq!(
            (r.action, r.reason.as_str()),
            (Action::Cite, reason),
            "{path}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_plan_is_never_written_through_a_symlink() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    std::os::unix::fs::symlink(outside.path(), ws.path().join(".teeka/imports")).unwrap();
    let err = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap_err();
    assert!(err.message.contains("symlink"), "{err}");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn a_plan_refuses_a_destination_inside_the_source() {
    let ws = tempfile::tempdir().unwrap();
    let src = ws.path().join("vendor/demo");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q"]);
    write(&src, "a.md", "a\n");
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "a"]);
    for into in ["vendor/demo/copy", "vendor/demo", "vendor"] {
        let err = import::plan(ws.path(), &src, Path::new(into)).unwrap_err();
        assert!(err.message.contains("overlap"), "{into}: {err}");
    }
    // Beside it is fine.
    import::plan(ws.path(), &src, Path::new("projects/demo")).unwrap();
}

#[test]
fn a_plan_refuses_a_workspace_not_yet_made_inside_the_source() {
    let src = project();
    let ws = src.path().join("later/ws");
    let err = import::plan(&ws, src.path(), Path::new("projects/demo")).unwrap_err();
    assert!(err.message.contains("inside the source"), "{err}");
    assert!(!src.path().join("later").exists());
}

#[test]
fn plans_made_at_once_each_get_their_own_file() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let ids: Vec<ImportId> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|n| {
                let (ws, src) = (ws.path(), src.path());
                s.spawn(move || {
                    import::plan(ws, src, Path::new(&format!("projects/p{n}")))
                        .unwrap()
                        .id
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut unique = ids.clone();
    unique.sort_by_key(|i| i.0);
    unique.dedup();
    assert_eq!(unique.len(), 8, "{ids:?}");
    for (n, id) in ids.iter().enumerate() {
        let plan = import::read_plan(ws.path(), *id).unwrap();
        assert_eq!(plan.into, PathBuf::from(format!("projects/p{n}")));
    }
}

#[test]
fn a_plan_file_with_the_highest_id_is_refused_not_wrapped() {
    // A file in `.teeka/imports` can be named anything; the next ID
    // after the largest there is cannot be counted.
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path().join(".teeka/imports");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("i{}.tsv", u64::MAX)), "").unwrap();
    let err = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap_err();
    assert!(err.message.contains("no import ID"), "{err}");
}

#[test]
fn a_plan_refuses_a_destination_the_store_would_refuse() {
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    for into in ["a:b", "notes//x", "notes/./x", "notes/.teeka-x"] {
        let err = import::plan(ws.path(), src.path(), Path::new(into)).unwrap_err();
        assert!(err.message.contains("not a plain path"), "{into}: {err}");
    }
}

#[test]
fn a_note_named_like_another_but_for_case_is_cited() {
    let src = project();
    write(src.path(), "Memory.md", "one\n");
    write(src.path(), "memory.md", "two\n");
    git(src.path(), &["add", "Memory.md", "memory.md"]);
    git(src.path(), &["commit", "-q", "-m", "case"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    assert_eq!(row(&plan, "Memory.md").action, Action::Copy);
    let second = row(&plan, "memory.md");
    assert_eq!(second.action, Action::Cite);
    assert!(second.reason.contains("letter case"), "{}", second.reason);
}

#[test]
fn overlap_with_the_source_is_judged_ignoring_case() {
    // On macOS and Windows `vendor/lean` is `vendor/Lean`.
    let ws = tempfile::tempdir().unwrap();
    let src = ws.path().join("vendor/Lean");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q"]);
    write(&src, "a.md", "a\n");
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "a"]);
    let err = import::plan(ws.path(), &src, Path::new("vendor/lean/copied")).unwrap_err();
    assert!(err.message.contains("overlap"), "{err}");
    let inside = ws.path().join("vendor/lean/ws");
    let err = import::plan(&inside, &src, Path::new("projects/demo")).unwrap_err();
    assert!(err.message.contains("inside the source"), "{err}");
}

#[test]
fn a_file_name_starting_with_a_quote_is_planned() {
    // `git hash-object --stdin-paths` reads a line starting with `"` as a
    // quoted name.
    let src = project();
    write(src.path(), "\"note.md", "quoted\n");
    write(src.path(), "back\\slash.md", "slash\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "quote"]);
    write(src.path(), "\"note.md", "quoted, edited\n");
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    assert!(plan.source.modified.contains(&"\"note.md".into()));
    assert!(!plan.source.modified.contains(&"back\\slash.md".into()));
}

#[test]
fn a_note_named_like_another_but_for_unicode_form_is_cited() {
    // macOS keeps `e` plus a combining accent and `é` as one name.
    // An NFD destination is kept in NFC, as apply will write it.
    let src = project();
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("caf\u{65}\u{301}")).unwrap();
    assert_eq!(plan.into, Path::new("caf\u{e9}"));
    let src = project();
    write(src.path(), "cafe\u{301}.md", "decomposed\n");
    write(src.path(), "caf\u{e9}.md", "composed\n");
    write(src.path(), "re\u{301}sume\u{301}.md", "alone\n");
    // The micro sign and Greek mu are one letter once case is folded.
    write(src.path(), "\u{b5}m.md", "micro sign\n");
    write(src.path(), "\u{3bc}m.md", "greek mu\n");
    git(src.path(), &["add", "-A"]);
    git(src.path(), &["commit", "-q", "-m", "unicode"]);
    let ws = tempfile::tempdir().unwrap();
    let plan = import::plan(ws.path(), src.path(), Path::new("projects/demo")).unwrap();
    assert_eq!(row(&plan, "cafe\u{301}.md").action, Action::Copy);
    let second = row(&plan, "caf\u{e9}.md");
    assert_eq!(second.action, Action::Cite);
    assert!(second.reason.contains("Unicode form"), "{}", second.reason);
    assert_eq!(row(&plan, "\u{b5}m.md").action, Action::Copy);
    assert_eq!(row(&plan, "\u{3bc}m.md").action, Action::Cite);
    // A decomposed name alone is copied; apply stores it composed.
    assert_eq!(row(&plan, "re\u{301}sume\u{301}.md").action, Action::Copy);
}

#[test]
fn a_plan_makes_a_workspace_that_does_not_exist_yet() {
    let src = project();
    let parent = tempfile::tempdir().unwrap();
    let ws = parent.path().join("new/ws");
    let plan = import::plan(&ws, src.path(), Path::new("projects/demo")).unwrap();
    assert_eq!(plan.id, ImportId(1));
    assert!(ws.join(".teeka/imports/i1.tsv").is_file());
}
