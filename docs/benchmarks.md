# Benchmarks

Two questions: does teeka find a cited span again after the source changes
without silently pointing at the wrong text, and is it fast enough to run on
every change.

## Correctness: re-anchoring after real edits

Measured on public data with a separate scoring harness, which is not
public yet; the datasets and the method are below. The harness calls
`teeka reanchor` ([reanchor.md](reanchor.md)) next to two baselines: exact
string match, and a fuzzy anchorer built on diff-match-patch, as web
annotation tools such as Hypothesis use.

- **Wikipedia**: 200 English articles, their latest 300 revisions each
  (53,745 revisions), 4,499 quoted prose spans sampled from the wikitext.
  Each span is re-anchored 1, 5, 20, 50 and 100 revisions later and in the
  last revision of the window, where those exist; spans whose words were
  scattered are left out. That gives 26,391 scored cases. The gold answer
  is where the quoted words went, from
  [WikiWho](https://github.com/wikiwho) token provenance.
- **Magic Markup** "Tagged Code Updates" (Misback et al., 2024,
  [elmisback/magic-markup](https://github.com/elmisback/magic-markup)): 90
  tagged code spans across real code edits. A case passes when the tag
  lands exactly on the target.
- **Change fixtures**: the website change-detection acceptance fixtures
  v1.0.0, 24 synthetic before/after HTML pairs reduced to text; 20 can be
  scored (3 fetch failures, 1 quote with two copies that every anchorer
  must guess).

Unseen first: 200 more Wikipedia articles (24,993 cases) that share no page
with the set the anchorers were developed on, with no gold corrections.

| Anchorer (unseen set) | Exact re-anchor | Silent wrong anchors | Flags on unchanged text |
| --- | --- | --- | --- |
| `teeka reanchor`, search only | 0.888 | 135 | 6 |
| `teeka reanchor` with history (every revision) | 0.907 | 4 | 461 |
| `teeka reanchor` with two snapshots | 0.872 | 14 | 755 |

The set the anchorers were developed on (26,391 cases):

| Anchorer | Wikipedia exact re-anchor | Silent wrong anchors | Flags on unchanged text | Magic Markup (of 90) |
| --- | --- | --- | --- | --- |
| Exact string match | 0.805 | not measured | not measured | 68 |
| Fuzzy (diff-match-patch) | 0.839 | not measured | not measured | 72 |
| `teeka reanchor`, search only | 0.877 | 80 | 4 | 76 |
| `teeka reanchor` with history (every revision) | 0.897 | 16 | 496 | not scored |
| `teeka reanchor` with two snapshots | 0.863 | 23 | 764 | not scored |

- A *silent wrong anchor* is an answer that is not flagged but points at the
  wrong place or at deleted text. It is the costly error: a flag costs a
  reviewer a look, a silent error goes unnoticed. 80 of 26,391 is 0.3%.
- *With history* is `teeka reanchor` given the older snapshots
  ([reanchor.md](reanchor.md), "With history"), which is what `teeka check`
  uses for cited lines. It carries the span through the diff of every
  revision and answers silently only when a context search agrees. It cuts
  silent errors from 135 to 4 on the unseen set, for about 450 more flags.
  The 4 left, and 3 of the 16 on the development set, look like quirks of
  the gold labels (a copy of a reference URL, a sentence that moved).
- The history rows are the binary built from this code (scored 16 Dec 2026). The Python
  prototype it ports scored 5 / 496 / 0.909 unseen and 15 / 488 / 0.903 on
  the development set; the port's diffs break ties a little differently.
- Exact match, fuzzy and search-only `teeka reanchor` all pass the 20 change
  fixtures; the prototype of the history mode did too.
- On Magic Markup, the paper's GPT-4 re-tagger scores 79, but it reads both
  whole files; the anchorers here see only the selector.
- The baselines were scored before 28 Wikipedia gold labels were corrected
  (quotes that survive word for word were labelled deleted); the teeka rows
  are scored after, so compare the baselines with teeka loosely.

## Speed

Measured on 15 Dec 2026 on a 4-core Intel Xeon at 2.3 GHz, release build,
one process, wall clock.

`teeka reanchor`, 1,000 cases of each kind, a 24 KB page, quotes of about 40
characters with 32 characters of context each side:

| Case | Time per case |
| --- | --- |
| Quote unchanged | 0.06 ms |
| Quote moved (text inserted before it) | 0.09 ms |
| Quote edited (one character changed, fuzzy search) | 3.3 ms |

A workspace of 1,000 notes of 40 lines each, imported from a git repository:

| Command | Time |
| --- | --- |
| `teeka import plan` | 0.15 s |
| `teeka import apply` (1,000 files) | 1.3 s |
| `teeka approve` (writes 1,001 files) | 1.0 s |
| `teeka status` | 0.15 s |
| `teeka propose`, one changed note | 0.01 s |
| `teeka approve`, one changed note | 0.01 s |

The store (`.teeka/`) for that workspace takes 14 MB.

The `teeka reanchor` cases are generated (random words, fixed seed) and are
not in this repository. To repeat the workspace timings:

```sh
mkdir -p src ws && cd src && git init -q
python3 -c "
import os
for i in range(1000):
    d = f'notes/t{i % 20}'; os.makedirs(d, exist_ok=True)
    open(f'{d}/n{i}.md', 'w').write(f'# Note {i}\n\n' + ''.join(
        f'Line {j} of note {i}, with some prose.\n' for j in range(40)))
"
git add . && git commit -qm init && cd ../ws
time teeka import plan ../src --into notes
time teeka import apply i1
time teeka approve p1
time teeka status
mkdir -p ../marked/notes/notes/t3
cp notes/notes/t3/n3.md ../marked/notes/notes/t3/
chmod u+w ../marked/notes/notes/t3/n3.md
echo '> [!note] marked' >> ../marked/notes/notes/t3/n3.md
time teeka propose -m "Mark n3" ../marked
time teeka approve p2
```
