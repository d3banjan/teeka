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
