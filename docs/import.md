# teeka import

Bring an existing project's notes into a teeka workspace without touching
the original. Defined by what the lean-mining import needed; anything else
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
   can be reviewed and edited.
2. **Review the plan.** A person reads it, settles every `review` row as
   `copy` or `cite`, and changes any other row. The plan file is the
   approval: apply does exactly what it says.
3. **Apply.** Opens one proposal, `Import <name>@<commit>`, that adds each
   `copy` row (read from the source, never moved) and a `SOURCE.md`.
4. **Approve** with `teeka approve`, as for any other change. The files are
   written then, read-only like every approved file.

teeka never calls a model, so marking is not part of import. Apply prints
the next steps, and marking runs when the person starts it.

## Example

```text
$ teeka import plan ~/Code/Research/lean-mining --into projects/lean-mining
i1: 836 copy, 1460 cite, 59 review (source 20adfc9, 4 files modified)
wrote .teeka/imports/i1.tsv; settle the review rows, then apply

$ teeka import apply i1
opened p7 "Import lean-mining@20adfc9": 840 files and SOURCE.md
next: teeka approve p7; then run marking when ready
```

## Plan file

`.teeka/imports/i<n>.tsv`: a header of `# key: value` lines, then one row
per file: action, path relative to the source, reason (the same columns as
the lean-mining manifest). `uncommitted` is a digest of every file that is
not as at the commit (modified or untracked) when the plan was made.

```text
# source: /home/me/code/lean-mining
# commit: 20adfc9
# modified: status/papers/lazy-rudder.yaml
# uncommitted: blake3:5f0c…
# into: projects/lean-mining
copy	AGENTS.md	prose note
copy	memory/feedback_trap_methodology.md	prose note
cite	papers/lazy-rudder	submodule
cite	src/Mining/Basic.lean	code, config or data
review	scratch/notes-0505.md	untracked
```

- `copy`: added on the import proposal at the same relative path under
  `into`. It must be UTF-8 text.
- `cite`: stays in the source; cited by commit and path. Code, config,
  data, generated files, submodules, symlinks.
- `review`: undecided. Apply refuses the plan until none are left.

The defaults are deliberately plain: a tracked `.md` file is `copy`; a
submodule, a symlink (which could point outside the source), a file with
an unresolved merge conflict (its copy may hold conflict markers), a file
deleted in the working tree or the index, or any other tracked file is
`cite`; and an untracked (not ignored) file is `review`. Project-specific
calls, such as a generated note to cite or a JSON record to copy, are
edits to the plan.

`commit` is the source's full commit hash (shortened above). `modified`
lists tracked files with uncommitted changes, whose copies are not at
`commit`. Files git ignores are not listed.

## SOURCE.md

Added by apply under `into`: the source path and commit, the modified
files, the date, and the `cite` rows, so the copied notes can point at
what stayed behind.
