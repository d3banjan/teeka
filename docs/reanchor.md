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
| `start`, `end` | where the quote is now; both `null` when it is orphaned or ambiguous |
| `status` | `unchanged` (same text, same place), `moved` (same text, elsewhere), `changed` (found, but the text differs or new text is glued to an edge), `orphaned` (gone) or `ambiguous` (several copies fit, or the diff and the search disagree; history only) |
| `via` | how it was found: `position` (the old place still holds it), `quote` (exact search), `fuzzy` (approximate search), `history` (carried through the diffs, see below) or `none` |

## With history

Search alone must guess, from 32 characters of context, whether a span
was deleted and which of several copies it is. When the older snapshots
are at hand, the diffs answer that instead. Store each snapshot once,
then name them in a case's `history`, from the one the span was anchored
in to the new one, oldest first, in place of `text`:

```sh
printf '%s\n' \
  '{"snapshot":"r1","text":"one\ntwo cited\n"}' \
  '{"snapshot":"r2","text":"# h\none\ntwo cited\n"}' \
  '{"quote":"two cited","src_start":4,"src_end":13,"history":["r1","r2"]}' \
  '{"clear":true}' \
  | ./target/release/teeka reanchor
# {"start":8,"end":17,"status":"moved","via":"history"}
```

| Line | Meaning |
| --- | --- |
| `{"snapshot": id, "text": ...}` | store a snapshot under `id` (replacing one of the same id); no answer |
| `{"clear": true}` | forget every stored snapshot and the diffs between them; no answer |
| a case with `history` | ids of stored snapshots, at least one; the first must hold the quote at `src_start` |

The span is carried across the diff of each step (whole lines, split at
`\n` only, then words and single other characters inside edited lines), and the answer is `unchanged` or `moved` only when
that walk and the context search agree on the same span. Anything else is
`changed`, `ambiguous` or `orphaned`, for review. Two snapshots are the
least; every recorded revision between them leaves far less to guess
(teeka-benchmarks: 4 silent wrong anchors in 24,993 unseen Wikipedia
cases, against 135 for search alone). A history of one snapshot, or one
whose first snapshot does not hold the quote where the case says, is
plain search on the last.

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
