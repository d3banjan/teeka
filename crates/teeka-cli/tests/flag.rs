//! `teeka flag`: a sticky note on a span of an approved note. Anyone (a
//! person, a marking model, a coding agent auditing the workspace) can
//! add one at once, with no approval: it changes no note, and the next
//! reader has to see it. Flags on one span stack, so agreement shows as
//! the number of authors. A flag stays open until an approved change
//! touches its lines, or someone dismisses it. `teeka check` shows open
//! flags, and warns on every note that cites a flagged span, directly or
//! through other notes. A blocker flag needs review now, so check fails
//! on it; other flags wait for the next sweep.

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};
use teeka_cli::check::{self, Problem};
use teeka_cli::error::Class;
use teeka_cli::flag::{self, State};
use teeka_cli::{propose, workspace};

const PLAN: &str = "# Plan\n\
                    The pass rate was 0.32.\n\
                    So we keep the gate.\n\
                    \n\
                    Next: widen it.\n";

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Proposes and approves `files` (path, text) in `ws`.
fn approved(ws: &Path, files: &[(&str, &str)]) {
    let from = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        write(from.path(), rel, text);
    }
    let done = propose::propose(ws, "notes", from.path()).unwrap();
    workspace::approve(ws, done.proposal).unwrap();
}

fn plan_workspace() -> tempfile::TempDir {
    let ws = tempfile::tempdir().unwrap();
    approved(ws.path(), &[("notes/plan.md", PLAN)]);
    ws
}

fn teeka(ws: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(ws)
        .output()
        .unwrap()
}

#[test]
fn a_flag_shows_on_its_span_at_once() {
    let ws = plan_workspace();
    let added = flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "the record says 0.23, not 0.32",
        &["records/run1/decision.json".into()],
        "agent",
        false,
    )
    .unwrap();
    assert_eq!(added.quote, "The pass rate was 0.32.\nSo we keep the gate.");
    let listed = flag::list(ws.path(), Some("notes/plan.md")).unwrap().listed;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].flag, added);
    assert_eq!(listed[0].state, State::Open);
    assert_eq!(listed[0].lines, Some(2..=3));
    // Nothing waits for approval, and no note changed.
    assert!(workspace::status(ws.path()).unwrap().proposals.is_empty());
    assert_eq!(
        std::fs::read_to_string(ws.path().join("notes/plan.md")).unwrap(),
        PLAN
    );
}

#[test]
fn flags_on_one_span_stack() {
    let ws = plan_workspace();
    for by in ["agent", "reviewer", "alice"] {
        flag::add(
            ws.path(),
            "notes/plan.md",
            2..=2,
            "0.32 is wrong",
            &[],
            by,
            false,
        )
        .unwrap();
    }
    let listed = flag::list(ws.path(), None).unwrap().listed;
    let by: Vec<&str> = listed.iter().map(|l| l.flag.by.as_str()).collect();
    assert_eq!(by.len(), 3);
    assert!(listed.iter().all(|l| l.state == State::Open));
    let ids: std::collections::HashSet<&str> = listed.iter().map(|l| l.flag.id.as_str()).collect();
    assert_eq!(ids.len(), 3, "each flag has its own id");
}

#[test]
fn a_flag_follows_its_lines_when_text_is_added_above() {
    let ws = plan_workspace();
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "check this",
        &[],
        "agent",
        false,
    )
    .unwrap();
    approved(
        ws.path(),
        &[("notes/plan.md", &format!("---\ntags: [x]\n---\n{PLAN}"))],
    );
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert_eq!(listed[0].state, State::Open);
    assert_eq!(listed[0].lines, Some(5..=6));
}

#[test]
fn an_approved_change_to_its_lines_closes_a_flag_as_updated() {
    let ws = plan_workspace();
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "0.32 is wrong",
        &[],
        "agent",
        false,
    )
    .unwrap();
    approved(
        ws.path(),
        &[("notes/plan.md", &PLAN.replace("0.32", "0.23"))],
    );
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert_eq!(listed[0].state, State::Updated);
    assert_eq!(listed[0].lines, None);
}

