//! `teeka settings`: show, get, set, unset and history over the
//! workspace's change log.

use std::path::Path;
use std::process::{Command, Output};

fn teeka(ws: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teeka"))
        .args(args)
        .current_dir(ws)
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

const CUTOFF: &str = "dedupe.similarity_cutoff";

#[test]
fn a_fresh_workspace_shows_defaults_and_writes_nothing() {
    let ws = tempfile::tempdir().unwrap();
    assert_eq!(
        stdout(&teeka(ws.path(), &["settings", "get", CUTOFF])),
        "0.34\n"
    );
    let show = stdout(&teeka(ws.path(), &["settings", "show"]));
    assert!(
        show.starts_with("dedupe.similarity_cutoff = 0.34 (default)\n"),
        "{show}"
    );
    assert!(!ws.path().join(".teeka").exists());
}

#[test]
fn set_then_unset_is_logged_with_reasons() {
    let ws = tempfile::tempdir().unwrap();
    stdout(&teeka(
        ws.path(),
        &[
            "settings",
            "set",
            CUTOFF,
            "0.45",
            "-m",
            "too many false merges",
        ],
    ));
    assert_eq!(
        stdout(&teeka(ws.path(), &["settings", "get", CUTOFF])),
        "0.45\n"
    );
    let show = stdout(&teeka(ws.path(), &["settings", "show", CUTOFF]));
    assert!(
        show.starts_with("dedupe.similarity_cutoff = 0.45 (user; default 0.34)\n"),
        "{show}"
    );

    stdout(&teeka(
        ws.path(),
        &["settings", "unset", CUTOFF, "-m", "default is fine"],
    ));
    assert_eq!(
        stdout(&teeka(ws.path(), &["settings", "get", CUTOFF])),
        "0.34\n"
    );

    let history = stdout(&teeka(ws.path(), &["settings", "history", CUTOFF]));
    let lines: Vec<_> = history.lines().collect();
    assert_eq!(lines.len(), 2, "{history}");
    assert!(
        lines[0].ends_with("\tuser\t- -> 0.45\tteeka settings\ttoo many false merges"),
        "{history}"
    );
    assert!(
        lines[1].ends_with("\tuser\t0.45 -> -\tteeka settings\tdefault is fine"),
        "{history}"
    );

    let log = std::fs::read_to_string(ws.path().join(".teeka/settings.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 2);
}

#[test]
fn refused_changes_fail_and_leave_the_log_alone() {
    let ws = tempfile::tempdir().unwrap();
    for args in [
        &["settings", "set", CUTOFF, "0.45"][..],
        &["settings", "set", CUTOFF, "1.5", "-m", "why"],
        &["settings", "set", CUTOFF, "abc", "-m", "why"],
        &["settings", "set", "dedupe.nope", "0.5", "-m", "why"],
        &["settings", "unset", CUTOFF, "-m", "nothing set"],
    ] {
        let o = teeka(ws.path(), args);
        assert!(!o.status.success(), "{args:?}");
    }
    // Not even the folder the log would go in.
    assert!(!ws.path().join(".teeka").exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_log_is_neither_read_nor_written() {
    let ws = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let target = elsewhere.path().join("settings.jsonl");
    std::fs::write(&target, "").unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    std::os::unix::fs::symlink(&target, ws.path().join(".teeka/settings.jsonl")).unwrap();
    assert!(
        !teeka(ws.path(), &["settings", "get", CUTOFF])
            .status
            .success()
    );
    let o = teeka(ws.path(), &["settings", "set", CUTOFF, "0.5", "-m", "why"]);
    assert!(!o.status.success());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
}

#[test]
fn a_log_without_a_final_newline_stays_one_change_per_line() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    let first = r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":0.45,"was":null,"by":"me","why":"ok"}"#;
    std::fs::write(ws.path().join(".teeka/settings.jsonl"), first).unwrap();
    stdout(&teeka(
        ws.path(),
        &["settings", "set", CUTOFF, "0.5", "-m", "why"],
    ));
    assert_eq!(
        stdout(&teeka(ws.path(), &["settings", "get", CUTOFF])),
        "0.5\n"
    );
    let log = std::fs::read_to_string(ws.path().join(".teeka/settings.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
}

#[test]
fn concurrent_changes_are_all_kept() {
    let ws = tempfile::tempdir().unwrap();
    let values: Vec<String> = (1..=8).map(|i| format!("0.{i}")).collect();
    let runs: Vec<_> = values
        .iter()
        .map(|v| {
            Command::new(env!("CARGO_BIN_EXE_teeka"))
                .args(["settings", "set", CUTOFF, v, "-m", "race"])
                .current_dir(ws.path())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut r in runs {
        assert!(r.wait().unwrap().success());
    }
    let history = stdout(&teeka(ws.path(), &["settings", "history", CUTOFF]));
    assert_eq!(history.lines().count(), 8, "{history}");
    // Each change is stamped once it holds the lock, so the times follow
    // the order of the lines.
    let times: Vec<jiff::Timestamp> = history
        .lines()
        .map(|l| l.split('\t').next().unwrap().parse().unwrap())
        .collect();
    assert!(times.is_sorted(), "{history}");
    assert!(!ws.path().join(".teeka/settings.lock").exists());
}

#[test]
fn a_lock_left_behind_is_named_and_nothing_is_written() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    std::fs::write(ws.path().join(".teeka/settings.lock"), "").unwrap();
    let o = teeka(ws.path(), &["settings", "set", CUTOFF, "0.5", "-m", "why"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("settings.lock"));
    assert!(!ws.path().join(".teeka/settings.jsonl").exists());
    // Reading needs no lock.
    assert_eq!(
        stdout(&teeka(ws.path(), &["settings", "get", CUTOFF])),
        "0.34\n"
    );
}

#[test]
fn history_keeps_one_change_per_line_whatever_the_reason_holds() {
    let ws = tempfile::tempdir().unwrap();
    stdout(&teeka(
        ws.path(),
        &[
            "settings",
            "set",
            CUTOFF,
            "0.5",
            "-m",
            "two\tparts\nand a line",
        ],
    ));
    let history = stdout(&teeka(ws.path(), &["settings", "history", CUTOFF]));
    assert_eq!(history.lines().count(), 1, "{history}");
    assert!(
        history.ends_with("\tteeka settings\ttwo\\tparts\\nand a line\n"),
        "{history}"
    );
}

#[test]
fn lines_a_newer_teeka_wrote_are_named_kept_and_do_not_block_changes() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    let newer = r#"{"at":"t","key":"dedupe.renamed_later","layer":"user","value":0.5,"was":null,"by":"me","why":"ok"}"#;
    std::fs::write(
        ws.path().join(".teeka/settings.jsonl"),
        format!("{newer}\n"),
    )
    .unwrap();
    let o = teeka(ws.path(), &["settings", "get", CUTOFF]);
    assert_eq!(stdout(&o), "0.34\n");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("line 1") && err.contains("dedupe.renamed_later"),
        "{err}"
    );
    stdout(&teeka(
        ws.path(),
        &["settings", "set", CUTOFF, "0.5", "-m", "why"],
    ));
    let log = std::fs::read_to_string(ws.path().join(".teeka/settings.jsonl")).unwrap();
    assert!(log.starts_with(newer), "{log}");
    assert_eq!(log.lines().count(), 2, "{log}");
}

#[test]
fn tune_is_not_implemented_yet() {
    let ws = tempfile::tempdir().unwrap();
    let o = teeka(ws.path(), &["tune"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("not implemented"));
}

#[test]
fn a_stored_value_outside_today_s_range_is_named_and_falls_back() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    std::fs::write(
        ws.path().join(".teeka/settings.jsonl"),
        r#"{"at":"t","key":"dedupe.similarity_cutoff","layer":"user","value":7,"was":null,"by":"me","why":"when the range was wider"}
"#,
    )
    .unwrap();
    let get = teeka(ws.path(), &["settings", "get", CUTOFF]);
    assert_eq!(stdout(&get), "0.34\n");
    let err = String::from_utf8_lossy(&get.stderr);
    assert_eq!(
        err,
        "teeka: user value ignored, dedupe.similarity_cutoff: 7 is outside 0..=1\n"
    );
    // A change in range replaces it.
    stdout(&teeka(
        ws.path(),
        &["settings", "set", CUTOFF, "0.5", "-m", "back in range"],
    ));
    assert_eq!(
        stdout(&teeka(ws.path(), &["settings", "get", CUTOFF])),
        "0.5\n"
    );
}

#[test]
fn a_change_without_a_reason_says_so_and_m_goes_anywhere() {
    let ws = tempfile::tempdir().unwrap();
    for args in [
        &["settings", "set", CUTOFF, "0.45"][..],
        &["settings", "set", CUTOFF, "0.45", "-m"],
        &["settings", "unset", CUTOFF],
    ] {
        let o = teeka(ws.path(), args);
        assert!(!o.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains("needs a reason"), "{args:?}: {err}");
        assert!(!err.contains("usage"), "{args:?}: {err}");
    }
    stdout(&teeka(
        ws.path(),
        &[
            "settings",
            "set",
            "-m",
            "too many false merges",
            CUTOFF,
            "0.45",
        ],
    ));
    stdout(&teeka(
        ws.path(),
        &["settings", "set", CUTOFF, "-m", "fewer", "0.5"],
    ));
    stdout(&teeka(
        ws.path(),
        &["settings", "unset", "-m", "default is fine", CUTOFF],
    ));
    let history = stdout(&teeka(ws.path(), &["settings", "history", CUTOFF]));
    assert_eq!(history.lines().count(), 3, "{history}");
    assert!(history.contains("too many false merges"), "{history}");
    assert!(history.contains("- -> 0.45"), "{history}");
    assert!(history.contains("0.45 -> 0.5"), "{history}");
}

#[test]
fn history_escapes_every_control_character() {
    let ws = tempfile::tempdir().unwrap();
    // An escape sequence that would recolour or clear the terminal, a
    // bell, a backspace and DEL.
    stdout(&teeka(
        ws.path(),
        &[
            "settings",
            "set",
            CUTOFF,
            "0.5",
            "-m",
            "a\u{1b}[2Jb\u{7}c\u{8}d\u{7f}e\u{85}f",
        ],
    ));
    let history = stdout(&teeka(ws.path(), &["settings", "history", CUTOFF]));
    let line = history.lines().next().unwrap();
    assert!(
        !line.chars().any(|c| c.is_control() && c != '\t'),
        "{line:?}"
    );
    assert!(
        line.ends_with("a\\u{1b}[2Jb\\u{7}c\\u{8}d\\u{7f}e\\u{85}f"),
        "{line:?}"
    );
}

#[test]
fn a_skipped_line_s_name_is_escaped_too() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    std::fs::write(
        ws.path().join(".teeka/settings.jsonl"),
        r#"{"at":"t","key":"x\u001b[2J","layer":"user","value":0.5,"was":null,"by":"me","why":"ok"}
"#,
    )
    .unwrap();
    let o = teeka(ws.path(), &["settings", "get", CUTOFF]);
    assert_eq!(stdout(&o), "0.34\n");
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(err.contains("x\\u{1b}[2J"), "{err:?}");
    assert!(!err.contains('\u{1b}'), "{err:?}");
}

#[test]
fn history_escapes_the_time_and_bidi_overrides_too() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join(".teeka")).unwrap();
    std::fs::write(
        ws.path().join(".teeka/settings.jsonl"),
        r#"{"at":"\u001b[2Jx\ty","key":"dedupe.similarity_cutoff","layer":"user","value":0.5,"was":null,"by":"me","why":"a\u202eb\u2028c"}
"#,
    )
    .unwrap();
    let history = stdout(&teeka(ws.path(), &["settings", "history", CUTOFF]));
    assert_eq!(
        history,
        "\\u{1b}[2Jx\\ty\tuser\t- -> 0.5\tme\ta\\u{202e}b\\u{2028}c\n"
    );
}
