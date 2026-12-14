//! Moves: built from the command as a delete then an insert, with a map
//! from each moved line's old ID to its new one.

use pijul_core::changestore::ChangeStore;
use pijul_core::changestore::filesystem::FileSystem;
use pijul_core::pristine::Base32;
use teeka_core::pointer::LineId;
use teeka_store::{Channel, Rendered, STORE_DIR, Store};

const DOC: &str = "# Report
Opening line.
## Rivers
The river rose two metres.
Roads closed at noon.
## Power
Most homes have power again.
";

fn id(r: &Rendered, text: &str) -> LineId {
    r.lines.iter().find(|(_, l)| l == text).unwrap().0.clone()
}

fn metadata(ws: &std::path::Path, hash: &pijul_core::Hash) -> serde_json::Value {
    let changes = FileSystem::from_changes(ws.join(STORE_DIR).join("changes"), 1);
    let change = changes.get_change(hash).unwrap();
    serde_json::from_slice(&change.hashed.metadata).unwrap()
}

#[test]
fn a_move_is_a_delete_then_an_insert_with_an_id_map() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let p = store.open_proposal("Put power first").unwrap();
    let before = store.render("report.md", Channel::Proposal(p)).unwrap();
    let block = id(&before, "## Power")..=id(&before, "Most homes have power again.");

    let [out, inn] = store
        .stage_move(p, "report.md", block, Some(&id(&before, "## Rivers")))
        .unwrap();

    let after = store.render("report.md", Channel::Proposal(p)).unwrap();
    assert_eq!(
        after.text(),
        "# Report\nOpening line.\n## Power\nMost homes have power again.\n## Rivers\nThe river rose two metres.\nRoads closed at noon.\n"
    );
    // Lines that did not move keep their IDs; moved lines are new lines
    // of the insert patch.
    for kept in ["# Report", "## Rivers", "Roads closed at noon."] {
        assert_eq!(id(&before, kept), id(&after, kept));
    }
    assert_eq!(id(&after, "## Power").change, inn.to_base32());

    let out_meta = metadata(ws.path(), &out);
    assert_eq!(out_meta["teeka"]["kind"], "move-out");
    assert_eq!(out_meta["teeka"]["commit"], p.to_string());
    let inn_meta = metadata(ws.path(), &inn);
    assert_eq!(inn_meta["teeka"]["kind"], "move-in");
    // The map pairs each old ID with the offset of its copy in this patch.
    let map: Vec<(String, u64)> = serde_json::from_value(inn_meta["teeka"]["map"].clone()).unwrap();
    let expected: Vec<(String, u64)> = ["## Power", "Most homes have power again."]
        .iter()
        .map(|t| {
            let old = id(&before, t);
            (old.to_string(), id(&after, t).offset)
        })
        .collect();
    assert_eq!(map, expected);
    assert_eq!(store.proposal(p).unwrap().patches, [out, inn]);
}

#[test]
fn a_block_can_move_to_the_end_and_a_bad_block_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let p = store.open_proposal("Rivers last").unwrap();
    let r = store.render("report.md", Channel::Proposal(p)).unwrap();
    let rivers = id(&r, "## Rivers")..=id(&r, "Roads closed at noon.");

    store
        .stage_move(p, "report.md", rivers.clone(), None)
        .unwrap();
    assert_eq!(
        store
            .render("report.md", Channel::Proposal(p))
            .unwrap()
            .text(),
        "# Report\nOpening line.\n## Power\nMost homes have power again.\n## Rivers\nThe river rose two metres.\nRoads closed at noon.\n"
    );
    // The old IDs are gone from the proposal now.
    assert!(matches!(
        store.stage_move(p, "report.md", rivers, None),
        Err(teeka_store::Error::BadBlock(_))
    ));
}

#[test]
fn a_move_keeps_a_missing_final_newline_unless_the_last_line_moves() {
    for (doc, block, before, expected) in [
        // To the end: the old last line gains a newline (a rewrite), and
        // the moved line ends the file without one, as the file did.
        ("a\nb", 0, None, "b\na"),
        // The last line moves up: the line now last already had a newline.
        ("a\nb", 1, Some(0), "b\na\n"),
    ] {
        let ws = tempfile::tempdir().unwrap();
        let mut store = Store::open(ws.path()).unwrap();
        store.track("d.md", doc).unwrap();
        let p = store.open_proposal("Move").unwrap();
        let r = store.render("d.md", Channel::Proposal(p)).unwrap();
        let line = r.lines[block].0.clone();
        let dest = before.map(|i: usize| r.lines[i].0.clone());
        store
            .stage_move(p, "d.md", line.clone()..=line, dest.as_ref())
            .unwrap();
        let after = store.render("d.md", Channel::Proposal(p)).unwrap();
        assert_eq!(after.text(), expected, "{doc:?}");
    }
}

