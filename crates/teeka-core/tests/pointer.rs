//! Section pointers over line IDs. A tiny fake store stands in for pijul:
//! every new line gets a fresh ID, edits replace IDs, and moves come with an
//! explicit ID map, as move/swap/reorder patches will.

use teeka_core::anchor::{Options, Snapshot, anchor_quote};
use teeka_core::pointer::{
    AnchoredBy, DocView, FlagReason, Line, LineId, MoveMap, PointerError, PointerStatus, Ref,
    check_ref, resolve, section_at, section_by_quote,
};

/// Fake store: lines with permanent IDs, `#` headings like markdown.
struct Doc {
    lines: Vec<Line>,
    tombstones: Vec<LineId>,
    next: u64,
}

impl Doc {
    fn new(text: &str) -> Self {
        let mut d = Doc {
            lines: Vec::new(),
            tombstones: Vec::new(),
            next: 0,
        };
        for t in text.lines() {
            let l = d.line(t);
            d.lines.push(l);
        }
        d
    }

    fn line(&mut self, text: &str) -> Line {
        self.next += 1;
        let level = text.chars().take_while(|&c| c == '#').count();
        Line {
            id: LineId::new("FAKE", self.next),
            text: text.to_owned(),
            heading: (level > 0 && text[level..].starts_with(' ')).then_some(level as u8),
        }
    }

    fn view(&self) -> DocView {
        DocView::new(self.lines.clone()).with_tombstones(self.tombstones.clone())
    }

    fn find(&self, text: &str) -> usize {
        self.lines.iter().position(|l| l.text == text).unwrap()
    }

    fn insert(&mut self, at: usize, text: &str) {
        let l = self.line(text);
        self.lines.insert(at, l);
    }

    /// Rewrite a line: pijul tombstones the old line and adds a new one.
    fn rewrite(&mut self, at: usize, text: &str) {
        let new = self.line(text);
        let old = std::mem::replace(&mut self.lines[at], new);
        self.tombstones.push(old.id);
    }

    fn delete(&mut self, at: usize) {
        let old = self.lines.remove(at);
        self.tombstones.push(old.id);
    }

    /// Move lines `from` to sit before line `to` (index in the original):
    /// the moved lines get new IDs, and the map records old -> new.
    fn move_lines(&mut self, from: std::ops::Range<usize>, to: usize, moves: &mut MoveMap) {
        let block: Vec<Line> = self.lines.drain(from.clone()).collect();
        let to = if to > from.start { to - from.len() } else { to };
        for (k, old) in block.into_iter().enumerate() {
            let new = self.line(&old.text);
            self.tombstones.push(old.id.clone());
            moves.insert(old.id, new.id.clone());
            self.lines.insert(to + k, new);
        }
    }
}

const TEXT: &str = "\
# Report
Intro line.
## Flood
The river rose two metres.
Crews closed the bridge.
### Details
Gauge at the mill.
## Weather
Rain eased by noon.
# Appendix
Raw data.";

fn opts() -> Options {
    Options::default()
}

fn texts(doc: &Doc, r: &Option<std::ops::Range<usize>>) -> Vec<String> {
    doc.lines[r.clone().unwrap()]
        .iter()
        .map(|l| l.text.clone())
        .collect()
}

#[test]
fn section_runs_to_next_same_or_higher_heading() {
    let d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    assert_eq!(p.level, 2);
    assert_eq!(p.lines.len(), 5, "includes the ### subsection");
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(texts(&d, &r.lines).last().unwrap(), "Gauge at the mill.");
    let top = section_at(&d.view(), 0).unwrap();
    assert_eq!(
        top.lines.len(),
        9,
        "a level-1 section ends only at the next level-1 heading"
    );
}

#[test]
fn section_at_errors() {
    let d = Doc::new(TEXT);
    assert_eq!(section_at(&d.view(), 1), Err(PointerError::NotAHeading(1)));
    assert_eq!(
        section_at(&d.view(), 99),
        Err(PointerError::OutOfBounds(99))
    );
}

#[test]
fn edits_elsewhere_leave_it_unchanged() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.insert(1, "A new intro line.");
    let w = d.find("Rain eased by noon.");
    d.rewrite(w, "Rain stopped at noon.");
    d.delete(d.find("Raw data."));
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Unchanged);
    assert_eq!((r.removed, r.added), (0, 0));
    assert_eq!(r.lines, Some(3..8));
}

