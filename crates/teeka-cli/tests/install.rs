//! `teeka install --project` or `--user`: write the agent skill where
//! coding agents look for skills, so an agent in a teeka workspace knows
//! how to cite, propose and check. `--agents-md` also points AGENTS.md at
//! it, for agents that read AGENTS.md but no skills.

use std::path::Path;
use std::process::{Command, Output};

const SKILL: &str = include_str!("../skill/SKILL.md");

fn teeka(cwd: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .output()
        .unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn a_scope_is_required() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for args in [
        &["install"][..],
        &["install", "--project", "--user"],
        &["install", "--user", "--agents-md"],
        &["install", "--project", "--project"],
        &["install", "--project", "--everywhere"],
    ] {
        let out = teeka(cwd.path(), home.path(), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(
            std::fs::read_dir(cwd.path()).unwrap().next().is_none(),
            "{args:?} wrote something"
        );
    }
    let out = teeka(cwd.path(), home.path(), &["install"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--project") && err.contains("--user"), "{err}");
}

#[test]
fn project_writes_the_skill_for_every_agent_in_this_folder() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let out = teeka(cwd.path(), home.path(), &["install", "--project"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        stdout(&out),
        "wrote .agents/skills/teeka/SKILL.md (Codex, Cursor, Copilot, Gemini CLI, OpenCode)\n\
         wrote .claude/skills/teeka/SKILL.md (Claude Code)\n"
    );
    assert_eq!(
        read(cwd.path().join(".agents/skills/teeka/SKILL.md")),
        SKILL
    );
    assert_eq!(
        read(cwd.path().join(".claude/skills/teeka/SKILL.md")),
        SKILL
    );
    assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());
    // Not a workspace: installing makes none.
    assert!(!cwd.path().join(".teeka").exists());
}

#[test]
fn installing_again_updates_a_stale_copy_and_leaves_a_current_one() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    teeka(cwd.path(), home.path(), &["install", "--project"]);
    std::fs::write(cwd.path().join(".claude/skills/teeka/SKILL.md"), "old\n").unwrap();
    let out = teeka(cwd.path(), home.path(), &["install", "--project"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        stdout(&out),
        "unchanged .agents/skills/teeka/SKILL.md (Codex, Cursor, Copilot, Gemini CLI, OpenCode)\n\
         updated .claude/skills/teeka/SKILL.md (Claude Code)\n"
    );
    assert_eq!(
        read(cwd.path().join(".claude/skills/teeka/SKILL.md")),
        SKILL
    );
}

#[test]
fn user_writes_the_skill_in_the_home_folder() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let out = teeka(cwd.path(), home.path(), &["install", "--user"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        stdout(&out),
        "wrote ~/.agents/skills/teeka/SKILL.md (Codex, Cursor, Copilot, Gemini CLI, OpenCode)\n\
         wrote ~/.claude/skills/teeka/SKILL.md (Claude Code)\n"
    );
    assert_eq!(
        read(home.path().join(".agents/skills/teeka/SKILL.md")),
        SKILL
    );
    assert_eq!(
        read(home.path().join(".claude/skills/teeka/SKILL.md")),
        SKILL
    );
    assert!(std::fs::read_dir(cwd.path()).unwrap().next().is_none());
}

#[test]
fn agents_md_gets_one_block_that_points_at_the_skill() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    std::fs::write(&agents, "# Notes for agents\n\nRun the tests.\n").unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--agents-md", "--project"],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        stdout(&out).ends_with("updated AGENTS.md (agents that read AGENTS.md)\n"),
        "{}",
        stdout(&out)
    );
    let text = read(&agents);
    assert!(
        text.starts_with("# Notes for agents\n\nRun the tests.\n\n<!-- teeka:begin -->\n"),
        "{text}"
    );
    assert!(text.ends_with("<!-- teeka:end -->\n"), "{text}");
    assert!(text.contains(".agents/skills/teeka/SKILL.md"), "{text}");

    // Again: the block is not added twice, and what follows it stays.
    std::fs::write(&agents, format!("{text}\nMore by hand.\n")).unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    assert!(
        stdout(&out).ends_with("unchanged AGENTS.md (agents that read AGENTS.md)\n"),
        "{}",
        stdout(&out)
    );
    assert_eq!(read(&agents), format!("{text}\nMore by hand.\n"));
}

#[test]
fn a_new_agents_md_holds_just_the_block() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    let text = read(cwd.path().join("AGENTS.md"));
    assert!(text.starts_with("<!-- teeka:begin -->\n"), "{text}");
}