#[test]
fn a_pointer_follows_a_moved_section_before_and_after_approval() {
    use teeka_core::anchor::Options;
    use teeka_core::pointer::{LineGraph, PointerStatus, resolve, section_at};
    use teeka_store::markdown_heading;

    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let v0 = store
        .view("report.md", Channel::Main, markdown_heading)
        .unwrap();
    let at = v0
        .lines()
        .iter()
        .position(|l| l.text == "## Power")
        .unwrap();
    let power = section_at(&v0, at).unwrap();
    let p = store.open_proposal("Put power first").unwrap();
    let r = store.render("report.md", Channel::Proposal(p)).unwrap();
    let block = id(&r, "## Power")..=id(&r, "Most homes have power again.");
    store
        .stage_move(p, "report.md", block, Some(&id(&r, "## Rivers")))
        .unwrap();

    let check = |store: &Store, at: Channel| {
        let v = store.view("report.md", at, markdown_heading).unwrap();
        let found = resolve(&power, &v, v.moves(), &Options::default());
        assert_eq!(found.status, PointerStatus::Moved, "{at:?}");
        assert_eq!(found.lines, Some(2..4), "{at:?}");
    };
    check(&store, Channel::Proposal(p));
    store.approve(p).unwrap();
    check(&store, Channel::Main);
    // The moves are cached with the IDs, and rebuilt from the log alike.
    check(&store, Channel::Main);
    std::fs::remove_dir_all(ws.path().join(STORE_DIR).join("cache")).unwrap();
    check(&store, Channel::Main);
}

/// Where each line of `block` (indices into `before`) went: the line the
/// view's moves lead to, as its index in `after`.
fn followed(
    store: &Store,
    p: teeka_store::ProposalId,
    before: &Rendered,
    block: std::ops::RangeInclusive<usize>,
) -> Vec<usize> {
    use teeka_core::pointer::{LineGraph, LineState};
    let v = store.view("d.md", Channel::Proposal(p), |_| None).unwrap();
    block
        .map(|i| match v.state(v.moves().follow(&before.lines[i].0).0) {
            LineState::Alive(at) => at,
            other => panic!("line {i} followed to {other:?}"),
        })
        .collect()
}

#[test]
fn the_map_follows_each_line_to_its_place_beside_equal_neighbours() {
    // A blank line on both sides of the block lets a text diff place the
    // insert (or the delete) one line off; the map must still lead each
    // moved line to the copy at its own place.
    for (doc, block, before, expected, places) in [
        (
            "x\nb\n\na\n\nc\n",
            1..=2,
            Some(5),
            "x\na\n\nb\n\nc\n",
            vec![3, 4],
        ),
        ("\nb\n\na\n", 1..=2, None, "\na\nb\n\n", vec![2, 3]),
    ] {
        let ws = tempfile::tempdir().unwrap();
        let mut store = Store::open(ws.path()).unwrap();
        store.track("d.md", doc).unwrap();
        let p = store.open_proposal("Move").unwrap();
        let r = store.render("d.md", Channel::Proposal(p)).unwrap();
        let range = r.lines[*block.start()].0.clone()..=r.lines[*block.end()].0.clone();
        let dest = before.map(|i: usize| r.lines[i].0.clone());
        store.stage_move(p, "d.md", range, dest.as_ref()).unwrap();
        let after = store.render("d.md", Channel::Proposal(p)).unwrap();
        assert_eq!(after.text(), expected, "{doc:?}");
        assert_eq!(followed(&store, p, &r, block), places, "{doc:?}");
    }
}