#[test]
fn rewritten_line_counts_as_changed() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.rewrite(
        d.find("The river rose two metres."),
        "The river rose three metres.",
    );
    d.insert(
        d.find("Crews closed the bridge.") + 1,
        "Traffic was diverted.",
    );
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Changed);
    // The rewrite pairs the old line with its replacement; the insert is new.
    assert_eq!((r.changed, r.removed, r.added), (1, 0, 1));
    assert!(r.is_stale());
}

#[test]
fn renamed_heading_is_a_change_inside_its_section() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.rewrite(d.find("## Flood"), "## Flooding");
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.anchored_by, Some(AnchoredBy::RenamedHeading));
    assert_eq!(r.status, PointerStatus::Changed);
    assert_eq!(texts(&d, &r.lines)[0], "## Flooding");
    assert_eq!((r.changed, r.removed, r.added), (1, 0, 0));
}

/// A rename that changes the level reshapes the section: it now ends at
/// the next heading of the new level or higher.
#[test]
fn renamed_heading_at_a_new_level_ends_the_section_by_that_level() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.rewrite(d.find("## Flood"), "### Flood");
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.anchored_by, Some(AnchoredBy::RenamedHeading));
    assert_eq!(
        texts(&d, &r.lines),
        [
            "### Flood",
            "The river rose two metres.",
            "Crews closed the bridge."
        ]
    );
    // The ### Details subsection is now a sibling, outside the section.
    assert_eq!((r.changed, r.removed, r.added), (1, 2, 0));
}

/// A rename puts the new heading where the old one was, under the same
/// line. If that line is gone too, an older heading that only became
/// adjacent to the body is not a rename.
#[test]
fn older_heading_brought_next_to_the_body_is_not_a_rename() {
    let mut d = Doc::new("# Report\nIntro.\n## Flood\nThe river rose.\n## Weather");
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.delete(d.find("Intro."));
    d.delete(d.find("## Flood"));
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.anchored_by, Some(AnchoredBy::FirstBody));
    assert_eq!(r.status, PointerStatus::Merged);
    assert_eq!(texts(&d, &r.lines), ["The river rose."]);
}

/// The line above the old heading tells a rename from a deleted heading
/// that leaves the body under an earlier, empty section's heading.
#[test]
fn deleted_heading_under_an_empty_section_is_not_a_rename() {
    let mut d = Doc::new("# Report\n## Flood\n## Rivers\nThe river rose.\n## Weather");
    let p = section_at(&d.view(), d.find("## Rivers")).unwrap();
    d.delete(d.find("## Rivers"));
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.anchored_by, Some(AnchoredBy::FirstBody));
    assert_eq!(r.status, PointerStatus::Merged);
    assert_eq!(texts(&d, &r.lines), ["The river rose."]);

    // At the top of the document there is no line above to compare with.
    let mut d = Doc::new("## Rivers\nThe river rose.");
    let p = section_at(&d.view(), 0).unwrap();
    d.rewrite(0, "## Floods");
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.anchored_by, Some(AnchoredBy::RenamedHeading));
    assert_eq!(texts(&d, &r.lines)[0], "## Floods");
    assert_eq!((r.changed, r.removed, r.added), (1, 0, 0));
}

/// Deleting a heading folds its body into the section above: that section
/// gains the lines, and this one is gone even though its body survives.
#[test]
fn deleted_heading_merges_the_body_into_the_section_above() {
    let mut d = Doc::new(TEXT);
    let flood = section_at(&d.view(), d.find("## Flood")).unwrap();
    let weather = section_at(&d.view(), d.find("## Weather")).unwrap();
    d.delete(d.find("## Weather"));

    let r = resolve(&weather, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Merged);
    assert!(r.is_stale());
    assert_eq!(texts(&d, &r.lines), ["Rain eased by noon."]);
    assert_eq!((r.changed, r.removed, r.added), (0, 2, 0));

    let r = resolve(&flood, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Changed);
    assert_eq!(texts(&d, &r.lines).last().unwrap(), "Rain eased by noon.");
    assert_eq!((r.changed, r.removed, r.added), (0, 0, 1));
}

