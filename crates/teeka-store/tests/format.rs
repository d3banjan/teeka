//! `.teeka/format` records the layout of the store, so a workspace made by
//! one teeka keeps working with the next: an older store is upgraded when
//! it is opened, a newer one is refused and left as it was.

use teeka_store::{Channel, Error, FORMAT, STORE_DIR, Store};

fn format_of(ws: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(ws.join(STORE_DIR).join("format")).ok()
}

#[test]
fn a_new_store_records_its_format() {
    let ws = tempfile::tempdir().unwrap();
    Store::open(ws.path()).unwrap();
    assert_eq!(format_of(ws.path()), Some(format!("{FORMAT}\n")));
}

#[test]
fn a_store_from_before_formats_were_recorded_is_upgraded_and_keeps_its_notes() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes.md", "one\ntwo\n").unwrap();
    drop(store);
    std::fs::remove_file(ws.path().join(STORE_DIR).join("format")).unwrap();
    let store = Store::open(ws.path()).unwrap();
    assert_eq!(format_of(ws.path()), Some(format!("{FORMAT}\n")));
    let r = store.render("notes.md", Channel::Main).unwrap();
    assert_eq!(r.text(), "one\ntwo\n");
}

#[test]
fn a_newer_store_is_refused_and_left_untouched() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("notes.md", "one\n").unwrap();
    drop(store);
    let newer = FORMAT + 1;
    std::fs::write(
        ws.path().join(STORE_DIR).join("format"),
        format!("{newer}\n"),
    )
    .unwrap();
    let pristine = ws.path().join(STORE_DIR).join("pristine");
    std::fs::remove_dir_all(&pristine).unwrap();
    match Store::open(ws.path()) {
        Err(Error::NewerFormat { found, supported }) => {
            assert_eq!((found, supported), (u64::from(newer), FORMAT));
        }
        other => panic!("expected NewerFormat, got {:?}", other.map(|_| ())),
    }
    // Not even the pristine, a cache this teeka would rebuild, is made.
    assert!(!pristine.exists());
    assert_eq!(format_of(ws.path()), Some(format!("{newer}\n")));
}

#[test]
fn an_unreadable_format_is_an_error_not_a_guess() {
    let ws = tempfile::tempdir().unwrap();
    Store::open(ws.path()).unwrap();
    std::fs::write(ws.path().join(STORE_DIR).join("format"), "one\n").unwrap();
    assert!(matches!(Store::open(ws.path()), Err(Error::BadFormat(f)) if f == "one"));
}

#[test]
fn only_a_plain_number_is_a_format() {
    let ws = tempfile::tempdir().unwrap();
    Store::open(ws.path()).unwrap();
    let format = ws.path().join(STORE_DIR).join("format");
    for text in ["", "+1", "1.0", "-1", "one"] {
        std::fs::write(&format, text).unwrap();
        assert!(
            matches!(Store::open(ws.path()), Err(Error::BadFormat(_))),
            "{text:?}"
        );
    }
    // More digits than any count: newer than any teeka, not unreadable.
    std::fs::write(&format, "99999999999999999999999\n").unwrap();
    assert!(matches!(
        Store::open(ws.path()),
        Err(Error::NewerFormat {
            found: u64::MAX,
            ..
        })
    ));
    // Spaces and a newline around the number are fine.
    std::fs::write(&format, format!(" {FORMAT} \n")).unwrap();
    Store::open(ws.path()).unwrap();
}

#[test]
fn checking_the_format_where_there_is_no_store_makes_none() {
    let ws = tempfile::tempdir().unwrap();
    let root = teeka_store::handle::Root::open(ws.path()).unwrap();
    teeka_store::upgrade_format(&root, false).unwrap();
    assert!(!ws.path().join(STORE_DIR).exists());
}

#[test]
fn runs_upgrading_one_store_at_once_all_leave_a_whole_format() {
    let ws = tempfile::tempdir().unwrap();
    Store::open(ws.path()).unwrap();
    let format = ws.path().join(STORE_DIR).join("format");
    for _ in 0..30 {
        std::fs::remove_file(&format).unwrap();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let root = teeka_store::handle::Root::open(ws.path()).unwrap();
                    for _ in 0..5 {
                        teeka_store::upgrade_format(&root, true).unwrap();
                    }
                });
            }
        });
        assert_eq!(format_of(ws.path()), Some(format!("{FORMAT}\n")));
    }
    // No writer's file is left behind.
    let names: Vec<_> = std::fs::read_dir(ws.path().join(STORE_DIR))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert_eq!(names, Vec::<String>::new());
}
