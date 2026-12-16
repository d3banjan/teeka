# teeka

Notes that cite their sources and flag when those sources change.

Teeka keeps a folder of Markdown notes read-only. Every change to them, by
you or by a tool, arrives as a proposal that you approve or deny, so the
notes only ever hold text someone signed off on. To change a note
yourself, `teeka edit` opens it in your editor and turns what you save
into a proposal. Each note can cite the
files, lines and commits it rests on, and `teeka check` tells you when a
cited source has moved, changed or gone, following cited lines through
every commit since the import. `teeka reanchor` finds a quoted passage
again in a new copy of any text, from the selector alone or through the
older copies you have, and says whether it changed.

Teeka never calls a language model. Tools that write notes (a marking tool,
an agent) run on their own and hand teeka a folder of files to propose.

## How it works

```mermaid
flowchart LR
  SRC[git repository<br/>of notes] -->|teeka import plan| PLAN[plan file<br/>copy / cite / review]
  PLAN -->|teeka import apply| PROP[proposal]
  TOOL[your tool or agent<br/>writes a folder] -->|teeka propose| PROP
  PROP -->|teeka approve| NOTES[notes on disk<br/>read-only]
  PROP -->|teeka deny| GONE[closed,<br/>nothing written]
  NOTES -->|teeka check| FLAGS[citations that<br/>no longer hold]
  NOTES -->|teeka status| STATE[open proposals,<br/>files edited by hand]
```

1. **Import** an existing repository of notes once: teeka writes a plan
   saying which files it copies and which it only cites, you edit the plan,
   settle the `review` rows, then apply it.
2. **Propose** every later change as a folder of files.
3. **Approve or deny** each proposal. Approved files are written read-only.
4. **Check** that what the notes cite still holds.

## Install

```sh
cargo install --path crates/teeka-cli
```