/// Without a section above, the body joins the text before any heading.
/// Edits to the body in the same change don't show: the section is gone.
#[test]
fn deleted_first_heading_merges_the_body_into_the_preamble() {
    let mut d = Doc::new("## Rivers\nThe river rose.\nRoads closed.\n## Weather\nRain.");
    let p = section_at(&d.view(), 0).unwrap();
    d.delete(0);
    let w = d.find("Roads closed.");
    d.rewrite(w, "Roads reopened.");
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Merged);
    assert_eq!(texts(&d, &r.lines), ["The river rose.", "Roads reopened."]);
    assert_eq!((r.changed, r.removed, r.added), (0, 3, 0));
}

#[test]
fn heading_and_first_body_gone_is_orphaned() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.delete(d.find("## Flood"));
    d.delete(d.find("The river rose two metres."));
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(
        (r.status, r.lines, r.removed),
        (PointerStatus::Orphaned, None, 5)
    );
}

#[test]
fn tombstoned_and_unknown_lines_are_told_apart() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();
    d.delete(d.find("Crews closed the bridge."));
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!((r.changed, r.removed, r.unknown), (0, 1, 0));

    // The same pointer against a different document: every ID is unknown.
    let other = Doc::new("# Other\nUnrelated.");
    let mut p2 = p.clone();
    p2.first_body = None;
    p2.heading = LineId::new("ELSEWHERE", 1);
    let r = resolve(&p2, &other.view(), &MoveMap::new(), &opts());
    assert_eq!((r.status, r.unknown), (PointerStatus::Orphaned, 5));
}

#[test]
fn reorder_with_id_map_is_a_move() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Flood")).unwrap();

    // Moving another section above it shifts it but keeps its IDs.
    let mut moves = MoveMap::new();
    let w = d.find("## Weather");
    d.move_lines(w..w + 2, d.find("## Flood"), &mut moves);
    let r = resolve(&p, &d.view(), &moves, &opts());
    assert_eq!(
        (r.status, r.lines.clone()),
        (PointerStatus::Unchanged, Some(4..9))
    );

    // Moving the section itself gives its lines new IDs; the map follows them.
    let f = d.find("## Flood");
    d.move_lines(f..f + 5, d.find("# Appendix"), &mut moves);
    let r = resolve(&p, &d.view(), &moves, &opts());
    assert_eq!(r.status, PointerStatus::Moved);
    assert_eq!(texts(&d, &r.lines)[0], "## Flood");
    assert_eq!((r.removed, r.added), (0, 0));
}

#[test]
fn moved_section_without_id_map_looks_deleted() {
    let mut d = Doc::new(TEXT);
    let p = section_at(&d.view(), d.find("## Weather")).unwrap();
    let mut moves = MoveMap::new();
    d.move_lines(7..9, 2, &mut moves);
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Orphaned);
    let r = resolve(&p, &d.view(), &moves, &opts());
    assert_eq!((r.status, r.lines), (PointerStatus::Moved, Some(2..4)));
}

#[test]
fn chained_moves_and_cycles() {
    let (a, b, c) = (
        LineId::new("A", 1),
        LineId::new("B", 1),
        LineId::new("C", 1),
    );
    let chain: MoveMap = [(a.clone(), b.clone()), (b.clone(), c.clone())]
        .into_iter()
        .collect();
    assert_eq!(chain.follow(&a), (&c, true));
    assert_eq!(chain.follow(&c), (&c, false));
    let cycle: MoveMap = [(a.clone(), b.clone()), (b.clone(), a.clone())]
        .into_iter()
        .collect();
    let _ = cycle.follow(&a); // terminates
}

#[test]
fn quote_narrows_a_section() {
    let mut d = Doc::new(TEXT);
    let p = section_by_quote(&d.view(), "closed the bridge", &opts()).unwrap();
    assert_eq!(p.heading, d.lines[d.find("## Flood")].id);
    let q = p.quote.as_ref().unwrap();
    assert_eq!(
        (q.exact.as_str(), q.suffix.as_str()),
        ("closed the bridge", ".\n### Details\nGauge at the mill.")
    );

    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Unchanged);
    let m = r.quote.unwrap();
    assert!(m.exact);
    assert_eq!(m.span, Some(42..59));

    d.rewrite(
        d.find("Crews closed the bridge."),
        "Crews closed the old bridge.",
    );
    let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
    assert_eq!(r.status, PointerStatus::Changed);
    assert!(!r.quote.unwrap().exact);
}

