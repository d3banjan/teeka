# teeka

Span-anchored memory that cites its sources and flags when they change.

Teeka points into frozen source snapshots with
[W3C Web Annotation](https://www.w3.org/TR/annotation-model/) selectors, finds
the cited span again after the source changes, and says whether the cited text
drifted. Pointers name document sections by permanent line IDs from a
pijul-core store; the core knows nothing about pijul or file formats.

## Status

Only the core exists so far (`crates/teeka-core`, Apache-2.0, no pijul):

- `pointer`: section pointers over permanent line IDs.
  - A pointer is anchored on the section heading's line ID, falls back to the
    first body line, and runs to the next heading of the same or a higher
    level. A quote selector can narrow it to a phrase.
  - `LineGraph` is the store's view of a document: live lines in order, and
    whether an ID is alive, tombstoned or unknown. The store crate will
    implement it with pijul-core; `DocView` is an in-memory version.
  - `MoveMap` is the old-to-new ID map that move, swap and reorder patches
    carry in their `teeka` metadata. Pijul records a move as delete plus
    insert, so without it a moved section looks deleted.
  - `resolve` returns `unchanged`, `moved`, `changed` or `orphaned`, with
    counts of lines removed from and added to the section.
  - `check_ref` checks a ref (section plus source span) and returns the CLI's
    flag reasons, `tombstoned` and `source-changed`.
- `anchor`: W3C `TextQuoteSelector` and `TextPositionSelector` over frozen
  source snapshots, re-anchoring by quote, and drift status. Offsets are
  Unicode code points, as the W3C model requires.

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

### Licensing plan

The core stays Apache-2.0. A `teeka-store` crate will wrap pijul-core
(GPL-2.0-or-later), so the `teeka` CLI that links it will ship as GPL-3.0.
The CLI in this repo does not link pijul yet.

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

Apache-2.0
