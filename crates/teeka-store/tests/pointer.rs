//! Section pointers from teeka-core resolved against the store's view.

use teeka_core::anchor::{Options, Snapshot, TextAnchor, anchor};
use teeka_core::pointer::{AnchoredBy, LineGraph, MoveMap, PointerStatus, resolve, section_at};
use teeka_store::{Channel, Store, StoreView, markdown_heading};

/// How many times `anchor`'s full pattern (prefix, quote and suffix) occurs
/// in `text`, overlaps included. More than one means only the stored
/// position tells the copies apart.
fn pattern_count(anchor: &TextAnchor, text: &str) -> usize {
    let q = &anchor.quote;
    let pat: Vec<char> = format!("{}{}{}", q.prefix, q.exact, q.suffix)
        .chars()
        .collect();
    let t: Vec<char> = text.chars().collect();
    if pat.is_empty() || pat.len() > t.len() {
        return 0;
    }
    t.windows(pat.len())
        .filter(|w| *w == pat.as_slice())
        .count()
}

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
    assert_eq!((r.changed, r.removed, r.added, r.unknown), (1, 0, 0, 0));
    assert_eq!(r.lines, Some(3..6), "shifted down by the inserted line");

    let p = resolve(&power, &v1, &MoveMap::new(), &opts);
    assert_eq!(p.status, PointerStatus::Unchanged);
}

#[test]
fn a_renamed_heading_is_a_change_inside_its_section() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let v0 = view(&store);
    let rivers = section_at(&v0, heading(&v0, "## Rivers")).unwrap();

    store
        .record_external("report.md", &DOC.replace("## Rivers", "## Floods"))
        .unwrap();
    let v1 = view(&store);
    let r = resolve(&rivers, &v1, &MoveMap::new(), &Options::default());
    assert_eq!(r.anchored_by, Some(AnchoredBy::RenamedHeading));
    assert_eq!(r.status, PointerStatus::Changed);
    assert_eq!(v1.lines()[r.lines.unwrap().start].text, "## Floods");
    assert_eq!((r.changed, r.removed, r.added), (1, 0, 0));
}

/// Repeated boilerplate is where quote anchors go wrong: their pattern
/// matches every copy and only the stored position separates them. The test
/// pins how many quote anchors on the second copy are ambiguous. Line IDs
/// cannot repeat, since each is a (patch, offset) pair, so the evidence for
/// them is that a section pointer into the second copy keeps pointing at it
/// after the first copy is edited away.
#[test]
fn repeated_boilerplate_is_ambiguous_for_quotes_but_not_for_section_pointers() {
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

    println!("ambiguous quote anchors: {ambiguous_quotes}/{quotes}");
    // The long boilerplate line has the same 32 code points of context in
    // both copies; the short lines still differ at their edges.
    assert_eq!((ambiguous_quotes, quotes), (1, 3));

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