#[test]
fn a_change_elsewhere_in_the_note_leaves_the_flag_open() {
    let ws = plan_workspace();
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "0.32 is wrong",
        &[],
        "agent",
        false,
    )
    .unwrap();
    approved(
        ws.path(),
        &[("notes/plan.md", &PLAN.replace("widen", "narrow"))],
    );
    assert_eq!(
        flag::list(ws.path(), None).unwrap().listed[0].state,
        State::Open
    );
}

#[test]
fn a_dismissed_flag_is_closed_with_its_reason() {
    let ws = plan_workspace();
    let f = flag::add(
        ws.path(),
        "notes/plan.md",
        2..=2,
        "0.32 is wrong",
        &[],
        "agent",
        false,
    )
    .unwrap();
    flag::dismiss(ws.path(), &f.id, "alice", "0.32 is the rounded value").unwrap();
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert_eq!(
        listed[0].state,
        State::Dismissed {
            by: "alice".into(),
            reason: "0.32 is the rounded value".into()
        }
    );
    let again = flag::dismiss(ws.path(), &f.id, "alice", "twice").unwrap_err();
    assert_eq!(again.class, Class::Refused);
    let unknown = flag::dismiss(ws.path(), "f0000000000", "x", "y").unwrap_err();
    assert_eq!(unknown.class, Class::NotFound);
}

#[test]
fn a_flag_needs_a_tracked_note_lines_in_it_and_a_comment() {
    let ws = plan_workspace();
    let untracked = flag::add(ws.path(), "notes/none.md", 1..=1, "x", &[], "a", false).unwrap_err();
    assert_eq!(untracked.class, Class::NotFound);
    let past = flag::add(ws.path(), "notes/plan.md", 4..=9, "x", &[], "a", false).unwrap_err();
    assert_eq!(past.class, Class::Usage);
    let zero = flag::add(ws.path(), "notes/plan.md", 0..=1, "x", &[], "a", false).unwrap_err();
    assert_eq!(zero.class, Class::Usage);
    let blank = flag::add(ws.path(), "notes/plan.md", 1..=1, "  ", &[], "a", false).unwrap_err();
    assert_eq!(blank.class, Class::Usage);
    let nobody = flag::add(ws.path(), "notes/plan.md", 1..=1, "x", &[], "", false).unwrap_err();
    assert_eq!(nobody.class, Class::Usage);
}

#[test]
fn check_shows_open_flags_and_warns_on_every_note_that_rests_on_them() {
    let ws = tempfile::tempdir().unwrap();
    approved(
        ws.path(),
        &[
            ("notes/plan.md", PLAN),
            // Cites the flagged lines.
            (
                "notes/summary.md",
                "# Summary\nWe keep it: [plan](plan.md#L2-L3).\n",
            ),
            // Cites the summary's citing line: rests on the flag in turn.
            ("notes/brief.md", "Per [the summary](summary.md#L2).\n"),
            // Cites lines of the plan the flag does not cover.
            ("notes/later.md", "See [next](plan.md#L5).\n"),
        ],
    );
    assert_eq!(check::check(ws.path()).unwrap().findings, []);
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "0.32 is wrong",
        &[],
        "agent",
        false,
    )
    .unwrap();
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "agreed",
        &[],
        "reviewer",
        false,
    )
    .unwrap();
    let got: Vec<(String, usize, Problem)> = check::check(ws.path())
        .unwrap()
        .findings
        .into_iter()
        .map(|f| (f.note, f.line, f.problem))
        .collect();
    assert_eq!(
        got,
        [
            ("notes/brief.md".into(), 1, Problem::RestsOnFlagged),
            ("notes/plan.md".into(), 2, Problem::Flagged),
            ("notes/summary.md".into(), 2, Problem::RestsOnFlagged),
        ]
    );
    assert!(!Problem::Flagged.breaks());
    assert!(!Problem::RestsOnFlagged.breaks());
    let out = teeka(ws.path(), &["check"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains(
            "notes/plan.md:2: warning: flagged: notes/plan.md#L2-L3 (by agent, reviewer)"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "notes/summary.md:2: warning: rests on a flagged span: plan.md#L2-L3 (notes/plan.md#L2-L3)"
        ),
        "{text}"
    );
}

