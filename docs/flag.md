# teeka flag

A flag is a sticky note on a span of an approved note: a caveat someone
raised, with what they cite as evidence. Anyone can add one: a person, a
marking model, or a coding agent that found something odd while auditing
the workspace. A flag changes no note, so it goes on at once, without
approval, and the next reader sees it. People review flags later, in one
sweep; review is never the blocker, unless the flag is one.

```text
$ teeka flag notes/plan.md#L2-L3 -m "the record says 0.23, not 0.32" \
    --cite records/run1/decision.json#results.pass_rate --by agent
f3a9c01b2d4
$ teeka flags notes/plan.md
notes/plan.md#L2-L3  2 flags (agent, reviewer)
  f3a9c01b2d4 agent: the record says 0.23, not 0.32
    cites records/run1/decision.json#results.pass_rate
  f7be0d6c911 reviewer: agreed
$ teeka check
notes/plan.md:2: warning: flagged: notes/plan.md#L2-L3 (by agent, reviewer)
notes/summary.md:2: warning: rests on a flagged span: plan.md#L2-L3 (notes/plan.md#L2-L3)
```

## Commands

- `teeka flag PATH#Lx[-Ly] -m COMMENT [--cite REF]... [--by NAME] [--blocker]`
  flags lines `x` to `y` (from 1) of an approved file and prints the
  flag's id. Any tracked file can be flagged, a note or a source. The
  file must be as approved: lines are counted in the approved text, so
  a file changed on disk is refused (approve or undo the change first).
  `--by` names who flags it; without it, `$TEEKA_AUTHOR`, then `$USER`
  (`$USERNAME` on Windows). An author is one line of plain characters
  (no line breaks, direction marks or invisible characters); a comment or
  reason may span several lines.
  `--cite` may repeat and is kept as written.
- `teeka flag dismiss FLAG -m REASON [--by NAME]` closes a flag, with the
  reason. A flag already dismissed is refused (exit 4).
- `teeka flags [PATH] [--json]` lists the open flags, by span. With
  `--json`, every flag, with its state: `open`, `updated` or `dismissed`.
  A `PATH` that is not tracked is an error (exit 3), not an empty list.

```text
$ teeka flags --json
{"flags":[{"at":"2026-12-16T14:20:03Z","blocker":false,"by":"agent",
  "cites":["records/run1/decision.json#results.pass_rate"],
  "comment":"the record says 0.23, not 0.32","id":"f3a9c01b2d4",
  "lines":[2,3],"path":"notes/plan.md","quote":"...","state":"open"}],
 "unreadable":[]}
```

`lines` is null once the span is gone from the file. A dismissed flag
also carries `"dismissed":{"by":...,"reason":...}`. `teeka check --json`
names unreadable flag files under `unreadable_flags`.

## How flags stack and close

Flags on one span stack, so agreement shows as the number of authors. A
span is pinned by the permanent IDs of all its lines, so it follows them
when text is added or removed around them. A flag stays open until an
approved change touches its lines (it is then `updated`) or someone
dismisses it. Touching includes changing, removing or inserting a line
inside the span. A replaced line gets a new ID even if its text comes
back later, so a closed flag never reopens.

## Blockers

`--blocker` marks a flag that needs review now: work resting on the span
cannot safely go on. `teeka check` reports an open blocker as `blocker`,
which breaks (exit 1), so a run stops until someone dismisses it or an
approved change fixes the lines. Other flags are warnings and wait for
the next sweep.

## What `teeka check` reports

| Problem | Meaning | Breaks |
| --- | --- | --- |
| flagged | a span with open flags; the detail names their authors | no, a warning |
| blocker | a span with an open blocker flag | yes |
| rests on a flagged span | a citation of a flagged span's lines (or of the whole note), or of a citation that rests on one, however many notes away | no, a warning |

Citations travel only between notes in the workspace; the detail names
the flagged span the citation traces back to. A wikilink cites the whole
note (every note by that name). Every line of a block that quotes a
flagged span rests on it, so a citation of any of those lines does too.

```mermaid
flowchart LR
    F[flag on plan.md L2-L3] --> P[plan.md:2 flagged]
    P --> S[summary.md cites plan.md#L2-L3]
    S --> B[brief.md cites summary.md#L2]
    L[later.md cites plan.md#L5] -. other lines .-x P
```

## Storage

Each flag is one read-only file, `.teeka/flags/<id>.json`, and a dismissal
another, `.teeka/flags/<id>.dismissed.<hash>.json`. The id and the hash are
`f` and ten hex digits of the hash of the file's content, and each file is
written beside its place, then moved there, so no reader sees half of
one. Files are only ever added, so flags and dismissals made on two
machines never clash: a flag dismissed on both keeps both dismissals.
When `teeka approve` changes a flag's lines, it also writes
`.teeka/flags/<id>.updated.json`, so the flag stays closed even if a later
approval puts the same lines back together.

A flag or dismissal file that is not what teeka wrote (empty, not JSON,
missing a field, or edited, so its content no longer hashes to its name)
is left out and named on stderr; the other flags still count. A flag
file that cannot be read may have been a blocker, so `teeka check`
fails (exit 1) until it is restored or removed. A dismissal that cannot
be read closes nothing, so it never hides a flag.