#[test]
fn a_pointer_follows_a_section_moved_twice() {
    use teeka_core::anchor::Options;
    use teeka_core::pointer::{LineGraph, PointerStatus, resolve, section_at};
    use teeka_store::markdown_heading;

    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", DOC).unwrap();
    let v0 = store
        .view("report.md", Channel::Main, markdown_heading)
        .unwrap();
    let at = v0
        .lines()
        .iter()
        .position(|l| l.text == "## Power")
        .unwrap();
    let power = section_at(&v0, at).unwrap();
    let p = store.open_proposal("Power first, then back").unwrap();
    for before in [Some("## Rivers"), None] {
        let r = store.render("report.md", Channel::Proposal(p)).unwrap();
        let block = id(&r, "## Power")..=id(&r, "Most homes have power again.");
        let dest = before.map(|t| id(&r, t));
        store
            .stage_move(p, "report.md", block, dest.as_ref())
            .unwrap();
    }
    // Each move maps the section's lines on, so the first IDs chain to
    // the last copy.
    let v = store
        .view("report.md", Channel::Proposal(p), markdown_heading)
        .unwrap();
    let found = resolve(&power, &v, v.moves(), &Options::default());
    assert_eq!(found.status, PointerStatus::Moved);
    assert_eq!(found.lines, Some(5..7));
}

#[test]
fn every_section_of_a_spaced_markdown_file_can_move_anywhere() {
    // Blank lines around every heading and body give a text diff many
    // equal lines to reuse; the insert must still be exactly the block.
    const SPACED: &str = "# T\n\n## A\n\na\n\n## B\n\nb\n\n## C\n\nc\n\n## D\n\nd\n";
    let names = ["A", "B", "C", "D"];
    for from in names {
        for to in names.iter().map(Some).chain([None]) {
            let ws = tempfile::tempdir().unwrap();
            let mut store = Store::open(ws.path()).unwrap();
            store.track("d.md", SPACED).unwrap();
            let p = store.open_proposal("Move").unwrap();
            let r = store.render("d.md", Channel::Proposal(p)).unwrap();
            let at = |t: &str| r.lines.iter().position(|(_, l)| l == t).unwrap();
            let (first, last) = (at(&format!("## {from}")), at(&from.to_lowercase()));
            let dest = to.map(|t| at(&format!("## {t}")));
            if dest.is_some_and(|d| (first..=last + 2).contains(&d))
                || (dest.is_none() && from == "D")
            {
                continue; // already there
            }
            // The block is the heading, the blank line and the body.
            let block = r.lines[first].0.clone()..=r.lines[last].0.clone();
            let before = dest.map(|d| r.lines[d].0.clone());
            store
                .stage_move(p, "d.md", block, before.as_ref())
                .unwrap_or_else(|e| panic!("{from} before {to:?}: {e}"));

            let mut lines: Vec<&str> = r.lines.iter().map(|(_, t)| t.as_str()).collect();
            let moved: Vec<&str> = lines.drain(first..=last).collect();
            let insert = match dest {
                Some(d) if d > last => d - moved.len(),
                Some(d) => d,
                None => lines.len(),
            };
            let place = insert..insert + moved.len();
            lines.splice(insert..insert, moved);
            let after = store.render("d.md", Channel::Proposal(p)).unwrap();
            assert_eq!(
                after.text(),
                lines.join("\n") + "\n",
                "{from} before {to:?}"
            );
            assert_eq!(
                followed(&store, p, &r, first..=last),
                place.collect::<Vec<_>>(),
                "{from} before {to:?}"
            );
        }
    }
}

const THREE: &str = "# Report
## Rivers
The river rose two metres.
## Roads
Roads closed at noon.
## Power
Most homes have power again.
";

fn section(r: &Rendered, heading: &str, body: &str) -> std::ops::RangeInclusive<LineId> {
    id(r, heading)..=id(r, body)
}

#[test]
fn a_swap_of_neighbours_is_one_move_and_of_others_two() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", THREE).unwrap();

    let p = store.open_proposal("Roads before rivers").unwrap();
    let r = store.render("report.md", Channel::Proposal(p)).unwrap();
    let rivers = section(&r, "## Rivers", "The river rose two metres.");
    let roads = section(&r, "## Roads", "Roads closed at noon.");
    // Either order names the same swap.
    assert_eq!(
        store
            .stage_swap(p, "report.md", roads, rivers)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        store
            .render("report.md", Channel::Proposal(p))
            .unwrap()
            .text(),
        "# Report\n## Roads\nRoads closed at noon.\n## Rivers\nThe river rose two metres.\n## Power\nMost homes have power again.\n"
    );

    let q = store.open_proposal("Power before rivers").unwrap();
    let r = store.render("report.md", Channel::Proposal(q)).unwrap();
    let rivers = section(&r, "## Rivers", "The river rose two metres.");
    let power = section(&r, "## Power", "Most homes have power again.");
    assert_eq!(
        store
            .stage_swap(q, "report.md", rivers, power)
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        store
            .render("report.md", Channel::Proposal(q))
            .unwrap()
            .text(),
        "# Report\n## Power\nMost homes have power again.\n## Roads\nRoads closed at noon.\n## Rivers\nThe river rose two metres.\n"
    );
    // Roads did not move, so it keeps its IDs.
    let after = store.render("report.md", Channel::Proposal(q)).unwrap();
    assert_eq!(id(&r, "## Roads"), id(&after, "## Roads"));
}

