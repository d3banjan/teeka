//! Section pointers from teeka-core resolved against the store's view.

use teeka_core::anchor::{Options, Snapshot, anchor, pattern_count};
use teeka_core::pointer::{AnchoredBy, LineGraph, MoveMap, PointerStatus, resolve, section_at};
use teeka_store::{Channel, Store, StoreView, markdown_heading};

const DOC: &str = "# Report
Opening line.
## Rivers
The river rose two metres.
Roads closed at noon.
## Power
Most homes have power again.
";

fn view(store: &Store) -> StoreView {
    store
        .view("report.md", Channel::Main, markdown_heading)
        .unwrap()
}

fn heading(v: &StoreView, text: &str) -> usize {
    v.lines().iter().position(|l| l.text == text).unwrap()
}

#[test]
fn an_edit_inside_a_section_counts_its_changed_lines() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let v0 = view(&store);
    let rivers = section_at(&v0, heading(&v0, "## Rivers")).unwrap();
    let power = section_at(&v0, heading(&v0, "## Power")).unwrap();

    let edited = DOC
        .replace("Roads closed at noon.", "Roads reopened at six.")
        .replace("Opening line.", "Opening line.\nA new paragraph.");
    store.record_external("report.md", &edited).unwrap();
    let v1 = view(&store);
    let opts = Options::default();

    let r = resolve(&rivers, &v1, &MoveMap::new(), &opts);
    assert_eq!(r.status, PointerStatus::Changed);
    assert_eq!((r.removed, r.added, r.unknown), (1, 1, 0));
    assert_eq!(r.lines, Some(3..6), "shifted down by the inserted line");

    let p = resolve(&power, &v1, &MoveMap::new(), &opts);
    assert_eq!(p.status, PointerStatus::Unchanged);
}

#[test]
fn a_renamed_heading_falls_back_to_the_first_body_line() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let v0 = view(&store);
    let rivers = section_at(&v0, heading(&v0, "## Rivers")).unwrap();

    store
        .record_external("report.md", &DOC.replace("## Rivers", "## Floods"))
        .unwrap();
    let r = resolve(&rivers, &view(&store), &MoveMap::new(), &Options::default());
    assert_eq!(r.anchored_by, Some(AnchoredBy::FirstBody));
    // The section now starts at its first body line, so the old heading
    // counts as removed and the new one falls outside it.
    assert_eq!(r.status, PointerStatus::Changed);
    assert_eq!((r.removed, r.added), (1, 0));
}

/// Repeated boilerplate is where quote anchors go wrong: their pattern
/// matches every copy and only the stored position separates them. Line IDs
/// never repeat, so a section pointer into the second copy keeps pointing at
/// it after the first copy is edited away. The test tracks both rates.
#[test]
fn repeated_boilerplate_is_ambiguous_for_quotes_but_not_for_line_ids() {
    let block = "## Disclaimer\nFigures are provisional and may be revised later without notice.\nContact the desk for corrections.\n";
    let doc = format!("# Report\n{block}## Body\nThe river rose.\n{block}");
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", &doc).unwrap();
    let v0 = view(&store);

    // Quote anchors on every line of the second copy.
    let opts = Options::default();
    let snap = Snapshot::new(doc.clone());
    let second = v0
        .lines()
        .iter()
        .rposition(|l| l.text == "## Disclaimer")
        .unwrap();
    let mut start = 0;
    let mut quotes = 0;
    let mut ambiguous_quotes = 0;
    for (i, line) in v0.lines().iter().enumerate() {
        let len = line.text.chars().count();
        if i >= second {
            let a = anchor(&snap, start..start + len, &opts).unwrap();
            quotes += 1;
            if pattern_count(&a, &doc) > 1 {
                ambiguous_quotes += 1;
            }
        }
        start += len + 1;
    }

    // Line IDs: one per line, never repeated.
    let mut ids: Vec<_> = v0.lines().iter().map(|l| l.id.clone()).collect();
    let total = ids.len();
    ids.sort();
    ids.dedup();
    let ambiguous_ids = total - ids.len();

    println!(
        "ambiguous quote anchors: {ambiguous_quotes}/{quotes}; ambiguous line IDs: {ambiguous_ids}/{total}"
    );
    assert!(
        ambiguous_quotes > 0,
        "boilerplate should defeat some quotes"
    );
    assert_eq!(ambiguous_ids, 0);

    // Delete the first copy's body: the pointer still finds the second copy.
    let pointer = section_at(&v0, second).unwrap();
    let edited = doc.replacen(
        "Figures are provisional and may be revised later without notice.\nContact the desk for corrections.\n",
        "",
        1,
    );
    store.record_external("report.md", &edited).unwrap();
    let v1 = view(&store);
    let r = resolve(&pointer, &v1, &MoveMap::new(), &opts);
    assert_eq!(r.status, PointerStatus::Unchanged);
    let range = r.lines.unwrap();
    assert_eq!(
        v1.lines()[range.start + 1].text,
        "Figures are provisional and may be revised later without notice."
    );
    assert_eq!(range.start, v1.lines().len() - 3);
}
