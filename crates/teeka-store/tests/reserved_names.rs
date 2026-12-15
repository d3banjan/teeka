//! Names starting with `.teeka` are the store's own, in any letter case:
//! on a case-insensitive file system `.Teeka` is the same directory.

use teeka_store::{Error, Store};

#[test]
fn the_store_s_own_name_is_refused_in_any_case() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    // `TEEKA~1` is the short name Windows may give `.teeka`, and macOS
    // (HFS+) ignores code points such as U+200C when it compares names.
    for path in [
        ".teeka/x.md",
        ".Teeka/x.md",
        "a/.TEEKA-new.x.md",
        "TEEKA~1/x.md",
        "teeka~12",
        ".tee\u{200c}ka/x.md",
        "\u{feff}.teeka/x.md",
    ] {
        assert!(
            matches!(store.track(path, "x\n"), Err(Error::BadPath(_))),
            "{path:?}"
        );
    }
    for path in ["teeka/x.md", "teeka~notes.md", "my.teeka.md"] {
        store.track(path, "x\n").unwrap();
    }
}

#[test]
fn names_windows_cannot_hold_are_refused() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    for path in [
        "CON.md",
        "notes/nul",
        "Com1.txt",
        "nul .md",
        "COM1 .txt",
        "lpt9.md",
        "COM¹.md",
        "lpt³.md",
        "CONIN$",
        "conout$.txt",
        "a?.md",
        "a*b.md",
        "q\"x.md",
        "<x>.md",
        "a|b.md",
        "tab\there.md",
        "trailing.",
        "notes /x.md",
    ] {
        assert!(
            matches!(store.track(path, "x\n"), Err(Error::BadPath(_))),
            "{path:?}"
        );
    }
    for path in ["console.md", "con-notes.md", "com10.md", "a.b.md"] {
        store.track(path, "x\n").unwrap();
    }
}

#[test]
fn names_not_in_unicode_nfc_are_refused() {
    // `é` as `e` plus a combining accent (NFD) and as one character (NFC)
    // are one name to macOS; NFC is the form every system keeps as it is.
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    assert!(matches!(
        store.track("notes/cafe\u{301}.md", "x\n"),
        Err(Error::BadPath(_))
    ));
    assert_eq!(
        teeka_store::canonical("cafe\u{301}/a\u{30a}.md"),
        "caf\u{e9}/\u{e5}.md"
    );
    store.track("notes/caf\u{e9}.md", "x\n").unwrap();
}