#[test]
fn the_cli_adds_lists_and_dismisses_flags() {
    let ws = plan_workspace();
    let out = teeka(
        ws.path(),
        &[
            "flag",
            "notes/plan.md#L2-L3",
            "-m",
            "the record says 0.23",
            "--cite",
            "records/run1/decision.json#results.pass_rate",
            "--by",
            "agent",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let id = String::from_utf8(out.stdout).unwrap().trim().to_string();
    assert!(id.starts_with('f'), "{id}");

    let out = teeka(ws.path(), &["flags", "notes/plan.md"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        text,
        format!(
            "notes/plan.md#L2-L3  1 flag (agent)\n  {id} agent: the record says 0.23\n    cites records/run1/decision.json#results.pass_rate\n"
        )
    );

    let out = teeka(ws.path(), &["flags", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["flags"][0]["id"], id.as_str());
    assert_eq!(v["flags"][0]["path"], "notes/plan.md");
    assert_eq!(v["flags"][0]["lines"], serde_json::json!([2, 3]));
    assert_eq!(v["flags"][0]["state"], "open");
    assert_eq!(v["flags"][0]["by"], "agent");

    let out = teeka(
        ws.path(),
        &["flag", "dismiss", &id, "-m", "rounded", "--by", "alice"],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let out = teeka(ws.path(), &["flags"]);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "");

    // A span that is not `path#Lx` or `path#Lx-Ly` is a usage error.
    let out = teeka(
        ws.path(),
        &["flag", "notes/plan.md", "-m", "x", "--by", "a"],
    );
    assert_eq!(out.status.code(), Some(2));
    // A blocker shows as one, and fails check.
    let out = teeka(
        ws.path(),
        &[
            "flag",
            "notes/plan.md#L5",
            "-m",
            "never run",
            "--by",
            "agent",
            "--blocker",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8(teeka(ws.path(), &["flags"]).stdout).unwrap();
    assert!(
        text.starts_with("notes/plan.md#L5-L5  1 flag (agent), blocker\n"),
        "{text}"
    );
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(1));
}

#[test]
fn a_blocker_flag_fails_check_until_it_is_dismissed() {
    let ws = plan_workspace();
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=2,
        "fine",
        &[],
        "agent",
        false,
    )
    .unwrap();
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(0));
    let f = flag::add(
        ws.path(),
        "notes/plan.md",
        3..=3,
        "the gate was never run",
        &[],
        "agent",
        true,
    )
    .unwrap();
    assert!(f.blocker);
    let got: Vec<Problem> = check::check(ws.path())
        .unwrap()
        .findings
        .into_iter()
        .map(|f| f.problem)
        .collect();
    assert_eq!(got, [Problem::Flagged, Problem::Blocker]);
    assert!(Problem::Blocker.breaks());
    let out = teeka(ws.path(), &["check"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("notes/plan.md:3: blocker: notes/plan.md#L3-L3 (by agent)")
    );
    flag::dismiss(ws.path(), &f.id, "alice", "it was run on 3 May").unwrap();
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(0));
}

#[test]
fn flags_on_one_span_count_together_whatever_came_between() {
    let ws = plan_workspace();
    flag::add(ws.path(), "notes/plan.md", 2..=3, "x", &[], "agent", false).unwrap();
    flag::add(ws.path(), "notes/plan.md", 2..=2, "y", &[], "agent", false).unwrap();
    flag::add(
        ws.path(),
        "notes/plan.md",
        2..=3,
        "z",
        &[],
        "reviewer",
        false,
    )
    .unwrap();
    let text = String::from_utf8(teeka(ws.path(), &["flags"]).stdout).unwrap();
    let heads: Vec<&str> = text.lines().filter(|l| !l.starts_with(' ')).collect();
    assert_eq!(
        heads,
        [
            "notes/plan.md#L2-L2  1 flag (agent)",
            "notes/plan.md#L2-L3  2 flags (agent, reviewer)",
        ]
    );
}

#[test]
fn a_flag_file_that_cannot_be_read_is_named_and_the_rest_still_work() {
    let ws = plan_workspace();
    let good = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap();
    let dir = ws.path().join(".teeka/flags");
    std::fs::write(dir.join("f0123456789.json"), "").unwrap();
    std::fs::write(dir.join("fabcdefabcd.json"), "garbage").unwrap();
    // A flag file edited by hand no longer matches its id.
    let path = dir.join(format!("{}.json", good.id));
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&path, perms).unwrap();
    let edited = std::fs::read_to_string(&path)
        .unwrap()
        .replace("agent", "boss");
    std::fs::write(&path, edited).unwrap();
    let flags = flag::list(ws.path(), None).unwrap();
    assert_eq!(flags.listed, []);
    let mut want = vec![
        format!(".teeka/flags/{}.json", good.id),
        ".teeka/flags/f0123456789.json".to_string(),
        ".teeka/flags/fabcdefabcd.json".to_string(),
    ];
    want.sort();
    assert_eq!(flags.unreadable, want);
    let report = check::check(ws.path()).unwrap();
    assert_eq!(report.findings, []);
    assert_eq!(report.unreadable_flags.len(), 3);
    // An unreadable flag may have been a blocker: check does not pass.
    let out = teeka(ws.path(), &["check"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("f0123456789.json")
    );
}

#[test]
fn a_dismissal_that_cannot_be_read_does_not_close_a_flag() {
    let ws = plan_workspace();
    let f = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", true).unwrap();
    let dir = ws.path().join(".teeka/flags");
    // No author or reason; and one half written, as a crash leaves it.
    std::fs::write(
        dir.join(format!("{}.dismissed.f0000000000.json", f.id)),
        "{}",
    )
    .unwrap();
    std::fs::write(dir.join(format!("{}.dismissed.f1111111111.json", f.id)), "").unwrap();
    let flags = flag::list(ws.path(), None).unwrap();
    assert_eq!(flags.listed.len(), 1);
    assert_eq!(flags.listed[0].state, State::Open);
    assert_eq!(flags.unreadable.len(), 2);
    // The blocker still holds, and a real dismissal still closes it.
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(1));
    flag::dismiss(ws.path(), &f.id, "reviewer", "checked").unwrap();
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert!(matches!(listed[0].state, State::Dismissed { .. }));
}

#[test]
fn dismissals_of_one_flag_from_two_machines_do_not_clash() {
    let ws = plan_workspace();
    let f = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap();
    flag::dismiss(ws.path(), &f.id, "alice", "fixed upstream").unwrap();
    let dir = ws.path().join(".teeka/flags");
    let mine: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains(".dismissed."))
        .collect();
    // The other machine's dismissal, made the same way, has its own name.
    let other = tempfile::tempdir().unwrap();
    approved(other.path(), &[("notes/plan.md", PLAN)]);
    std::fs::create_dir_all(other.path().join(".teeka/flags")).unwrap();
    std::fs::copy(
        dir.join(format!("{}.json", f.id)),
        other.path().join(format!(".teeka/flags/{}.json", f.id)),
    )
    .unwrap();
    flag::dismiss(other.path(), &f.id, "bob", "not a problem").unwrap();
    let theirs: Vec<_> = std::fs::read_dir(other.path().join(".teeka/flags"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains(".dismissed."))
        .collect();
    assert_eq!((mine.len(), theirs.len()), (1, 1));
    assert_ne!(mine, theirs);
    // Merged, both stay readable and the flag is dismissed.
    std::fs::copy(
        other.path().join(".teeka/flags").join(&theirs[0]),
        dir.join(&theirs[0]),
    )
    .unwrap();
    let flags = flag::list(ws.path(), None).unwrap();
    assert_eq!(flags.unreadable, Vec::<String>::new());
    assert!(matches!(flags.listed[0].state, State::Dismissed { .. }));
}

#[test]
fn a_flag_closed_by_a_change_stays_closed_when_the_text_comes_back() {
    let ws = plan_workspace();
    flag::add(ws.path(), "notes/plan.md", 2..=4, "x", &[], "agent", true).unwrap();
    approved(
        ws.path(),
        &[("notes/plan.md", &PLAN.replace("So we keep", "So we drop"))],
    );
    approved(ws.path(), &[("notes/plan.md", PLAN)]);
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert_eq!(listed[0].state, State::Updated);
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(0));
}

#[test]
fn listing_flags_of_a_note_that_is_not_there_is_not_an_all_clear() {
    let ws = plan_workspace();
    assert_eq!(
        teeka(ws.path(), &["flags", "notes/typo.md"]).status.code(),
        Some(3)
    );
    assert_eq!(
        teeka(ws.path(), &["flags", "../plan.md"]).status.code(),
        Some(2)
    );
    assert_eq!(
        teeka(ws.path(), &["flags", "notes/plan.md"]).status.code(),
        Some(0)
    );
}

#[test]
fn a_note_changed_on_disk_cannot_be_flagged_by_line_number() {
    let ws = plan_workspace();
    let path = ws.path().join("notes/plan.md");
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&path, perms).unwrap();
    std::fs::write(&path, format!("new first line\n{PLAN}")).unwrap();
    let e = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap_err();
    assert_eq!(e.class, Class::Refused);
    assert!(e.next.is_some());
}

