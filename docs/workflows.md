# Workflows: small model tasks over one hyperedge

> [!note] Status
> Design note, 16 Dec 2026. Proposed, not decided. The open choices are at
> the end; nothing here is built. Teeka core still never calls a model.
>
> Parked, 16 Dec 2026: no MCP server for now. Coding agents use the `teeka`
> CLI plus a skill, so the runner below would be driven through the CLI.
> Picked up again once that plugin ships.

## Summary

- **Contract.** A harness reads the workspace and writes one proposal.
  Nothing else. Teeka does not care who wrote the proposal, because
  `teeka approve` is the gate.
- **Unit of work: the hyperedge.** One claim in a note plus every source
  span it cites. Today Teeka has plain edges (one citation, one target); a
  hyperedge groups the edges that share a claim. See
  [Edges today](#edges-today-hyperedges-next).
- **Two layers per hyperedge.** `teeka check` is the deterministic layer:
  it finds the edges and flags what broke. A workflow is the model layer: it
  takes one flagged hyperedge and proposes the fix.
- **Workflow types, not one workflow per edge.** A handful of typed tasks
  (start with three: reanchor, verify claim, update from source), each run
  once per flagged hyperedge. The flag kind picks the type.
- **Sandbox = the hyperedge.** A runner, outside core, starts the model as
  a subprocess under bwrap (Linux) or Seatbelt (macOS), as Codex does. It
  mounts the cited sources read-only and a scratch copy of the claim's block
  read-write; network is off or limited to the model gateway. On exit the
  runner diffs the scratch copy into a proposal.
- **Built for Bonsai 2.5.** Each workflow gives the model a fixed input and
  a closed output: a GBNF grammar or JSON-schema enum over candidates that
  Teeka computed. The model judges; it never searches. That is the numbers
  pilot's lesson: Bonsai looped when it chose what mattered, and did well on
  "judge this value against these records".
- **Escalation is a flag.** When the model declines, the hyperedge goes to
  the review list. No bigger model in v1.

```mermaid
flowchart LR
    W[approved workspace] --> C[teeka check]
    C -->|flags per edge| G[group edges by claim]
    G --> H[hyperedge: claim block + cited spans]
    H --> D{flag kind}
    D -->|drifted quote, line out of range, moved| RA[reanchor]
    D -->|value vs record| VC[verify claim]
    D -->|changed since import| US[update from source]
    RA --> SB
    VC --> SB
    US --> SB
    SB[sandbox: sources ro, scratch rw, grammar out] --> PC[post-check]
    PC -->|passes| P[proposal with intent]
    PC -->|declined or fails| R[review list]
    P --> A[teeka approve or deny]
```

## Edges today, hyperedges next

What is built today is edges, not hyperedges:

- `teeka check` reports one finding per citation: a note, a line, one
  reference (`crates/teeka-cli/src/check.rs`, `Finding`).
- The core's `Ref` is one section pointer and one source anchor
  (`crates/teeka-core`, `pointer::Ref`, `check_ref`).
- The citation notation draft maps a citation to a W3C annotation with the
  claim as body and one target.

The W3C model already allows a hyperedge: an annotation may have several
targets. So the proposal is:

- **A hyperedge is one annotation:** body = the claim, targets = every span
  the claim cites, each a W3C selector as now.
- **The claim is the smallest Markdown block that holds the citations:**
  a paragraph, a list item or a table row. `teeka check` already parses notes
  with pulldown-cmark, so grouping its edges by block is deterministic.
- **Edges stay the stored unit.** The hyperedge is derived by grouping, so
  nothing changes on disk until a workflow needs more.

Example: this list item is one hyperedge with three edges.

```markdown
- Pass rate rose to 0.82 after the fix in `3f1c2ab`
  (`results/run7.json`, `src/eval.py:40-52`).
```

| Edge | Target | Today's flag |
| --- | --- | --- |
| 1 | commit `3f1c2ab` | warning: unknown commit |
| 2 | `results/run7.json` | none |
| 3 | `src/eval.py:40-52` | warning: changed since import |

A workflow sees all three together, because whether "0.82" still holds
depends on the record and the code at once.

## The harness contract

A harness, whatever it is (teeka-mark, Claude Code, Codex, a script, or the
runner below):

1. reads the workspace (or, under the runner, only the hyperedge);
2. writes changed files into a folder;
3. hands that folder to `teeka propose -m INTENT DIR`.

It never writes approved files, never approves, and never calls Teeka's
store directly. A harness that misbehaves can at worst write a bad
proposal, which is denied.

## The runner

A separate program (working name `teeka-run`, Apache-2.0, no pijul) that
Teeka core does not link:

```text
$ teeka check --json | teeka-run --workflow reanchor --model bonsai-2.5
r/plan.md:5  reanchor  proposed p14 (src/a.py:40-42 -> src/a.py:44-46)
r/plan.md:12 reanchor  declined: quote found twice, needs review
1 proposal, 1 for review
$ teeka show p14
```

(`teeka check --json` does not exist yet; the runner needs check's
findings in a machine form, and that is a small CLI change of its own.)

For each flagged hyperedge it:

1. renders the input packet (below) from the claim block and the cited
   spans, at the commits the edges pin;
2. builds the mount view: cited files read-only, a scratch copy of the
   claim's note read-write, nothing else;
3. runs the workflow's model command inside the sandbox, with the
   workflow's grammar;
4. runs the workflow's post-check on the output;
5. writes the scratch copy into a folder and calls `teeka propose`, one
   proposal per run (one intent, many hyperedges), so a review is one
   `teeka show`.

```text
bwrap --ro-bind src/ /in/src --ro-bind results/ /in/results \
      --bind scratch/ /out --unshare-net -- llama-cli ... --grammar-file reanchor.gbnf
```

On macOS the same view is a Seatbelt profile; in the cloud product it is a
container. Only the mount list changes.

## Three workflows

Every workflow has the same four parts: an input packet that Teeka fills,
a closed output, a deterministic post-check and an intent line.

### reanchor

- **Trigger:** line out of range, drifted quote, missing file that git
  shows as moved.
- **Input:** the claim block, the old cited span, and the candidate spans
  that `teeka reanchor` (quote search) and `git log --follow` find, numbered.
- **Output:** `{"pick": 2}`, `{"pick": "none"}` or `{"decline": "reason"}`,
  with `pick` an enum over the candidate numbers.
- **Post-check:** the picked span exists and the rewritten citation
  resolves under `teeka check`.
- **Example intent:** `reanchor 4 citations in r/plan.md after src/a.py moved`.

### verify claim

The numbers pilot, generalised.

- **Trigger:** a claim block that holds a number or a categorical value
  next to a cited record (JSON, YAML, TSV).
- **Input:** one row per value found in the claim, and the record's key
  paths with their values (the lookup).
- **Output:** per row, a key path from the enum, `no_key` or `decline`.
- **Post-check:** the key path resolves, and the cited value equals the
  claim's value (numbers to the claim's precision; categoricals by the
  record's canonical form, once the alias decision lands).
- **Result:** matches become pinned pointers in the proposal; mismatches
  become a flag line in the note for review, never a rewritten number.

### update from source

- **Trigger:** changed since import, on a cited file that still exists.
- **Input:** the claim block, the old cited span and the new one, as a
  diff.
- **Output:** `still_holds`, `outdated` or `decline`, and for `outdated`
  a rewritten claim block, constrained to change only the sentences that cite
  the changed span.
- **Post-check:** the citations in the rewrite are the same set as before
  (no dropped or invented sources), and `teeka check` passes on it.
- **Example intent:**
  `update 3 claims in r/results.md after results/run7.json changed`.

This one writes prose, so it is the likeliest to need a bigger model. It
goes third, after the first two work on lean-mining.

## Where the numbers stand

- **`teeka check` on lean-mining (15 Dec):** 7,016 references, 771
  dangling; on the gold set it caught 8 of 13 broken references (9 with
  draft PR 21). This is the trigger set for reanchor.
- **Numbers pilot (15 to 16 Dec):** Bonsai matched 3,245 of 3,420 record
  values when tagging sources, but looped on 73 of 87 note-reference calls
  when it had to choose which numbers mattered. The OK'd rerun has a regex
  pick the numbers and the grammar fix one row per number. That rerun is
  verify claim's first run.

## What this does not do

- No workflow per edge: workflow types stay few, and each runs per flagged
  hyperedge.
- No search inside the sandbox. If the input packet lacks what the model
  needs, the packet is wrong, and the fix is in Teeka, not in the prompt.
- No model in `teeka check`, and no model in Teeka core.
- No new workflow type until the first two are proven on lean-mining.

## Open choices for Debanjan

1. **Claim granularity:** smallest Markdown block (proposed), sentence, or
   section.
2. **Where the runner lives:** a new Apache crate in this repo, or grow
   teeka-mark into it.
3. **Escalation:** decline to the review list only (proposed), or retry a
   declined hyperedge with a bigger model.
4. **Order:** reanchor first (deterministic candidates, easiest to score
   on the check gold), then verify claim (the numbers rerun), then update
   from source.
