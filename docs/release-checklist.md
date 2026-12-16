# Release checklist

Every public release (v0.1, v0.2, ...) goes through this list before it is
tagged and announced. Teeka is announced in public spaces (Show HN,
Lobsters, r/rust, This Week in Rust, the pijul community, Lean Zulip, agent
tool lists) once per release, so each release has to stand on its own: a
stranger installs it, runs the README, and every claim in the post holds.

The first part is the gate for every release. The second part is the scope
of v0.1.

## The gate for every release

### 1. A stranger can install it

Run on a fresh machine or container, with no cached build and no teeka
checkout of your own. Record the date, the OS and the result in the release
issue.

- [ ] `cargo install teeka --locked` works from crates.io with only a Rust
  toolchain and a C compiler (libgit2 and zstd are built from source).
- [ ] The prebuilt binary for each listed platform downloads from the GitHub
  release, runs `teeka --version`, and its checksum matches.
- [ ] `teeka --version` prints the release version, and `teeka --help` exits 0.
- [ ] The README's install section is the exact command that worked, with
  the minimum Rust version and the system packages it needs.

### 2. The README runs as written

- [ ] Every command in the Quick start and in each command's example runs,
  in order, in a new empty folder, against a small sample notes repository
  that ships in the repo (`examples/notes/`). Outputs match the README
  apart from ids, hashes and dates.
- [ ] This is a test in CI (`tests/readme.rs` or a script CI runs), not a
  manual step, so the README cannot drift from the binary.
- [ ] The Quick start ends with `teeka check` flagging a real break, and the
  README's first screen shows one `check` output before the chart and the
  import plan. The payoff comes in the first five minutes, not after
  editing a TSV.
- [ ] The README names what teeka does not do yet, in one short list.

### 3. A workspace made by the last release still works

Users keep their notes in `.teeka/` across upgrades. Breaking that once, in
public, costs more than any feature gains.

- [ ] The store records its format version, and teeka refuses a newer format
  with a message that names the version to install.
- [ ] CI keeps a workspace made by v0.1 and by the last release, and checks
  that this release reads both: `status`, `check`, `show` and
  `approve` on an open proposal all work.
- [ ] A change to the format comes with a migration and a line in the
  changelog. Bumping the pinned `pijul-core` beta counts as a format change
  until shown otherwise.

### 4. The interface agents rely on is stable

Coding agents call teeka and branch on its exit codes and `--json` output.

- [ ] The exit codes and `--json` fields are written down in
  `docs/agents.md` and tested, not only described in the README.
- [ ] Exit codes and `--json` fields from the last release mean the same
  thing, or the changelog says what changed under "Breaking".
- [ ] The agent skill (`teeka install`) installs and matches this release's
  commands.

### 5. Quality bar

- [ ] CI is green on main at the tagged commit: fmt, clippy with
  `-D warnings`, tests, docs.
- [ ] CI runs on Linux and macOS.
- [ ] A usage error says what was wrong in one line (unknown command,
  missing `-m`) before the usage.
- [ ] Licence check in CI (`cargo deny check licenses`): no AGPL, no
  licence incompatible with GPL-3.0-or-later in `teeka-cli` and
  `teeka-store`, no copyleft in the Apache crates (`teeka-core`,
  `teeka-settings`).
- [ ] `cargo deny check advisories` is clean, or each advisory is noted
  with why it does not apply.
- [ ] No open issue labelled `release-blocker`.

### 6. Every number in the post is the shipped binary's

- [ ] Every benchmark number in the README, `docs/benchmarks.md` and the
  launch post was produced by the tagged binary, or is labelled as
  something else (a prototype, a baseline) next to the number.
- [ ] The post says which command each number measures. Today the table
  measures `teeka reanchor`, which `teeka check` does not use yet.
- [ ] Misses are published with the wins: silent wrong anchors, flags, and
  the cases teeka gets wrong. The unseen-set number leads, not the number
  from the set the anchorers were tuned on.
- [ ] Baselines and teeka are scored on the same gold labels, and the
  scoring harness is public, so the run is reproducible from a public
  commit and named datasets.

### 7. Release mechanics

- [ ] `CHANGELOG.md` has a section for the release: Added, Changed,
  Breaking, Fixed, Known issues.
- [ ] Version bumped in `Cargo.toml`; tag `vX.Y.Z` on main.
- [ ] Crates published in dependency order: `teeka-core`,
  `teeka-settings`, `teeka-store`, then `teeka` (the CLI). Path
  dependencies carry a version so they can be published.
- [ ] GitHub release with binaries, checksums and the changelog section.
- [ ] Announcement drafted from the changelog. It opens with what the last
  post promised and what happened, then one headline, a short demo, the
  benchmark table with misses, and what's next.
- [ ] Post only where the release has something for that audience. r/rust
  and This Week in Rust take every release; Show HN, the pijul community
  and Lean Zulip get the releases that matter to them, not every 0.x.

## v0.1 scope

v0.1 is a passive store that a coding agent uses through the CLI and a
skill: it ingests a notes repository, keeps the notes read-only behind
proposals, and checks that what they cite still holds.

### Must have

- [ ] Agent-ready CLI: the six exit codes, `--json` on `check`, `show` and
  `status`, error objects that name the next command, `teeka install
  --project|--user` writing the skill.