#[test]
fn quote_must_be_unique_and_inside_a_section() {
    let d = Doc::new("Preamble the.\n# One\nthe end\n# Two\nthe end");
    assert_eq!(
        section_by_quote(&d.view(), "the end", &opts()),
        Err(PointerError::Ambiguous(vec![2, 4]))
    );
    assert_eq!(
        section_by_quote(&d.view(), "Preamble", &opts()),
        Err(PointerError::NoSection)
    );
    assert_eq!(
        section_by_quote(&d.view(), "absent", &opts()),
        Err(PointerError::NotFound)
    );
    assert_eq!(
        section_by_quote(&d.view(), "end\n# Two", &opts()),
        Err(PointerError::NoSection)
    );
}

#[test]
fn ref_flags_document_and_source_changes() {
    let mut d = Doc::new(TEXT);
    let src = "Officials said the river rose two metres overnight.";
    let r = Ref {
        id: "r1".into(),
        target: section_at(&d.view(), d.find("## Flood")).unwrap(),
        source: anchor_quote(&Snapshot::new(src), "rose two metres", &opts()).unwrap(),
    };
    let none = MoveMap::new();
    assert!(
        check_ref(&r, &d.view(), &none, Some(src), &opts())
            .flags
            .is_empty()
    );

    let edited_src = src.replace("two", "three");
    let c = check_ref(&r, &d.view(), &none, Some(&edited_src), &opts());
    assert_eq!(c.flags, vec![FlagReason::SourceChanged]);

    d.delete(d.find("Crews closed the bridge."));
    let c = check_ref(&r, &d.view(), &none, None, &opts());
    assert_eq!(c.flags, vec![FlagReason::Tombstoned]);
    assert_eq!(c.section.removed, 1);
    assert_eq!(
        serde_json::to_string(&c.flags).unwrap(),
        r#"["tombstoned"]"#
    );
    assert_eq!(
        serde_json::to_string(&FlagReason::SourceChanged).unwrap(),
        r#""source-changed""#
    );
}

/// xorshift64*: fixed seed, same sequence everywhere.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
    }
}

/// Random inserts, rewrites and deletes outside the target section never
/// stale it; the same edits inside are counted exactly. A changed line is
/// one removed line paired with one added line in the same place, so
/// `changed` moves lines out of both counts and never more than both have.
#[test]
fn random_edits_are_counted_exactly() {
    let mut rng = Rng(0x5ec7_1015);
    for case in 0..200 {
        let mut d = Doc::new(TEXT);
        let p = section_at(&d.view(), d.find("## Flood")).unwrap();
        let (mut removed, mut added) = (0, 0);
        // Replacements of original lines: each must pair with its old line.
        let mut rewrites = Vec::new();
        for _ in 0..1 + rng.below(6) {
            let start = d.lines.iter().position(|l| l.id == p.heading).unwrap();
            let end = start
                + 1
                + d.lines[start + 1..]
                    .iter()
                    .position(|l| l.heading.is_some_and(|h| h <= 2))
                    .unwrap();
            // Pick a body line (never a heading, so section bounds stay put).
            let body: Vec<usize> = (0..d.lines.len())
                .filter(|&i| d.lines[i].heading.is_none())
                .collect();
            let i = body[rng.below(body.len())];
            let inside = i > start && i < end;
            let original = p.lines.contains(&d.lines[i].id);
            match rng.below(3) {
                0 => {
                    d.insert(i, "inserted");
                    added += usize::from(inside);
                }
                1 => {
                    d.rewrite(i, "rewritten");
                    // Old ID gone, new ID in; a rewritten added line nets out.
                    if inside && original {
                        removed += 1;
                        added += 1;
                        rewrites.push(d.lines[i].id.clone());
                    }
                }
                _ => {
                    d.delete(i);
                    if inside {
                        if original { removed += 1 } else { added -= 1 }
                    }
                }
            }
        }
        let r = resolve(&p, &d.view(), &MoveMap::new(), &opts());
        assert_eq!(
            (r.removed + r.changed, r.added + r.changed),
            (removed, added),
            "case {case}"
        );
        // Replacements still in place are changed lines. Other pairs may be
        // a delete next to an unrelated insert, so this is a lower bound.
        let kept = rewrites
            .iter()
            .filter(|id| d.lines.iter().any(|l| &l.id == *id));
        assert!(r.changed >= kept.count(), "case {case}");
        let expect = if removed + added == 0 {
            PointerStatus::Unchanged
        } else {
            PointerStatus::Changed
        };
        assert_eq!(r.status, expect, "case {case}");
    }
}
