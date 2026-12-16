# Notes for agents working on teeka

- Write side first. For now, only what `teeka import` needs is built (see
  the plan in [docs/teeka-store-spec.md](docs/teeka-store-spec.md)). Steps
  that import does not need stay as not-implemented scaffolding.
- Before working on the write side (what import copies, cites or flags for
  review, how files are laid out and written, `SOURCE.md`, staging new
  files), sync with the retrieval benchmark findings in
  d3banjan/teeka-benchmarks (run 2 and the LongMemEval runs: grep-friendly
  raw files won, with exact line spans for citation) and with the
  marker work (markers come back as proposals). Read those
  first; don't design from this repo alone.
- The read side (`teeka find`, `refs`, and `show` for notes) comes later
  and builds on what the write side writes. `teeka show PROPOSAL` is
  already built, for reviewing a proposal.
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

Report unused code that the PR adds or changes as a finding of its own
class, unless it carries a `DEAD(#n)` marker or the PR description lists
it as scaffolding (see "Dead code check" below).

## Code kept until its replacement lands

Some code stays on purpose only until a replacement lands, such as a
fallback kept while its successor proves itself. Mark each such item
(function, class, constant, import line or block) with one comment on the
line directly above it, or a whole file with one comment on its first
line (right after the shebang line, if there is one). The marker covers
exactly that item:

    DEAD(#12): <what it is>; remove when #12 closes.

The reference is the issue that tracks the replacement: `#<n>` for an
issue in this repo, `<owner>/<repo>#<n>` for another repo. Write `DEAD` in
upper case, with no space before the parenthesis. Close that issue only
once the replacement is stable. Marked code is live until then: only the
PR that closes the issue deletes the items marked with its number, and
nothing else removes them. When the replacement keeps part of the old
code, mark only the parts it deletes.

- All markers: `git grep -nE '\bDEAD\(' -- ':!AGENTS.md'`
- One issue's markers: `git grep -nF 'DEAD(#12)' -- ':!AGENTS.md'`

Code kept until its replacement lands is usually still called, so a
dead-code check will not find it. The marker is what makes it findable.

## Dead code check

Before asking for merge, and after the Codex reviews come back clean, the
author's agent reviews each commit on its own and checks the code the PR
adds or changes for dead code: unused functions, types, modules,
dependencies and CLI verbs, and public items that only tests call. Each
item found has exactly one outcome:

1. If nothing uses it, remove it.
2. If it is kept until a named replacement lands, give it a `DEAD(#n)` marker.
3. If it is scaffolding still to be built out, which the PR description
   lists, leave it, with a comment naming the issue or plan step that
   builds it out.

No other outcome is allowed. In particular, never mark code that has no
replacement issue as DEAD.

Tools:

- `cargo clippy --workspace --all-targets -- -D warnings`
- the same on `--lib --bins` with `-W unused_crate_dependencies`
- a grep of each new `pub` item's callers outside `tests/`
