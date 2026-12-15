# teeka

Span-anchored memory that cites its sources and flags when they change.

Teeka points into frozen source snapshots with
[W3C Web Annotation](https://www.w3.org/TR/annotation-model/) selectors, finds
the cited span again after the source changes, and says whether the cited text
drifted. Pointers name document sections by permanent line IDs from a
pijul-core store; the core knows nothing about pijul or file formats.

## Status

Three library crates and the `teeka` CLI exist so far.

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
  [docs/teeka-store-spec.md](docs/teeka-store-spec.md).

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

`crates/teeka-cli` (GPL-3.0-or-later, the `teeka` binary):

- `teeka import plan SOURCE --into DIR` and `teeka import apply ID` bring a
  git repository's notes into the workspace as one proposal
  ([docs/import.md](docs/import.md)).
- `teeka propose -m INTENT DIR` opens one proposal from a folder of
  files (a marking tool's output, say): new files are added, tracked ones
  with new text become edits, unchanged ones are left out; all or none.
- `teeka check` reads every approved note with a Markdown parser and
  reports citations that no longer hold: missing files and links, line
  numbers past the end, links out of the workspace; unknown commits,
  quoted code that drifted, and cited source files changed since the
  import or only in the source's working tree, are warnings. Exits 1 on any
  broken citation, 2 if it could not run ([docs/check.md](docs/check.md)).
- `teeka approve P` approves a proposal and writes its files, read-only;
  `teeka deny P` closes one without writing anything; `teeka write`
  writes approved files not on disk yet (after an approve that stopped
  partway); `teeka status` lists open proposals and files not as
  approved.
- `teeka settings show|get|history` read the settings;
  `teeka settings set KEY VALUE -m WHY` and `unset KEY -m WHY` record a
  user override, refusing a change without a reason (`-m` may stand
  anywhere). A change holds `.teeka/settings.lock` while it reads and
  rewrites the log; a lock left by a killed run is named, to remove by
  hand. `teeka tune`, which records the tuned layer, is not built yet
  (#13).
- `teeka reanchor` re-anchors quote selectors for the benchmark.

### How quote re-anchoring works

Document text has permanent line IDs, so quote search is only for source
snapshots (web pages have no history here) and for phrases inside a section:

1. **Position**: the old position still holds the quote and its context.
2. **Exact quote**: every occurrence, ranked by how much prefix and suffix
   match, then by distance to the old position.
3. **Fuzzy quote**: lowest edit distance (Sellers' algorithm), at most one
   edit per four code points. Quotes over 256 code points match by head and
   tail, ranking every compatible head and tail pair.
4. Otherwise orphaned.

### Licensing

The core and `teeka-settings` stay Apache-2.0, so a GUI can embed them
without the store. `teeka-store` wraps pijul-core
(GPL-2.0-or-later) and is GPL-3.0-or-later, with its own `LICENSE`. The
`teeka` CLI (`crates/teeka-cli`) links the store, so it is
GPL-3.0-or-later too, with its own `LICENSE`.

## Use from the benchmark

`teeka reanchor` reads one case per line on stdin and answers one line per
case on stdout, flushed each time, so a scorer can keep one process open:

```sh
cargo build --release
echo '{"quote":"two","prefix":"one ","suffix":" three","src_start":4,"src_end":7,"text":"zero one two three"}' \
  | ./target/release/teeka reanchor
# {"start":9,"end":12,"status":"moved","via":"quote"}
```

Input fields follow teeka-bench's `spans.jsonl` (`quote`, `prefix`, `suffix`,
`src_start`, `src_end`), plus `text`, the new snapshot. A `score.py` anchorer can wrap it like this:

```python
import json, subprocess

class Teeka:
    def __init__(self, binary="target/release/teeka"):
        self.p = subprocess.Popen([binary, "reanchor"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, text=True)

    def __call__(self, c, text):
        case = {k: c[k] for k in ("quote", "prefix", "suffix", "src_start", "src_end")}
        case["text"] = text
        self.p.stdin.write(json.dumps(case) + "\n"); self.p.stdin.flush()
        r = json.loads(self.p.stdout.readline())
        return None if r["start"] is None else (r["start"], r["end"])
```

## Develop

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

All tests are deterministic: fixed texts, and a fixed-seed generator for the
randomized edit tests.

## License

Apache-2.0, except `crates/teeka-store` and `crates/teeka-cli`, which are
GPL-3.0-or-later (see their `LICENSE` files).