To let a coding agent work with the notes, install the agent skill,
which teaches it to read, cite, propose and check (see
[`teeka install`](#teeka-install---project---agents-md-and-teeka-install---user)):

```sh
teeka install --project    # this repository, committed with it
teeka install --user       # every repository on this machine
```

Run every command from the workspace folder: the folder that holds your
notes and teeka's store, `.teeka/`. Only `import plan`, `propose`,
`edit -m` and `settings set` or `unset` make a folder a workspace.
`settings show`, `get` and `history` outside one show the defaults and
make nothing; the other workspace commands, run outside one, say so and
exit 3. Run in a folder inside a workspace, they are refused (exit 4) and
name the workspace to run from.

## Quick start

```text
$ teeka import plan ~/code/research-notes --into research
i1: 800 copy, 1500 cite, 50 review (source 3f1c2ab, 3 files modified)
wrote .teeka/imports/i1.tsv; settle the review rows, then apply

$ $EDITOR .teeka/imports/i1.tsv    # set each review row to copy or cite

$ teeka import apply i1
opened p1 "Import research-notes@3f1c2ab": 803 files and SOURCE.md
next: teeka show p1, then teeka approve p1 or teeka deny p1

$ teeka approve p1
approved p1; wrote 804 files, read-only

$ teeka propose -m "Mark paper A" ~/marked
opened p2 "Mark paper A": 0 new, 1 changed
next: teeka approve p2 or teeka deny p2

$ teeka approve p2
approved p2; wrote 1 file, read-only
```

## Commands

`teeka --help` prints the usage and `teeka --version` the version, both
on stdout with exit 0.

### `teeka import plan SOURCE --into DIR`

Plans bringing a git repository's notes into the workspace under `DIR`.
Nothing is copied yet. Every file in `SOURCE` gets one row in
`.teeka/imports/i<n>.tsv`: `copy` (Markdown notes, copied in), `cite` (code,
data, config: stays in the source, cited by commit and path) or `review`
(undecided, such as untracked files). Edit the plan to settle every
`review` row and to change any other row; apply refuses a plan with
`review` rows left.

```text
$ teeka import plan ~/code/research-notes --into research
i1: 800 copy, 1500 cite, 50 review (source 3f1c2ab, 3 files modified)
wrote .teeka/imports/i1.tsv; settle the review rows, then apply
```

### `teeka import apply ID`

Opens one proposal that does exactly what the plan says, plus a
`SOURCE.md` naming the source, its commit and the cited files. It refuses a
plan with `review` rows left, or a source that changed since the plan.

```text
$ teeka import apply i1
teeka: i1: 50 rows still to review; set each to copy or cite
$ $EDITOR .teeka/imports/i1.tsv
$ teeka import apply i1
opened p1 "Import research-notes@3f1c2ab": 803 files and SOURCE.md
next: teeka show p1, then teeka approve p1 or teeka deny p1
```

Details: [docs/import.md](docs/import.md).

### `teeka propose -m INTENT DIR`

Opens one proposal from a folder laid out like the workspace, such as a
marking tool's output. Files teeka doesn't have yet are added, tracked files
with new text become edits, unchanged files are left out. All of them go in,
or none. `-m` may come before or after `DIR`. It refuses a folder that
holds a symlink, a `.git` folder or a file that is not UTF-8 text, and one
where nothing differs from what is approved.

```text
$ teeka propose -m "Mark paper A, add paper B" ~/marked
opened p2 "Mark paper A, add paper B": 1 new, 1 changed
next: teeka approve p2 or teeka deny p2
```

### `teeka edit -m INTENT PATH` and `teeka edit PROPOSAL PATH`

Edits one note by hand. Teeka copies its text to a writable file under
`.teeka/pending/`, opens it in `$VISUAL` or `$EDITOR` (else `vi`), and
when the editor exits, stages what you saved: on a new proposal with
`-m INTENT`, or on an open proposal, starting from that proposal's text.
The approved file is never written; approve the proposal to change it. A
path teeka doesn't have yet becomes a new file.

Nothing is staged, and no proposal opened, if you change nothing or the
editor exits with an error (`:cq` in vim); if you saved before it
exited with an error, the copy is kept as below. If what you saved cannot be
staged (say, someone approved a change to the same note while your editor
was open), the copy is kept and named: copy out what you need, remove it,
and edit again. Teeka waits for the editor to exit, so a GUI editor needs
its wait flag: `EDITOR="code --wait"`.

```text
$ teeka edit -m "Fix the date in paper A" research/paper-a.md
opened p3 "Fix the date in paper A": research/paper-a.md changed
next: teeka show p3, then teeka approve p3 or teeka deny p3
$ teeka edit p3 research/paper-b.md
added to p3: research/paper-b.md changed
next: teeka show p3, then teeka approve p3 or teeka deny p3
```

### `teeka show PROPOSAL [PATH]`

Shows what a proposal would change, to read before you approve it: its
intent, its files (new or changed), then a unified diff of each against
the approved text, as git prints one. With `PATH`, only that file. If a
file it changes was approved by another proposal since it was opened,
it says so on stderr: approving it will be refused.

```text
$ teeka show p3
p3: Fix the date in paper A
research/paper-a.md	changed

--- a/research/paper-a.md
+++ b/research/paper-a.md
@@ -3 +3 @@
-Published 2019.
+Published 2021.
```

### `teeka approve PROPOSAL`

Approves a proposal and writes its files, read-only. It refuses if a file
it changes was approved by another proposal since this one was opened, or
if a file it would write was changed by hand or already exists on disk:
teeka never overwrites what it did not write.

```text
$ teeka approve p2
approved p2; wrote 2 files, read-only
```

### `teeka deny PROPOSAL`

Closes a proposal without writing anything.

```text
$ teeka deny p2
denied p2
```

### `teeka status`

Lists open proposals, then every file that is not as approved: changed
outside teeka, missing, or approved but not written yet. Prints nothing when
all is in order.

```text
$ teeka status
p3	open	Mark paper C
research/notes/paper-a.md	changed outside teeka
```

### `teeka write`

Writes approved files that are not on disk: ones an approve that stopped
partway did not get to, and ones deleted since. It never touches a file
changed outside teeka; to drop such a change, delete the file and run
`teeka write`.

```text
$ teeka write
wrote 3 files, read-only
```

### `teeka check`

Reads every approved note and checks each citation in it: links and
wikilinks, cited files and line ranges, commit links, and code blocks that
name the file they quote (```` ```py quote=src/a.py ````).
A hash counts as a commit only in a commit link. In a
workspace inside a git repository, every note not imported is also
checked against that repository: at HEAD, then its uncommitted files, with
lines read from the working copy. Notes that
came in by import are also checked against their source at the import
commit. Missing files, line numbers past the end and links that leave the
workspace break a citation; unknown commits, drifted quotes and source
files changed since the import are warnings. It exits 1 if any citation
breaks, 0 if there are only warnings, and with its error's code (below) if
it could not run. If it cannot read a source, it names the source and,
unless a citation broke (1), exits 5: unchecked is not a pass. It never
writes anything.

```text
$ teeka check
research/plan.md:2: missing: gone.md
research/plan.md:5: line out of range: src/a.py:40-42 (src/a.py has 12 lines)
research/plan.md:12: warning: drifted quote: src/a.py (1 of 2 lines found in src/a.py)
```

What counts as a citation and how paths are found:
[docs/check.md](docs/check.md).

### `teeka flag`

Puts a sticky note on a span of an approved note: a caveat, with what it
cites. It needs no approval and changes no note; `teeka flags` lists open
flags, and `teeka check` warns on the span and on every note that cites
it. A `--blocker` flag fails `teeka check` until it is dismissed.

```text
$ teeka flag notes/plan.md#L2-L3 -m "the record says 0.23" --by agent
f3a9c01b2d4
$ teeka flags
notes/plan.md#L2-L3  1 flag (agent)
  f3a9c01b2d4 agent: the record says 0.23
```

More: [docs/flag.md](docs/flag.md).

### `teeka settings`

Settings are typed keys with a default. Every change is a line in
`.teeka/settings.jsonl` saying who changed what, when and why, so the file is
also the audit trail. A change needs a reason (`-m WHY`, anywhere on the
line). While a change is written, teeka holds `.teeka/settings.lock`; if a
run is killed and leaves it behind, teeka names it, and you remove it by
hand.

| Command | What it does |
| --- | --- |
| `teeka settings show [KEY]` | Every key (or one) with its value, where the value comes from, and what it means |
| `teeka settings get KEY` | The value alone, for scripts |
| `teeka settings set KEY VALUE -m WHY` | Override a key for this workspace |
| `teeka settings unset KEY -m WHY` | Drop your override |
| `teeka settings history KEY` | Every change to a key, oldest first |

```text
$ teeka settings set dedupe.similarity_cutoff 0.4 -m "too many near-duplicates merged"
$ teeka settings show dedupe.similarity_cutoff
dedupe.similarity_cutoff = 0.4 (user; default 0.34)
  how similar two entries must be (0 to 1) to count as duplicates
$ teeka settings history dedupe.similarity_cutoff
2026-12-15T23:10:09.180514371+00:00	user	- -> 0.4	teeka settings	too many near-duplicates merged
```

`teeka tune`, which will fit values from logged cases, is not built yet
([#13](https://github.com/d3banjan/teeka/issues/13)).

### `teeka install --project [--agents-md]` and `teeka install --user`

Writes the agent skill, [crates/teeka-cli/skill/SKILL.md](crates/teeka-cli/skill/SKILL.md),
where coding agents look for skills. It tells an agent how to follow a
note's citations, how to cite, how to propose a change from a scratch
folder (approved notes are read-only), and when to run `teeka check
--json`.

| Written to | Read by |
| --- | --- |
| `.agents/skills/teeka/SKILL.md` | Codex, Cursor, GitHub Copilot, Gemini CLI, OpenCode |
| `.claude/skills/teeka/SKILL.md` | Claude Code |

`--project` writes them under the current folder, to commit with the
repository; `--user` under your home folder, for every repository on
this machine. There is no default: say which. `--project --agents-md`
also keeps a short block in `AGENTS.md`, between `<!-- teeka:begin -->`
and `<!-- teeka:end -->`, that points agents without skill support at the
skill. Running install again brings every copy up to date and never adds
a second block. Install refuses, writing nothing, if a symlink or a file
is in the way of a copy, or if `AGENTS.md` has markers other than one
begin line then one end line outside code blocks. Each file is replaced
whole, through a temp file, so an interrupted install never leaves one
half written.

```text
$ teeka install --project --agents-md
wrote .agents/skills/teeka/SKILL.md (Codex, Cursor, Copilot, Gemini CLI, OpenCode)
wrote .claude/skills/teeka/SKILL.md (Claude Code)
updated AGENTS.md (agents that read AGENTS.md)
```

### `teeka reanchor`

Finds quoted spans again in a new snapshot of a source. It reads one JSON
case per line on stdin and answers one line per case. Given the older
snapshots too, it carries the span through each diff and guesses far less
(this is what `teeka check` does for cited lines).

```text
$ echo '{"quote":"two","prefix":"one ","suffix":" three","src_start":4,"src_end":7,"text":"zero one two three"}' | teeka reanchor
{"start":9,"end":12,"status":"moved","via":"quote"}
```

The status is `unchanged`, `moved`, `changed`, `orphaned`, or, with
history, `ambiguous`. Protocol, history lines included:
[docs/reanchor.md](docs/reanchor.md).

## Exit codes

Every command exits with one of these, so a script or a coding agent can
act on the code alone. They are part of the interface and never change
meaning. (Like other Unix tools, teeka stops quietly, ended by SIGPIPE,
when the program reading its output closes the pipe.)

| Code | Meaning | What to do |
| --- | --- | --- |
| 0 | done | carry on |
| 1 | `teeka check` found a broken citation, an open blocker flag or an unreadable flag file | read its findings |
| 2 | bad arguments | fix the call |
| 3 | not found: a proposal, import plan, file or folder | look it up (`teeka status` lists open proposals) |
| 4 | refused: the workspace, or what you gave teeka, blocks it; the message says if part of it already happened | run the command on the `next:` line, or fix what the message names |
| 5 | failed: I/O, a store teeka cannot read, or a source `teeka check` cannot read | stop and report |

### `--json`

`teeka check`, `teeka flags`, `teeka show` and `teeka status` take
`--json` for a program that wants structure rather than lines: one JSON
document on stdout. The exit codes stay as above.

```text
$ teeka status --json
{"files":[{"path":"notes/a.md","state":"unwritten"}],"proposals":[{"id":"p3","intent":"cite the 2024 survey"}]}
$ teeka check --json
{"findings":[{"breaks":true,"detail":"","line":2,"note":"plan.md","problem":"missing","reference":"gone.md"}],"unchecked":[],"unreadable_flags":[]}
$ teeka show p3 --json
{"approved_since":[],"files":[{"diff":"--- a/a.md\n...","kind":"changed","path":"a.md"}],"intent":"...","proposal":"p3"}
```

A file's `state` is `unwritten`, `changed_outside` or `missing`; a
file's `kind` is `added` or `changed`; a finding's `problem` is
`missing`, `absolute`, `outside`, `line_out_of_range`, `unknown_commit`,
`changed`, `moved`, `deleted`, `untracked`, `added_later`,
`drifted_quote`, `ignored`, `flagged`, `blocker` or `rests_on_flagged`,
and `breaks` says whether it fails the check. With `--json`, an error is
one JSON
object on stderr:

```text
$ teeka show p9 --json
{"error":{"class":"not_found","message":"no open proposal p9","next":"teeka status"}}
```

`class` is `usage`, `not_found`, `refused` or `failed` (exit 2 to 5);
`next` is there only when there is a command to run next.

### Errors as text

An error is one `teeka: ...` message on stderr, then, when there is a
command to run next, a `next: ...` line:

```text
$ teeka approve p9
teeka: no open proposal p9
next: teeka status
$ echo $?
3
```

## Benchmarks

Re-anchoring quoted spans across real Wikipedia edits, on 200 articles the
anchorers were not developed on (24,993 cases):

| Anchorer | Found exactly | Silent wrong anchors | Flags on unchanged text |
| --- | --- | --- | --- |
| `teeka reanchor`, search only | 88.8% | 135 (0.5%) | 6 |
| `teeka reanchor` with every revision (what `teeka check` uses) | 90.7% | 4 | 461 |

On the 200 articles they were developed on (26,391 cases): exact string
match finds 80.5%, fuzzy (diff-match-patch) 83.9%, search-only teeka 87.7%
with 80 silent errors, and teeka with every revision 89.7% with 16.

A silent wrong anchor points at the wrong text without a flag, the one error
nobody notices. When teeka is unsure it answers `changed`, `ambiguous` or
`orphaned`, so the caller can send the case to a person. With history,
teeka trades about 130 fewer silent errors for about 450 more flags.

Speed on a 4-core 2.3 GHz Xeon: re-anchoring takes 0.06 ms per unchanged
quote and 3.3 ms per edited one on a 24 KB page; importing and approving
1,000 notes takes about 2.5 s; proposing and approving one changed note
takes about 0.02 s.

Datasets, method and all numbers: [docs/benchmarks.md](docs/benchmarks.md).

## Documentation

- [docs/import.md](docs/import.md): the import plan file and `SOURCE.md`
- [docs/check.md](docs/check.md): what `teeka check` reads and reports
- [docs/flag.md](docs/flag.md): flags, blockers and how they reach `teeka check`
- [docs/reanchor.md](docs/reanchor.md): the `teeka reanchor` protocol
- [docs/benchmarks.md](docs/benchmarks.md): correctness and speed
- [docs/architecture.md](docs/architecture.md): crates, store and
  re-anchoring algorithm
- [docs/teeka-store-spec.md](docs/teeka-store-spec.md): store design and
  build order
- [docs/release-checklist.md](docs/release-checklist.md): what every
  release must pass, and the v0.1 scope

## Develop

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

All tests are deterministic: fixed texts, and a fixed-seed generator for the
randomized edit tests.

## License

Apache-2.0, except `crates/teeka-store` and `crates/teeka-cli`, which are
GPL-3.0-or-later (see their `LICENSE` files). Why:
[docs/architecture.md](docs/architecture.md#licensing).