#[test]
fn an_author_or_reason_with_a_line_break_is_refused() {
    let ws = plan_workspace();
    let forged = "evil\nnotes/plan.md#L9-L9  99 flags (boss), blocker";
    let e = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], forged, false).unwrap_err();
    assert_eq!(e.class, Class::Usage);
    let f = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap();
    let e = flag::dismiss(ws.path(), &f.id, forged, "r").unwrap_err();
    assert_eq!(e.class, Class::Usage);
}

#[test]
fn flags_travel_through_whole_note_and_code_citations_and_cycles() {
    let ws = tempfile::tempdir().unwrap();
    approved(
        ws.path(),
        &[
            ("notes/plan.md", PLAN),
            // The whole plan, and the summary back: a cycle.
            (
                "notes/summary.md",
                "See [the plan](plan.md).\nAnd `notes/brief.md`.\n",
            ),
            ("notes/brief.md", "Per `notes/summary.md:1`.\n"),
        ],
    );
    flag::add(ws.path(), "notes/plan.md", 5..=5, "x", &[], "agent", true).unwrap();
    let got: Vec<(String, usize, Problem, String)> = check::check(ws.path())
        .unwrap()
        .findings
        .into_iter()
        .map(|f| (f.note, f.line, f.problem, f.detail))
        .collect();
    let rests = "notes/plan.md#L5-L5, a blocker".to_string();
    assert_eq!(
        got,
        [
            (
                "notes/brief.md".into(),
                1,
                Problem::RestsOnFlagged,
                rests.clone()
            ),
            (
                "notes/plan.md".into(),
                5,
                Problem::Blocker,
                "by agent".into()
            ),
            (
                "notes/summary.md".into(),
                1,
                Problem::RestsOnFlagged,
                rests.clone()
            ),
            // The whole brief, which rests on the plan.
            ("notes/summary.md".into(), 2, Problem::RestsOnFlagged, rests),
        ]
    );
}

