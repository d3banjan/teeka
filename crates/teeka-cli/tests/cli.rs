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

#[test]
fn bad_usage_exits_2() {
    let s = Command::new(env!("CARGO_BIN_EXE_teeka")).status().unwrap();
    assert_eq!(s.code(), Some(2));
}