- [ ] PR 21 (explicit commit links and `quote=` blocks) merged, and the
  warn-or-fail choice for drifted quotes and unknown commits settled.
- [ ] Packaging: crates.io with the crate name `teeka` reserved, and binaries
  for Linux x86_64 and macOS arm64 (Linux aarch64 on request).
- [ ] Store format version and the upgrade test (gate item 3), in place
  before the first workspace exists in the wild.
- [ ] The sharp edges found in the fresh-machine run below are fixed.
- [ ] The benchmark-winning anchorer (line IDs + diff + context) ported
  into teeka and used by `teeka check`, then scored as the shipped binary
  on the tuned and the unseen Wikipedia sets (Debanjan, 16 Dec). The
  README table then has no prototype row.
- [ ] `teeka flag` ([PR 29](https://github.com/d3banjan/teeka/pull/29)): a
  person or a coding agent pins a free-text flag on a cited span (it may
  be wrong, needs an update, or deserves less trust), with its evidence.
  Flags stack like sticky notes and gather agreement until the claim is
  updated through a proposal; `teeka check` shows them on the span and on
  the notes that rest on it (Debanjan, 16 Dec). Triage by a local model
  comes later.
- [ ] `examples/notes/`: the runnable five-minute demo the README test uses.
- [ ] The lean-mining case study, as a transcript in the launch post: what
  teeka found in a project its author had stopped trusting.
- [ ] Launch post with the benchmark table, misses included, and one line on
  why the CLI is GPL and the core Apache.
- [ ] `teeka settings`: hidden or kept out of the README. Its only key
  tunes a feature a user cannot see yet.

### Decided by Debanjan before the cut

- [ ] PDF adapter in v0.1 or later.

### Out of v0.1

- MCP server (a thin wrapper over the CLI later).
- LSP, GUI, editor plugins.
- `teeka tune` ([#13](https://github.com/d3banjan/teeka/issues/13)).
- Workflows over hyperedges, and any model calls: teeka never calls a model.
- The read side (`teeka find`, `refs`, `show PATH` for notes).
- Teeka citation tokens (`⟨cite.…⟩`).
- PDF adapter (proposed out, pending the decision above).
- Cloud or hosted versions, and the office-suite B2B extension.

## Fresh-machine run, 16 Dec 2026

Main at `1505f98`, Linux x86_64 container, empty target directory. Followed
the README as a new user: clone, `cargo install --path crates/teeka-cli`,
then the Quick start on a three-file notes repository (a note citing a code
file, the code file, an untracked file).

What worked: the build (1 min 28 s), `import plan`, the refusal while
`review` rows are left, `import apply`, `show`, `approve` (files written
read-only), `propose`, `edit` with no change, `check` flagging a cited file
changed since the import.

Who fixes each: 1, 2 and 11 the agent-ready CLI work
([PR 25](https://github.com/d3banjan/teeka/pull/25)); 4, 8 and 9 the
anchorer port; 3, 6, 7, 10 and 13
[PR 27](https://github.com/d3banjan/teeka/pull/27); 5 packaging; 12 still
needs a design (where a source is found on another machine).

Sharp edges, each a v0.1 must-fix. Items 7 to 13 came from a second pass
by a reviewer on the same build; 7, 8, 10 and 11 were reproduced.

1. **No `teeka --version`.** It prints the usage and exits 2, so a bug
   report cannot say which build it came from.
2. **`teeka --help` exits 2**, and prints the usage three ways the same
   (`teeka`, `--help`, `--version`). A help request is not an error.
3. **`teeka status` in an empty folder makes it a workspace.** The README
   warns about this, but `status` is the first thing a new user or an agent
   runs to look around. Read-only commands should not create `.teeka/`.
4. **A cited source file deleted after import is reported as "changed since
   import"**, a warning, exit 0. The README says `check` tells you when a
   cited source has gone; a deleted file should say so.
5. **Install needs a clone**: there is no `cargo install teeka` and no
   binary. Needs a C compiler too, which the README does not say.
6. **Messages**: "wrote 1 files"; "then run marking when ready" names a
   private tool a new user has never heard of.
7. **`teeka check` exits 0 when it cannot check.** With the source folder
   moved away it prints `source ... could not be read; references into it
   were not checked` and exits 0, and a line-out-of-range break it reported
   a moment earlier disappears. The README promises exit 2. An agent or CI
   reads this as all clear.
8. **Uncommitted changes in the source are not seen.** Editing a cited file
   without committing gives no warning; the warning comes only after
   `git commit`.
9. **"Changed since import" is per file.** Appending a line flags a
   citation of lines 1-2 that did not change. This is where the anchorer
   belongs.
10. **A subfolder becomes a second workspace.** `cd research && teeka status`
    prints nothing, exits 0 and creates `research/.teeka/`. Teeka does not
    look upward for the workspace, so an agent in a subfolder is told all
    is in order.
11. **Usage errors do not say what was wrong.** `teeka chekc`, `teeka show`
    with no proposal, and `teeka propose` without `-m` all print the full
    usage and exit 2 with no error line.
12. **`SOURCE.md` holds the absolute source path**, so a shared note leaks
    the home folder, and `check` cannot find the source on another machine
    (which then hits item 7).
13. **`teeka reanchor` errors are raw serde text**, such as
    `missing field 'src_start' at line 1 column 15`.
