# How teeka is built

Teeka points into frozen source snapshots with
[W3C Web Annotation](https://www.w3.org/TR/annotation-model/) selectors, finds
the cited span again after the source changes, and says whether the cited text
drifted. Pointers name document sections by permanent line IDs from a
pijul-core store; the core knows nothing about pijul or file formats.

## Crates

Three library crates and the `teeka` CLI.

`crates/teeka-core` (Apache-2.0, no pijul):

- `pointer`: section pointers over permanent line IDs.
  - A pointer is anchored on the section heading's line ID, falls back to the
    first body line, and runs to the next heading of the same or a higher
    level. A renamed heading counts as a changed line of its own section.
    A quote selector can narrow it to a phrase.
  - `LineGraph` is the store's view of a document: live lines in order, and
    whether an ID is alive, tombstoned or unknown. `teeka-store` implements
    it with pijul-core; `DocView` is an in-memory version.
  - `MoveMap` is the old-to-new ID map that move, swap and reorder patches
    carry in their `teeka` metadata. Pijul records a move as delete plus
    insert, so without it a moved section looks deleted.
  - `resolve` returns `unchanged`, `moved`, `changed`, `merged` (heading
    deleted, body now in the section above) or `orphaned`, with
    counts of lines changed in place, removed from and added to the section.
    A rewritten line counts once as changed, not as removed plus added.
  - `check_ref` checks a ref (section plus source span) and returns the CLI's
    flag reasons, `tombstoned` and `source-changed`.
- `anchor`: W3C `TextQuoteSelector` and `TextPositionSelector` over frozen
  source snapshots, re-anchoring by quote, and drift status. Offsets are
  Unicode code points, as the W3C model requires.

`crates/teeka-store` (GPL-3.0-or-later, links pijul-core):

- `.teeka/format` records the store's layout as a number (`FORMAT`).
  Opening a store of an older format upgrades it first; a newer one is
  refused untouched, naming the teeka version that refused it. A store
  without the file predates the number (format 0, same layout as 1).
- One pijul store per workspace under `.teeka/`. `track` records a
  document's first version and `record_external` a later one; both record
  from text in memory, so the store never writes the user's files.
- `render` returns the live lines, each with its permanent ID
  (change hash, byte offset).
- `view` implements the core's `LineGraph`, telling tombstoned IDs from
  ones the document never had, from a per-document cache of known IDs.
  `markdown_heading` marks Markdown headings.
- `open_proposal` forks a proposal from the approved state with its
  intent; `stage_text` records patches on it and `stage_new` adds a new
  file; `approve` moves them onto the approved state and `.teeka/log`,
  unless a file it changes was approved since the proposal was opened;
  `deny` drops it. `tracked` and `changed_paths` list the files on
  `main` and the files a proposal changes.
- `check` compares a document on disk with its sidecar hash. The pristine
  is a cache: opening the store rebuilds it from the log when they differ.
- `stage_move` moves a block, named by its first and last line ID, as
  two patches: a pure delete, then a pure insert whose metadata maps each
  old line ID to its new one. `stage_swap` swaps two blocks with one or two
  moves; `stage_reorder` puts blocks in a given order, moving only those
  outside the longest run already in order. `view(..).moves()` collects
  the maps, so `resolve` reports a moved section as `moved`.
- The design and build order are in
  [docs/teeka-store-spec.md](teeka-store-spec.md).

`crates/teeka-settings` (Apache-2.0, no I/O):

- Settings shared by the CLI and a later GUI or webapp: a fixed list of
  typed keys (`KEYS`), each with a default and a range.
- A change log, `.teeka/settings.jsonl`: one JSON line per change saying
  when, which layer (`tuned` or `user`), the new and previous value, who,
  why, and optionally the evidence. It is both the store and the audit
  trail. Lines are only ever added, never edited or removed, but the file
  is replaced whole on each change so a crash leaves the old log or the
  new one. Lines for a key or layer this build doesn't know are kept and
  skipped with a note.
- `resolve` gives the effective value: default, then tuned, then user
  override, then a flag on one run (never stored). A stored value
  outside the key's range today is skipped with a note.

`crates/teeka-cli` (GPL-3.0-or-later): the `teeka` binary. Its commands are
in the [README](../README.md).

## How quote re-anchoring works

Document text has permanent line IDs, so quote search is only for source
snapshots (web pages have no history here) and for phrases inside a section:

1. **Position**: the old position still holds the quote and its context.
2. **Exact quote**: every occurrence, ranked by how much prefix and suffix
   match, then by distance to the old position.
3. **Fuzzy quote**: lowest edit distance (Sellers' algorithm), at most one
   edit per four code points. Quotes over 256 code points match by head and
   tail, ranking every compatible head and tail pair.
4. Otherwise orphaned.

## Licensing

The core and `teeka-settings` stay Apache-2.0, so a GUI can embed them
without the store. `teeka-store` wraps pijul-core
(GPL-2.0-or-later) and is GPL-3.0-or-later, with its own `LICENSE`. The
`teeka` CLI (`crates/teeka-cli`) links the store, so it is
GPL-3.0-or-later too, with its own `LICENSE`.