#[test]
fn a_block_with_no_end_is_refused_and_left_alone() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    std::fs::write(&agents, "<!-- teeka:begin -->\nhalf\n").unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert_eq!(read(&agents), "<!-- teeka:begin -->\nhalf\n");
}

#[test]
fn markers_count_only_as_whole_lines_outside_code() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    let text = "Keep `<!-- teeka:begin -->` and `<!-- teeka:end -->` lines.\n\
                \n```\n<!-- teeka:begin -->\n```\n";
    std::fs::write(&agents, text).unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let after = read(&agents);
    assert!(after.starts_with(text), "{after}");
    assert!(
        after[text.len()..].starts_with("\n<!-- teeka:begin -->\n"),
        "{after}"
    );
}

#[test]
fn two_blocks_are_refused_and_nothing_is_written() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    let one = "<!-- teeka:begin -->\nx\n<!-- teeka:end -->\n";
    std::fs::write(&agents, format!("{one}\n{one}")).unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert_eq!(read(&agents), format!("{one}\n{one}"));
    assert!(!cwd.path().join(".agents").exists());
}

#[test]
fn crlf_line_endings_are_kept() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    std::fs::write(&agents, "# Notes\r\n").unwrap();
    let args = ["install", "--project", "--agents-md"];
    teeka(cwd.path(), home.path(), &args);
    let after = read(&agents);
    assert!(!after.replace("\r\n", "").contains('\n'), "{after:?}");
    let out = teeka(cwd.path(), home.path(), &args);
    assert!(
        stdout(&out).ends_with("unchanged AGENTS.md (agents that read AGENTS.md)\n"),
        "{}",
        stdout(&out)
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_on_the_way_is_refused_and_its_target_left_alone() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("precious.txt");
    std::fs::write(&target, "keep me\n").unwrap();
    std::fs::create_dir_all(cwd.path().join(".claude/skills/teeka")).unwrap();
    std::os::unix::fs::symlink(&target, cwd.path().join(".claude/skills/teeka/SKILL.md")).unwrap();
    let out = teeka(cwd.path(), home.path(), &["install", "--project"]);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert_eq!(read(&target), "keep me\n");
    // Refused before anything was written.
    assert!(!cwd.path().join(".agents").exists());
}

#[test]
fn a_file_where_a_folder_goes_is_refused_before_anything_is_written() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(cwd.path().join(".claude"), "a file\n").unwrap();
    let out = teeka(cwd.path(), home.path(), &["install", "--project"]);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert!(!cwd.path().join(".agents").exists());
}

#[test]
fn user_with_no_usable_home_writes_nothing() {
    let cwd = tempfile::tempdir().unwrap();
    for home in ["", "relative/home"] {
        let out = teeka(cwd.path(), Path::new(home), &["install", "--user"]);
        assert_eq!(out.status.code(), Some(5), "{home:?}: {out:?}");
        assert!(
            std::fs::read_dir(cwd.path()).unwrap().next().is_none(),
            "{home:?}"
        );
    }
}

#[test]
fn an_agents_md_that_is_not_utf8_is_refused_and_left_alone() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    std::fs::write(&agents, b"caf\xe9\n").unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert_eq!(std::fs::read(&agents).unwrap(), b"caf\xe9\n");
}

#[test]
fn a_fence_left_open_is_refused_so_no_second_block_is_ever_added() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    let text = "# Rules\n\n```js console.log(1) ```\n\nmore\n";
    std::fs::write(&agents, text).unwrap();
    let args = ["install", "--project", "--agents-md"];
    let out = teeka(cwd.path(), home.path(), &args);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert_eq!(read(&agents), text);
}

#[test]
fn a_byte_order_mark_does_not_hide_the_first_marker() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let agents = cwd.path().join("AGENTS.md");
    std::fs::write(
        &agents,
        "\u{feff}<!-- teeka:begin -->\nold\n<!-- teeka:end -->\n",
    )
    .unwrap();
    let out = teeka(
        cwd.path(),
        home.path(),
        &["install", "--project", "--agents-md"],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(read(&agents).matches("<!-- teeka:begin -->").count(), 1);
}

#[test]
fn a_temp_copy_left_by_an_interrupted_run_is_refused_before_any_write() {
    let (cwd, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(cwd.path().join(".claude/skills/teeka")).unwrap();
    std::fs::write(
        cwd.path().join(".claude/skills/teeka/.teeka-new.SKILL.md"),
        "half\n",
    )
    .unwrap();
    let out = teeka(cwd.path(), home.path(), &["install", "--project"]);
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert!(!cwd.path().join(".agents").exists());
}
