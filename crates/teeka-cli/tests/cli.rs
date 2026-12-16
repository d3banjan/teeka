use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn reanchor_jsonl_round_trip() {
    let input = concat!(
        r#"{"quote":"two","prefix":"one ","suffix":" three","src_start":4,"src_end":7,"text":"zero one two three"}"#,
        "\n",
        r#"{"quote":"two","src_start":4,"src_end":7,"text":"one three"}"#,
        "\n",
        r#"{"quote":"two","src_start":9,"src_end":4,"text":"one two three"}"#,
        "\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .arg("reanchor")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        concat!(
            r#"{"start":9,"end":12,"status":"moved","via":"quote"}"#,
            "\n",
            r#"{"start":null,"end":null,"status":"orphaned","via":"none"}"#,
            "\n",
            // An inverted position is ignored, not a panic.
            r#"{"start":4,"end":7,"status":"moved","via":"quote"}"#,
            "\n",
        )
    );
}

fn reanchor(input: &str) -> (bool, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_teeka"))
        .arg("reanchor")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.success(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn reanchor_through_stored_snapshots() {
    let (ok, out, _) = reanchor(concat!(
        r#"{"snapshot":"r1","text":"one\ntwo cited\n"}"#,
        "\n",
        r#"{"snapshot":"r2","text":"one\nedit\ntwo cited\n"}"#,
        "\n",
        r##"{"snapshot":"r3","text":"# h\none\nedit\ntwo cited\n"}"##,
        "\n",
        r#"{"quote":"two cited","src_start":4,"src_end":13,"history":["r1","r2","r3"]}"#,
        "\n",
        r#"{"clear":true}"#,
        "\n",
    ));
    assert!(ok);
    // Snapshot and clear lines get no answer.
    assert_eq!(
        out,
        concat!(
            r#"{"start":13,"end":22,"status":"moved","via":"history"}"#,
            "\n"
        )
    );
}

#[test]
fn a_replaced_snapshot_is_diffed_afresh() {
    let case = r#"{"quote":"world","src_start":6,"src_end":11,"history":["a","b"]}"#;
    let (ok, out, err) = reanchor(
        &[
            r#"{"snapshot":"a","text":"hello world"}"#,
            r#"{"snapshot":"b","text":"hello"}"#,
            case,
            r#"{"snapshot":"b","text":"hello there world and more"}"#,
            case,
        ]
        .join("\n"),
    );
    assert!(ok, "{err}");
    assert_eq!(
        out,
        concat!(
            r#"{"start":null,"end":null,"status":"orphaned","via":"none"}"#,
            "\n",
            r#"{"start":12,"end":17,"status":"moved","via":"history"}"#,
            "\n",
        )
    );
}

#[test]
fn reanchor_rejects_unknown_or_cleared_snapshots() {
    for input in [
        r#"{"quote":"a","src_start":0,"src_end":1,"history":["r9"]}"#,
        "{\"snapshot\":\"r1\",\"text\":\"a\"}\n{\"clear\":true}\n{\"quote\":\"a\",\"src_start\":0,\"src_end\":1,\"history\":[\"r1\"]}",
        r#"{"quote":"a","src_start":0,"src_end":1,"text":"a","history":[]}"#,
        r#"{"quote":"a","src_start":0,"src_end":1,"history":[]}"#,
        r#"{"clear":false}"#,
    ] {
        let (ok, out, err) = reanchor(input);
        assert!(!ok, "{input}");
        assert!(out.is_empty(), "{input}");
        assert!(err.starts_with("teeka: line "), "{err}");
    }
}

#[test]
fn bad_usage_exits_2() {
    let s = Command::new(env!("CARGO_BIN_EXE_teeka")).status().unwrap();
    assert_eq!(s.code(), Some(2));
}

#[test]
fn a_bad_reanchor_case_says_what_is_wrong_and_what_a_case_holds() {
    for (input, what) in [
        (
            "{\"quote\":\"x\"}\n",
            "missing field `src_start`; a case holds quote, src_start, src_end, and text \
             or history (prefix, suffix and copies optional)",
        ),
        ("nope\n", "not valid JSON"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_teeka"))
            .arg("reanchor")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("teeka: line 1: {what}\n")
        );
    }
}

#[test]
fn one_file_is_counted_as_one_file() {
    let ws = tempfile::tempdir().unwrap();
    let from = tempfile::tempdir().unwrap();
    std::fs::write(from.path().join("a.md"), "one\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_teeka"))
            .args(args)
            .current_dir(ws.path())
            .output()
            .unwrap()
    };
    assert!(
        run(&["propose", "-m", "A", from.path().to_str().unwrap()])
            .status
            .success()
    );
    let out = run(&["approve", "p1"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "approved p1; wrote 1 file, read-only\n"
    );
}