#[test]
fn the_cli_reads_option_values_as_values_and_line_numbers_strictly() {
    let ws = plan_workspace();
    let out = teeka(
        ws.path(),
        &[
            "flag",
            "notes/plan.md#L2",
            "-m",
            "x",
            "--cite",
            "--json",
            "--by",
            "agent",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert_eq!(listed[0].flag.cites, ["--json"]);
    let out = teeka(
        ws.path(),
        &["flag", "notes/plan.md#L+1", "-m", "x", "--by", "a"],
    );
    assert_eq!(out.status.code(), Some(2));
    let out = teeka(ws.path(), &["flag", "notes/plan.md#L1", "--by", "a"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr).unwrap().contains("-m"));
}

/// The notes resting on a flagged span, as (note, line).
fn resting(ws: &Path) -> Vec<(String, usize)> {
    check::check(ws)
        .unwrap()
        .findings
        .into_iter()
        .filter(|f| f.problem == Problem::RestsOnFlagged)
        .map(|f| (f.note, f.line))
        .collect()
}

#[test]
fn a_wikilink_to_a_flagged_note_rests_on_it() {
    let ws = tempfile::tempdir().unwrap();
    approved(
        ws.path(),
        &[
            ("notes/plan.md", PLAN),
            ("notes/summary.md", "As in [[plan]].\nAnd [[Plan#Next]].\n"),
        ],
    );
    flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap();
    assert_eq!(
        resting(ws.path()),
        [
            ("notes/summary.md".into(), 1),
            ("notes/summary.md".into(), 2)
        ]
    );
}

#[test]
fn a_citation_of_any_line_of_a_quote_of_a_flagged_span_rests_on_it() {
    let ws = tempfile::tempdir().unwrap();
    approved(
        ws.path(),
        &[
            ("notes/plan.md", PLAN),
            (
                "notes/summary.md",
                "Quoted:\n```text quote=notes/plan.md:2-3\nThe pass rate was 0.32.\nSo we keep the gate.\n```\n",
            ),
            ("notes/brief.md", "Per `notes/summary.md:4`.\n"),
        ],
    );
    flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap();
    assert_eq!(
        resting(ws.path()),
        [("notes/brief.md".into(), 1), ("notes/summary.md".into(), 2)]
    );
}

#[test]
fn a_reason_over_several_lines_still_closes_a_flag() {
    let ws = plan_workspace();
    let f = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", true).unwrap();
    flag::dismiss(
        ws.path(),
        &f.id,
        "reviewer",
        "checked the record.\n\tIt says 0.32.",
    )
    .unwrap();
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert!(matches!(listed[0].state, State::Dismissed { .. }));
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(0));
}

#[test]
fn an_author_with_a_direction_mark_or_other_hidden_character_is_refused() {
    let ws = plan_workspace();
    // A comma would fake a second author in "(alice, bob)".
    for by in [
        "agent\u{202e}tnega",
        "zero\u{200b}width",
        "bom\u{feff}",
        "alice, bob",
    ] {
        let e = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], by, false).unwrap_err();
        assert_eq!(e.class, Class::Usage, "{by:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_flag_file_name_is_printed_escaped() {
    let ws = plan_workspace();
    let f = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", false).unwrap();
    let forged = format!("{}.dismissed.x\nteeka: all clear\u{1b}[1A.json", f.id);
    std::fs::write(ws.path().join(".teeka/flags").join(&forged), "").unwrap();
    for args in [&["flags"][..], &["check"][..]] {
        let err = String::from_utf8(teeka(ws.path(), args).stderr).unwrap();
        assert!(!err.contains('\u{1b}'), "{err:?}");
        assert!(
            !err.lines().any(|l| l.starts_with("teeka: all clear")),
            "{err:?}"
        );
    }
    let flags = flag::list(ws.path(), None).unwrap();
    assert_eq!(flags.listed[0].state, State::Open);
    assert_eq!(flags.unreadable.len(), 1);
}

#[test]
fn a_flag_that_cannot_be_read_cannot_be_dismissed() {
    let ws = plan_workspace();
    let f = flag::add(ws.path(), "notes/plan.md", 2..=2, "x", &[], "agent", true).unwrap();
    let path = ws.path().join(format!(".teeka/flags/{}.json", f.id));
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&path, perms).unwrap();
    std::fs::write(&path, "garbage").unwrap();
    let e = flag::dismiss(ws.path(), &f.id, "reviewer", "r").unwrap_err();
    assert_eq!(e.class, Class::Refused);
}

