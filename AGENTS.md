# Notes for agents working on teeka

- Write side first. For now, only what `teeka import` needs is built (see
  the plan in [docs/teeka-store-spec.md](docs/teeka-store-spec.md)). Steps
  that import does not need stay as not-implemented scaffolding.
- Before working on the write side (what import copies, cites or flags for
  review, how files are laid out and written, `SOURCE.md`, staging new
  files), sync with the retrieval benchmark findings in
  d3banjan/teeka-benchmarks (run 2 and the LongMemEval runs: grep-friendly
  raw files won, with exact line spans for citation) and with the
  lean-mining marker work (markers come back as proposals). Read those
  first; don't design from this repo alone.
- The read side (`teeka find`, `show`, `refs`) comes later and builds on
  what the write side writes.
- Only notes are entities. Code is cited by commit and path; linking notes
  to code symbols and their uses is a later item.

## Review guidelines

Report every issue you find in this pass, not just the most severe; there
may be no later pass. Start each finding with its class (for example
"Class: a git state the inventory misses", "Class: a crash between two
writes", "Class: a value read from an editable file without checking it")
and sweep every changed file for other instances of that class before
posting. Give each instance its own finding under the same class name, so
findings of one class read together.