#[test]
fn overlapping_blocks_cannot_be_swapped() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", THREE).unwrap();
    let p = store.open_proposal("Swap").unwrap();
    let r = store.render("report.md", Channel::Proposal(p)).unwrap();
    let a = section(&r, "## Rivers", "## Roads");
    let b = section(&r, "## Roads", "Roads closed at noon.");
    assert!(matches!(
        store.stage_swap(p, "report.md", a, b),
        Err(teeka_store::Error::BadBlock(_))
    ));
    assert!(store.proposal(p).unwrap().patches.is_empty());
}

#[test]
fn a_reorder_moves_only_the_blocks_out_of_order() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", THREE).unwrap();
    let sections = |r: &Rendered| {
        [
            section(r, "## Rivers", "The river rose two metres."),
            section(r, "## Roads", "Roads closed at noon."),
            section(r, "## Power", "Most homes have power again."),
        ]
    };

    // Power first: rivers and roads are already in order, so one move.
    let p = store.open_proposal("Power first").unwrap();
    let r = store.render("report.md", Channel::Proposal(p)).unwrap();
    let [rivers, roads, power] = sections(&r);
    let patches = store
        .stage_reorder(p, "report.md", &[power, rivers, roads])
        .unwrap();
    assert_eq!(patches.len(), 2);
    let after = store.render("report.md", Channel::Proposal(p)).unwrap();
    assert_eq!(
        after.text(),
        "# Report\n## Power\nMost homes have power again.\n## Rivers\nThe river rose two metres.\n## Roads\nRoads closed at noon.\n"
    );
    assert_eq!(id(&r, "## Rivers"), id(&after, "## Rivers"));
    assert_eq!(id(&r, "## Roads"), id(&after, "## Roads"));

    // Reversed: only one block can stay, so two moves.
    let q = store.open_proposal("Reverse").unwrap();
    let r = store.render("report.md", Channel::Proposal(q)).unwrap();
    let [rivers, roads, power] = sections(&r);
    let patches = store
        .stage_reorder(q, "report.md", &[power, roads, rivers])
        .unwrap();
    assert_eq!(patches.len(), 4);
    assert_eq!(
        store
            .render("report.md", Channel::Proposal(q))
            .unwrap()
            .text(),
        "# Report\n## Power\nMost homes have power again.\n## Roads\nRoads closed at noon.\n## Rivers\nThe river rose two metres.\n"
    );

    // Already in order: nothing to record.
    let o = store.open_proposal("No change").unwrap();
    let r = store.render("report.md", Channel::Proposal(o)).unwrap();
    assert!(
        store
            .stage_reorder(o, "report.md", &sections(&r))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_reorder_with_overlapping_blocks_is_refused() {
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("report.md", THREE).unwrap();
    let p = store.open_proposal("Reorder").unwrap();
    let r = store.render("report.md", Channel::Proposal(p)).unwrap();
    let blocks = [
        section(&r, "## Power", "Most homes have power again."),
        section(&r, "## Rivers", "## Roads"),
        section(&r, "## Roads", "Roads closed at noon."),
    ];
    assert!(matches!(
        store.stage_reorder(p, "report.md", &blocks),
        Err(teeka_store::Error::BadBlock(_))
    ));
    assert!(store.proposal(p).unwrap().patches.is_empty());
}

#[test]
fn a_block_ending_in_an_empty_line_can_move_to_the_end_of_a_file_without_a_final_newline() {
    // The empty last line of the block cannot end the file without a
    // newline after it, so the file gains one.
    let ws = tempfile::tempdir().unwrap();
    let mut store = Store::open(ws.path()).unwrap();
    store.track("d.md", "x\nc\n\n\naz").unwrap();
    let p = store.open_proposal("Move").unwrap();
    let r = store.render("d.md", Channel::Proposal(p)).unwrap();
    let block = r.lines[0].0.clone()..=r.lines[2].0.clone();
    store.stage_move(p, "d.md", block, None).unwrap();
    let after = store.render("d.md", Channel::Proposal(p)).unwrap();
    assert_eq!(after.text(), "\naz\nx\nc\n\n");
    assert_eq!(followed(&store, p, &r, 0..=2), [2, 3, 4]);
}