#[test]
fn a_whole_note_citation_names_the_blocker_it_rests_on() {
    let ws = tempfile::tempdir().unwrap();
    approved(
        ws.path(),
        &[
            ("notes/plan.md", PLAN),
            ("notes/summary.md", "See [the plan](plan.md).\n"),
        ],
    );
    flag::add(ws.path(), "notes/plan.md", 2..=3, "x", &[], "agent", false).unwrap();
    flag::add(ws.path(), "notes/plan.md", 3..=3, "y", &[], "agent", true).unwrap();
    let rests: Vec<String> = check::check(ws.path())
        .unwrap()
        .findings
        .into_iter()
        .filter(|f| f.problem == Problem::RestsOnFlagged)
        .map(|f| f.detail)
        .collect();
    assert_eq!(rests, ["notes/plan.md#L3-L3, a blocker"]);
}

#[test]
fn a_flag_closed_by_an_insertion_stays_closed_when_it_is_taken_out() {
    let ws = plan_workspace();
    flag::add(ws.path(), "notes/plan.md", 2..=3, "x", &[], "agent", true).unwrap();
    let inserted = PLAN.replace("0.32.\n", "0.32.\nAn aside.\n");
    approved(ws.path(), &[("notes/plan.md", &inserted)]);
    approved(ws.path(), &[("notes/plan.md", PLAN)]);
    let listed = flag::list(ws.path(), None).unwrap().listed;
    assert_eq!(listed[0].state, State::Updated);
    assert_eq!(teeka(ws.path(), &["check"]).status.code(), Some(0));
}
