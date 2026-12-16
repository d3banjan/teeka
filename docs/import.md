# teeka import

Bring an existing project's notes into a teeka workspace without touching
the original. Defined by what the first real import needed; anything else
waits for a use.

## Flow

```mermaid
flowchart LR
  S[source repo<br/>read-only] --> P["teeka import plan SRC --into DIR"]
  P --> M[".teeka/imports/i1.tsv<br/>one row per file"]
  M -->|review, edit| A["teeka import apply i1"]
  A --> PR["proposal: Import NAME@COMMIT<br/>copies + DIR/SOURCE.md"]
  PR --> AP["teeka approve"]
  AP --> F[files written under DIR, read-only]
  AP -.you run it.-> K["marking, a separate command"]
```

1. **Plan (dry run).** `teeka import plan` gives every file in the source
   an action and a reason. Nothing is copied. The source is the top of a
   git repository; the workspace may not be inside it, and the
   destination may not overlap it. The plan is a TSV file, so it
   can be reviewed and edited; a source holding a file whose name has a
   tab or line break cannot be planned until it is renamed.
2. **Review the plan.** A person reads it, settles every `review` row as
   `copy` or `cite`, and changes any other row. Every source file keeps
   exactly one row, and nothing else gets one: apply refuses a plan that
   lost, doubled or invented a row. The plan file is the approval: apply
   does exactly what it says.
3. **Apply.** Opens one proposal, `Import <name>@<commit>`, that adds each
   `copy` row (read from the source, never moved) and a `SOURCE.md`. If
   the source's commit, its set of uncommitted files, or any file outside
   the commit changed since the plan, apply refuses and asks for a new
   plan. Two open imports can't add the same path, or both create the
   same new folder: approve or deny (`teeka deny`) the first. Apply
   stages every file at once, one patch per file: if it fails or is
   stopped, the proposal holds none of them. It refuses files that could not
   sit on disk beside the workspace's and every open proposal's: two names
   that differ only in letter case (one file on macOS and Windows) or
   Unicode form (one file on macOS), or a file where another path needs a
   folder. Names are stored
   in Unicode NFC, the form every system keeps as it is: `café.md` spelt
   `e` plus a combining accent in the source is copied as `café.md` with
   one `é`.
4. **Approve** with `teeka approve`, as for any other change. The files are
   written then, read-only like every approved file. Approve never writes
   through a symlink. If it stops partway after approving, `teeka write`
   writes the rest.

teeka never calls a model, so marking is not part of import. Apply prints
the next steps, and marking runs when the person starts it.

## Example

```text
$ teeka import plan ~/code/research-notes --into projects/research-notes
i1: 800 copy, 1500 cite, 50 review (source 3f1c2ab, 3 files modified)
wrote .teeka/imports/i1.tsv; settle the review rows, then apply

$ teeka import apply i1
opened p7 "Import research-notes@3f1c2ab": 803 files and SOURCE.md
next: teeka show p7, then teeka approve p7 or teeka deny p7
```

## Plan file

`.teeka/imports/i<n>.tsv`: a header of `# key: value` lines, then one row
per file: action, path relative to the source, reason (the same columns
as the manifest the first import used). `uncommitted` is a digest of
every file that is not as at the commit (modified or untracked) when the
plan was made.

```text
# source: /home/me/code/research-notes
# commit: 3f1c2ab
# modified: status/papers/paper-a.yaml
# uncommitted: blake3:5f0c…
# into: projects/research-notes
copy	AGENTS.md	prose note
copy	memory/feedback_baseline_first.md	prose note
cite	papers/paper-a	submodule
cite	src/core/basic.py	code, config or data
review	scratch/notes-0505.md	untracked
```

- `copy`: added on the import proposal at the same relative path under
  `into`. It must be UTF-8 text. A copy of an untracked or only staged
  file is not in that commit, so `SOURCE.md` lists it apart.
- `cite`: stays in the source; cited by commit and path. Code, config,
  data, generated files, submodules, symlinks. An untracked or only
  staged file left as `cite` is not in that commit, so `SOURCE.md` lists
  it apart, cited by path only.
- `review`: undecided. Apply refuses the plan until none are left.

The defaults are deliberately plain: a tracked `.md` file is `copy`
(unless apply could not copy it: not UTF-8, a name teeka cannot store,
`SOURCE.md` or a folder of that name, in any case, or a name that differs
from an earlier copy's only in letter case or Unicode form); a submodule, a
symlink (which could point outside the source), a file with an
unresolved merge conflict (its copy may hold conflict markers), a file
deleted in the working tree or the index, or any other tracked file is
`cite`; and an untracked (not ignored) file is `review`.
Project-specific calls, such as a generated note to cite or a JSON
record to copy, are edits to the plan.

A name teeka cannot store is one that a system the workspace may be
synced to could not hold, or would take for the store's own: one starting
with `.teeka` in any case, a Windows device name such as `CON` or
`nul.md`, one holding any of `<>:"|?*\` or a control character, or one
ending in a dot or a space.

`commit` is the source's full commit hash (shortened above). `modified`
lists tracked files with uncommitted changes, whose copies are not at
`commit`. Files git ignores are not listed.

## SOURCE.md

Added by apply under `into`: the source path, commit and plan ID (which
`teeka check` reads), the modified files, the date, the `cite` rows, so the
copied notes can point at what stayed behind, and any copy whose source
name is not in Unicode NFC (git knows it by the source's spelling).
