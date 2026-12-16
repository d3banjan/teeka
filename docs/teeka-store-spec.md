# teeka-store: spec and implementation plan

Design of the crate that embeds pijul-core, and the order it is built in.

## Purpose

`teeka-store` is the only crate that links pijul-core. It gives every line of
every tracked document a permanent ID, records changes as patches, keeps
proposals apart from approved text, and hands the Apache core what it needs:
a `LineGraph` per document and a `MoveMap`. Everything about pointers,
sections, quotes and refs stays in `teeka-core`.

## Constraints

- Embed pijul-core; the `teeka` binary ships as GPL-3.0; `teeka-core` stays Apache-2.0 with no pijul dependency
- Pijul atoms are lines (record separator `\n`); pointers are sections over line IDs
- One pijul store per workspace, under `.teeka/`; sidecars stay per document
- No encryption; consistency by a hash check before every command
- Move, swap and reorder patches are built by the command, not by diffing text; the noun and ID map go in the patch's hashed `metadata` under a `teeka` key, merged into pijul's own JSON
- Patches are the truth; the pending view and pointer index are rebuilt
- Approval is per commit (patches plus an intent), like a PR
- No watcher, no daemon; work happens when a command runs

## Dependency

```toml
[dependencies]
pijul-core = { version = "=1.0.0-beta.27", default-features = false,
               features = ["text-changes", "git2", "ondisk-repos"] }
```

- Pinned exactly: the API breaks between betas.
- `git2` is required: the crate does not compile without it.
- `ondisk-repos` brings `mmap` and `zstd`. `mmap` matters: without it the
  anonymous pristine is allocated uninitialised and fails at random.
- Crate `license = "GPL-3.0-or-later"`. `teeka-cli` changes to GPL-3.0 in the
  same PR that makes it depend on `teeka-store`.

## On-disk layout

```
<workspace>/
  notes/foo.md                 approved document, read-only on disk
  .teeka/
    changes/AB/ABCD….change    pijul patches, content-addressed (truth)
    pristine/db                sanakirja graph (cache, never synced)
    log                        approved patch hashes in apply order (truth)
    sidecars/notes/foo.md      sidecar: file hash (later: refs, pointer index)
    pending/p3/notes/foo.md    teeka edit's writable copy while the editor runs;
                               kept if a save can't be staged (`new/` for a new
                               proposal)
    proposals/p3.md            open proposal: base, staged patches, intent (truth)
    ids/<hash>.ids             line IDs a document ever had, up to a log entry (cache;
                               named by the blake3 hash of its path)
```

- **Truth:** patch files, `log`, open proposals, sidecars. **Cache:**
  `pristine/`, `ids/`, the sidecar's pointer-index section. `pending/` is
  neither: it holds only `teeka edit` copies, which may be the one copy of
  someone's unstaged text.
- The pristine is rebuildable by applying `log` in order, so it
  goes in `.stignore` and each machine builds its own. Syncthing then only
  ever merges sets of immutable patch files plus small text files.

## Concepts mapped to pijul

| Teeka | Pijul |
| --- | --- |
| Document | a file in the one workspace pristine (`add_file`) |
| Line ID | `(change hash, byte offset)`, from `output_file` vertices split at `\n` |
| Tombstone | vertex present in the channel graph but not alive |
| Approved state | channel `main` |
| Open patchset / proposal | a channel `p/<id>` forked from `main` |
| Patch | one pijul change; header message = the commit's intent |
| Noun | `metadata` JSON: `{"teeka": {"kind": …, "commit": "p3", …}}` |
| Approve | apply the proposal's changes to `main` (through a scratch channel, below) |
| Deny | drop the proposal channel; its change files are left for later pruning |

## API sketch

```rust
pub struct Store { /* pristine, change store, workspace root */ }

impl Store {
    pub fn open(root: &Path) -> Result<Store>;          // creates .teeka/ on first use
    pub fn track(&mut self, path: &str, text: &str) -> Result<Hash>;

    // Reading
    pub fn view(&self, path: &str, at: Channel) -> Result<StoreView>; // impl LineGraph,
                                                       // .moves() -> &MoveMap
    pub fn render(&self, path: &str, at: Channel) -> Result<Rendered>; // text + conflict blocks

    // Proposals
    pub fn open_proposal(&mut self, intent: &str) -> Result<ProposalId>;
    pub fn stage_text(&mut self, p: ProposalId, path: &str, new_text: &str) -> Result<Hash>;
    pub fn stage_new(&mut self, p: ProposalId, path: &str, text: &str) -> Result<Hash>;
    pub fn stage_move(&mut self, p: ProposalId, path: &str,
                      block: RangeInclusive<LineId>, before: Option<&LineId>) -> Result<[Hash; 2]>;
    pub fn stage_swap(&mut self, p: ProposalId, path: &str,
                      a: RangeInclusive<LineId>, b: RangeInclusive<LineId>) -> Result<Vec<Hash>>;
    pub fn stage_reorder(&mut self, p: ProposalId, path: &str,
                         blocks: &[RangeInclusive<LineId>]) -> Result<Vec<Hash>>;
    pub fn approve(&mut self, p: ProposalId) -> Result<ApproveReport>;
    pub fn deny(&mut self, p: ProposalId) -> Result<()>;

    // Consistency
    pub fn check(&self, path: &str) -> Result<HashCheck>;
    pub fn record_external(&mut self, path: &str, text: &str) -> Result<Hash>;
}
```

