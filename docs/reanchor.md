# teeka reanchor

`teeka reanchor` re-anchors W3C quote selectors in a new snapshot of a
source. It reads one case per line on stdin and answers one line per
case on stdout, flushed each time, so a scorer can keep one process open:

```sh
cargo build --release
echo '{"quote":"two","prefix":"one ","suffix":" three","src_start":4,"src_end":7,"text":"zero one two three"}' \
  | ./target/release/teeka reanchor
# {"start":9,"end":12,"status":"moved","via":"quote"}
```

## Input

One JSON object per line; blank lines are skipped.

| Field | Meaning |
| --- | --- |
| `quote` | the cited text, as it was |
| `prefix`, `suffix` | text just before and after it in the old snapshot (optional, default empty) |
| `src_start`, `src_end` | where the quote was in the old snapshot |
| `copies` | how many copies of the quote the old snapshot held (optional) |
| `text` | the new snapshot |

Offsets count Unicode code points, as the W3C model requires.

## Output

One JSON object per input line, in order, flushed after each.

| Field | Meaning |
| --- | --- |
| `start`, `end` | where the quote is now; both `null` when it is orphaned |
| `status` | `unchanged` (same text, same place), `moved` (same text, elsewhere), `changed` (found, but the text differs) or `orphaned` (gone) |
| `via` | how it was found: `position` (the old place still holds it), `quote` (exact search), `fuzzy` (approximate search) or `none` |

A line that is not a valid case stops the run with `teeka: line N: ...` on
stderr and exit code 2; one that cannot be read or written, exit code 5.

## From Python

A scorer can keep one process open and wrap it like this:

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
