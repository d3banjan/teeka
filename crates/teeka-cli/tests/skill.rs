//! The agent skill that `teeka install` writes: it must name only
//! commands teeka has, and carry the front matter agents read.

use std::process::Command;

const SKILL: &str = include_str!("../skill/SKILL.md");

#[test]
fn the_skill_has_a_name_and_a_description() {
    let front = SKILL
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .map(|(f, _)| f)
        .expect("front matter");
    assert!(front.lines().any(|l| l == "name: teeka"), "{front}");
    assert!(
        front.lines().any(|l| l.starts_with("description: ")),
        "{front}"
    );
}

#[test]
fn every_command_the_skill_names_is_one_teeka_has() {
    let out = Command::new(env!("CARGO_BIN_EXE_teeka")).output().unwrap();
    let usage = String::from_utf8(out.stderr).unwrap();
    let verbs: Vec<&str> = usage
        .lines()
        .filter_map(|l| l.trim().strip_prefix("teeka "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let mut named = 0;
    for (at, _) in SKILL.match_indices("teeka ") {
        let verb = SKILL[at + 6..]
            .split(|c: char| !c.is_ascii_lowercase())
            .next()
            .unwrap();
        // Prose such as "teeka notes" is not a command.
        if SKILL[..at].ends_with('`') || SKILL[..at].ends_with("\n") {
            assert!(verbs.contains(&verb), "teeka {verb} is not a command");
            named += 1;
        }
    }
    assert!(named > 5, "found only {named} commands");
}
