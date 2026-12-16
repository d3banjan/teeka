---
name: teeka
description: Use in a folder with a .teeka/ store, or when asked to record, cite or check notes with teeka. Teaches how to read the notes, cite what a claim rests on, propose changes for a person to approve, and check that citations still hold.
---

# Working with teeka notes

Teeka keeps a folder of Markdown notes that only change through
proposals a person approves. Each note cites the files, lines, commits
and pages it rests on, and `teeka check` says when one of those moved,
changed or went away. Use the notes to find why something was decided,
what it rests on, and where the plan changed course.

Run every teeka command from the workspace root, the folder that holds
`.teeka/`. From a folder inside it, teeka refuses (exit 4) and its
`next:` line is the `cd` to run. Outside any workspace, commands that
read one exit 3 (`settings show`, `get` and `history` show defaults
instead); `import plan`, `propose`, `edit -m` and `settings set` would
make the folder a new workspace, so check that `.teeka/` exists before
you run one.

## Reading

The notes are plain Markdown on disk: read them with `cat`, `rg` and
your other file tools. Teeka has no search command.

- To follow a decision, read the note, then open what it cites: the
  links, the paths in inline code (`src/a.py:12-20`), the commit links
  and the quoted blocks.
- Before you rely on a note, run `teeka check --json` and look for
  findings on that note. A finding with `"breaks": true` means the
  citation no longer resolves. A warning, such as `changed` or
  `drifted_quote`, means the source moved on since the note was written,
  so verify the claim before you repeat it.
- Run `teeka flags NOTE` before you rely on a note. Open flags are
  caveats other readers raised; take them into account, and say so if
  you repeat a flagged claim.
- `teeka status --json` lists the open proposals and the files that are
  not as approved.

## Citing

Cite whatever a claim rests on, in a form `teeka check` can follow.
When the workspace sits in a git repository, cite its code by path from
the note's place in the repository: `teeka check` finds it at HEAD or,
not committed yet, in the working tree, and reads lines from the working
copy. A file git ignores is only a warning: it can be read, not
verified, so prefer citing what produced it.

| What | Write |
| --- | --- |
| a note | `[title](other-note.md)` or `[[other-note]]` |
| a file, or lines in it | `` `src/geometry.py:40-52` `` (inline code holding only the path) |
| a commit | `[3f1c2ab](https://github.com/owner/repo/commit/3f1c2ab)`, a link on a host the source, or the repository around the workspace, has as a remote |
| quoted code | a fenced block that names its file: ` ```py quote=src/geometry.py:40-52 ` |
| a web page | `[title](https://...)` (check does not follow web links yet) |

A bare hash (`3f1c2ab`) is not read as a commit, and a fenced block
without `quote=` is not read as a quote: check skips both.

- Cite the narrowest thing that holds the claim: the lines, not the file.
- Use paths relative to the note, or to the root of the source it was
  imported from. Never write absolute paths: they name one machine.
- Cite code by path, lines and commit, never by function or class name.

## Proposing a change

Approved notes are read-only. Never make them writable or edit them in
place. Do not use `teeka edit` either: it opens an interactive editor.

1. Make a new, empty scratch folder for each proposal (`mktemp -d`), and
   copy each note you change into it, at the same path it has in the
   workspace. Copies keep the read-only mode, so make them writable.
2. Edit the copies, or write new notes beside them.
3. Run `teeka propose -m "<why, in one line>" <scratch folder>`. Every
   file in the folder goes into one proposal, or none does.
4. Tell the person the proposal id, such as `p4`, and what it changes.
   `teeka show p4` shows the diff.

```sh
d=$(mktemp -d)
mkdir -p "$d/notes"
cp notes/plan.md "$d/notes/plan.md"
chmod u+w "$d/notes/plan.md"
# ...edit "$d/notes/plan.md"...
teeka propose -m "Record why we moved to the line-ID format" "$d"
```

Approving is the person's decision. Run `teeka approve` or `teeka deny`
only when they ask you to.

## Checking

Run `teeka check --json` after a proposal is approved, after the sources
it cites change, and before you build on a note. It exits 1 when a
citation is broken. When you find one, propose a fix to the note: point
it at where the source is now, or say that the claim no longer holds. It
exits 5 when it could not read a source a note was imported from: the
citations into it went unchecked, so do not read that as all clear.

## When something looks wrong

You read more of the code and history than teeka does. If a claim does
not hold up, even though `teeka check` passes (say a number that
disagrees with the record it cites, or a decision whose premise no
longer holds), do not edit the note: flag it. A flag needs no approval
and changes no note; the person reviews flags later, in one sweep:

```sh
teeka flag notes/plan.md#L40-L44 --by <your agent name> \
  -m "pass_rate here is 0.32, the record says 0.23" \
  --cite records/run1/decision.json#results.pass_rate
```

Propose a change only when you can write the fix itself. If the problem
means your work cannot safely go on, add `--blocker`, then stop and ask
the person: `teeka check` fails until they resolve it. Never dismiss a
flag, yours or another's, unless the person tells you to.

## Exit codes

| Code | Meaning | Do next |
| --- | --- | --- |
| 0 | done | carry on |
| 1 | `teeka check` found a broken citation, an open blocker flag or an unreadable flag file | read the findings |
| 2 | bad arguments | fix the command |
| 3 | not found | look it up (`teeka status`) |
| 4 | refused: the workspace, or what you gave teeka, blocks it | do what the message says, or run the command on the `next:` line |
| 5 | failed (I/O, a damaged store, a source `teeka check` cannot read) | stop and report the message to the person |

An error is a `teeka: ...` line on stderr, followed by `next: <command>`
when there is a command to run next. `next:` is a suggestion: when it
names `teeka approve` or `teeka deny`, ask the person first. With `--json` (check, show and
status only), an error is `{"error": {"class", "message", "next"}}` on
stderr.