- `StoreView` implements `teeka_core::pointer::LineGraph`. `state(id)` is
  `Alive(i)` if the ID is in the rendered lines, `Tombstoned` if a patch on
  the channel added that line to this file (found by scanning the patches'
  new vertices for the file's inode), else `Unknown`.
- Heading levels come from a classifier the caller passes in
  (`Fn(&str) -> Option<u8>`), so the store stays format-agnostic. Markdown ATX
  headings are the only classifier for now.
- The store never touches the user's files. Recording uses an in-memory
  working copy holding just the one document (one file at a time). The CLI
  writes files and flips the read-only bit.
- `LineId.change` in core is a `String`; the store uses pijul's base32 hash.
- pijul's tree of tracked paths is shared by all channels, so a file that
  only a proposal added is in the tree but not alive on `main`: `render`
  checks the file's vertex is alive on the channel, a deny takes such files
  out of the tree, and a rebuild outputs each proposal to put them back.

## Recording

- `stage_text` records the diff between the proposal's current render and
  `new_text`, with the default line separator. Used by `edit`, `insert`, and
  `teeka edit` in `$EDITOR` (diff of the saved pending file).
- Every patch gets `{"teeka": {"kind": "edit" | "move-out" | "move-in" |
  "external" | "resolve", "commit": "<proposal id>"}}`. Pijul only fills
  `metadata` itself when amending (`replaces`, `root`); if the store ever
  amends, the noun is merged into that JSON, never written over it.
- Timestamps come from the clock. Message = the proposal's intent.

## Moves, swaps and reorders

Built from the command, so the ID map is exact.

- **Two records per move.** Record one patch that deletes the block
  (`move-out`, listing the old IDs), then one that inserts the same text at
  the destination (`move-in`, carrying the map). The move-in is built by
  hand: one new vertex holding exactly the block's bytes, with the line
  before the destination (or the file's start) as up context and the line
  at it (if any) as down context. A diff of the file would be a pure insert
  too, but beside equal lines (blank lines) it may reuse a line, split the
  insert or place it a line off. The move-out is a pure delete from a
  diff; beside an equal line it may take that line instead of the block's
  own, which changes no text and leaves the map right.
- A file without a final newline gains one when the block holds its last
  line; when the block goes to the end, the old last line is rewritten to
  gain a newline and the file still ends without one (unless the block
  ends in an empty line, which needs a newline after it).
- The `move-in` patch cannot name its own hash before it is hashed, so the map
  stores new lines as self-relative offsets: `"map": [["<old id>", <offset>], …]`.
  `view(..).moves()` turns them into `LineId { change: <that patch's hash>, offset }`,
  and the per-document cache keeps them with the known IDs.
- A block is an inclusive range of line IDs, first to last. Headings are
  for views; the store never names a block by its title.
- `swap(a, b)`: neighbouring blocks take one move (the later before the
  earlier); others take two, so the lines between them keep their IDs.
  `reorder(blocks)` = keep the longest run already in order and move each
  other block to just after the block that should precede it, so k moves
  make 2k patches. Both check every block before recording anything.
- All of them stay inside one commit, which is the unit of approval.

## Approving and merging

1. Fork a scratch channel from `main`.
2. Apply the proposal's patches to it in order.
3. If a patch approved since the proposal was opened touched a file the
   proposal changes, this is a merge (patches on other files are not).
   Render with conflict blocks, and run the merge rules.
4. If no review items remain: record a `resolve` patch for anything the rules
   changed, apply the proposal's patches plus that patch to `main`, append them
   to `log`, update sidecars, and drop both channels.
5. Otherwise leave `main` untouched and return the review items. The proposal
   stays open; the reviewer fixes it with `teeka edit` and approves again.

Merge rules, checked on eleven two-sided scenarios applied in both orders:

| Rule | Does |
| --- | --- |
| R1 replay | an edit to lines the other side moved is applied to the moved copy |
| R2 collapse | an order conflict whose sides are identical keeps one side |
| R3 flag | a line one side deleted outright and the other rewrote goes to review |
| R4 adjacency | an insert whose next line the other side replaced goes before the replacement |

- The rules live in `teeka-core` (new `merge` module, Apache),
  as pure functions over a base view, two side deltas, their move maps and
  the merged items. The store only produces those inputs. That keeps the GPL
  crate thin and lets the rules be tested without pijul.
- Merges also happen on `reindex` when patch files arrive by sync from another
  machine: the same path, applied to `main`.
- Deferred: one block moved to two places, move vs delete of the same block,
  chained moves across commits, three or more sides, cyclic conflicts.

## Hash check

- Each document's sidecar stores `blake3(file bytes)` as teeka last read or
  wrote them: on `track`, `record_external`, and `baked` (which the CLI calls
  after writing approved text to disk).
- Every command first runs `check`, which compares the file on disk with that
  hash and with the approved render: `Clean`, `Unbaked` (approved text not
  yet written), `External` (changed without teeka) or `Missing`.
- `External`: the CLI decides what to do (open question 3 in the CLI spec);
  the store offers `record_external`.
- The pristine is in step when each channel holds what the truth says: `main`
  the patches in `log` (same count, same last patch), each open proposal the
  log up to its base plus its staged patches. Otherwise (partial sync, crash,
  deleted pristine) opening the store rebuilds it.
- No Merkle is written to synced files: pijul's Merkle depends on apply order,
  so it is only meaningful on one machine.
- The pending view has its own hash in the sidecar; a mismatch there means the
  person saved the pending file, so it is diffed and staged into the proposal.

## Testing

- IDs stable across an edit; tombstones and unknown IDs told apart.
- The eleven merge scenarios in both orders, with the four rules.
- Moves: a pointer into a moved section resolves `moved`; an edit in `$EDITOR`
  that moves text resolves `changed`.
- Hash check: a write that bypasses the CLI is caught; a deleted pristine is
  rebuilt from `log` with the same IDs and, on the same machine, the same Merkle.
- All tests run on temp directories with synthetic text. No network.

## Implementation plan

Each step is one PR.

1. **Skeleton.** `crates/teeka-store` (GPL-3.0-or-later), pinned dependency,
   `Store::open`, `track`, `record_external`, `view` (implements
   `LineGraph`), `render`. Tests: stable IDs, tombstones, unknown IDs. The CLI
   does not link it yet.
2. **Proposals and hash check.** Proposal channels, `stage_text`, `approve`
   without merging (refused when a file the proposal changes was approved
   since it was opened; other files don't block it), `deny`, `log`, sidecar hash and
   Merkle, `check`, pristine rebuild from `log`, and a rebuildable
   per-document cache of known line IDs, so `view` stops reading every patch.
3. **Moves.** `stage_move`, `stage_swap`, `stage_reorder` with two records per
   move; the view's `moves()` builds the `MoveMap` and the cache keeps it.
   Tests through `teeka_core::pointer::resolve`.
The write side comes first, and only what `teeka import` needs: the
benchmark work shapes the importer, the importer builds out the write side
(starting with a real notes repository), and a benchmark then runs on teeka
itself.

```mermaid
flowchart LR
  B[benchmark findings<br/>markers, grep-friendly raw, span citation] --> I[teeka import<br/>step 4]
  I --> W[write side, built out by a first real import]
  W --> R[read side: find, show, refs<br/>step 5]
  R --> T[benchmark with teeka:<br/>public sets imported read-only,<br/>teeka find vs rg]
```

4. **Import.** `teeka-cli` links the store and becomes GPL-3.0. Verbs:
   `import plan`, `import apply`, `approve`, `deny`, `write`, `status`. The
   store gains `stage_new` (a new file on a proposal). See [import.md](import.md).
   Write-side work syncs first with the benchmark findings and the marker
   work (see AGENTS.md).
5. **Read side.** Terminal-friendly verbs for digging into decisions:
   `find` (fed by markers from the marker plugin), `show`, `refs`, with
   grep-friendly output and exact line spans, built on what the write side
   writes.
6. **Benchmark with teeka.** The public sets imported as read-only
   workspaces; `teeka find` compared with plain `rg`.

Cut for now, because import does not need them. They stay in the design
above and come back when a use needs them:

- Merge rules R1 to R4 and the scratch-channel approve (import is one
  writer; a stale proposal is refused, as now).
- The verbs `insert`, `swap`, `reorder`, `review`, `reindex`, `edit
  --quote`/`--ref`, and `approve --max-behind N`. (`propose` came back as
  the way a tool hands a folder of output over as one proposal, and
  `edit PATH` in `$EDITOR` as the way a person changes a note: the
  pending copy lives only while the editor runs, so a copy saved later
  is not picked up yet.)
- Per-machine log files and proposal-ID prefixes (import runs on one
  machine).

Later: link notes to code symbols and their uses, which needs a code index
(an LSP or tree-sitter). Until then only notes are entities, and code is
cited by commit and path.
