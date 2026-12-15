# teeka

Span-anchored memory that cites its sources and flags when they change.

Teeka points into frozen source snapshots with
[W3C Web Annotation](https://www.w3.org/TR/annotation-model/) selectors, finds
the cited span again after the source changes, and says whether the cited text
drifted. Pointers name document sections by permanent line IDs from a
pijul-core store; the core knows nothing about pijul or file formats.

## Commands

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

## How it is built

Crates, the store and the re-anchoring algorithm are described in
[docs/architecture.md](docs/architecture.md).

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
