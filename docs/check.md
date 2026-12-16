# teeka check

`teeka check` reads every approved note (`.md`, `.markdown` or `.mdx`) in
the workspace and checks each citation in it. Notes that came in with
`teeka import` are also checked against their source repository, as it was at the
import commit. Every other note, when the workspace sits inside a git
repository (a code repository whose notes an agent keeps, say), is
checked against that repository as it is now: see
[The repository the workspace sits in](#the-repository-the-workspace-sits-in).
The check is read-only and deterministic: it knows files,
lines, commits, links and quoted blocks, and no programming language. Code
is cited by path, line and commit, never by symbol.

## What counts as a citation

Notes are read with a Markdown parser, so nothing inside code blocks or
inline code is taken for a link, and nothing in YAML front matter is read.
Paths named in prose are read too (`see src/a.py:12`), but a
code block is not a quote unless it says so (a block under a citation is
often a plan saying what to write, or a command), and
a bare hash (`3f1c2ab`, in prose or inline code) is not a commit: session
IDs and checksums look the same. A commit is cited by linking it.

| Written as | Read as |
| --- | --- |
| `[text](path.md)`, `![img](a.png)` | a link |
| `[text](../src/a.py#L12)`, `#L12-L14` | a link with lines |
| `[text](/docs/a.md)` | a link from the root (the workspace's, or the source's), `..` resolved |
| `[[name]]`, `[[folder/name\|alias]]` | a wikilink: a note of that base name anywhere, any case |
| inline code that is wholly a path: `src/a.py`, `src/a.py:12`, `src/a.py:12-20`, `src/a.py:12:5`, `results/` | a cited file or folder, with lines |
| a word in prose that is a path with an extension: `see src/a.py:12` | a guessed citation |
| `[text](https://github.com/o/r/commit/3f1c2ab)` or `<https://...>`, GitLab's `/-/commit/`, `.patch` or `.diff` | a commit, if `o/r` is a remote of the note's source |
| a fenced block whose info string names its file: ` ```lean quote=src/A.lean:10-20 ` | a quote of that file (the path is resolved like inline code) |

A path in inline code needs one of the extensions `md`, `lean`, `py`, `rs`,
`json`, `yaml`, `yml`, `toml`, `sh`, `ts`, `js`, `tsv`, `csv`, `txt`,
`ipynb`, `tex`, `bib`, or a trailing `/`. A commit link counts when its
host, owner and repository match a remote of the source (any URL form:
`https://`, `ssh://`, `git@host:o/r.git`, with or without `www.`), and is
checked against every commit the source has. A note with no source, or a
source with no remote, has no commit links to check; neither has a source
whose only remote uses an SSH host alias (`git@github-work:o/r.git`) or
another SSH host (`ssh.github.com`), since no link carries that host: add
an `https://` remote. Commit links inside a pull request
(`/pull/5/commits/<hash>`) are not read. Other links with a URI scheme (`https:`,
`mailto:`, `tel:`, `data:`, `doi:`...), links starting `//` and anchors in
the same note are not checked; a `file:` link is an absolute path. Link
targets are percent-decoded, and `?query` is dropped. A wikilink whose name
holds `[`, `]` or `^` is text. A prose word is taken without the punctuation
around it; a word holding `://` is a URL and is skipped, but a URL written
without its scheme (`github.com/u/r/a.md`) reads as a path and is reported
missing. Text that an escape splits (`gone\_file.md`) is read whole. A bare
name guessed from prose (`Node.js`) counts only if some file has, or once
had, that name: a guess that names nothing is not reported.

## The repository the workspace sits in

When the workspace folder is inside a git repository with at least one
commit, that repository is the source of every note no import copied in,
and its paths are written from the note's place in the repository (a
workspace in `notes/` cites `../src/a.py`, or `/src/a.py` from the top).

1. A cited path resolves at the repository's HEAD first, then as a file
   in its working tree or index that git does not ignore (written or
   staged, not committed yet).
2. Line numbers and quotes are read from the working copy, so an edit
   counts before it is committed. A file the working copy no longer has
   as a regular file, or reaches only through a symlinked folder, is read
   as HEAD has it; nothing is read through a symlink.
3. A cited file that is on disk but ignored by git (generated output,
   say) is the warning `ignored by git`: it can be read, not verified.
4. A commit link whose repository is one of its remotes is checked
   against the repository's history.

A symlink in the working tree is found, and its lines are not read.

## How a path is resolved

1. Relative to the note, in the workspace.
2. For an imported note: relative to the note's place in the source, then
   from the source's root, at the import commit. A path inside a submodule
   is not followed. A symlink counts as found; its lines and quotes are not
   checked (git holds only the path it points to).
3. A bare file name or partial path in inline code or prose
   (`geometry.py`, `shapes/circle.py`) is found as the end of a path, in
   the source and then in the workspace. If several files end that way, it
   counts as found and its lines are not checked, nor is a quote of it.
4. Not at the import commit but in the source's working tree: a warning,
   "added to the source after import" if a later commit has it, else "not
   in the source's history" (ignored or untracked).
5. Not found, but a path in the source's history ends that way: missing,
   "in the source's history, not at the import commit" (deleted or moved
   before the import). This holds for bare names in prose too.

An import counts once its `SOURCE.md` is approved, with the plan and the
commit `SOURCE.md` records (`` at commit `3f1c2ab`, plan `i3` ``). A plan
made later and never applied changes nothing, even one that cannot be
read; a plan that cannot be read stops the check (exit 5) only when a
`SOURCE.md` names it, or names no plan; so does a plan that `SOURCE.md`
rests on and is gone. A `SOURCE.md` that an approved import copied from
its source is a note, not an import record. A note belongs to the
import that copied it (the deepest, if two did); a note added later, by
`teeka propose`, is checked against the workspace only.

## What it reports

```text
$ teeka check
r/plan.md:2: missing: gone.md
r/plan.md:5: line out of range: src/a.py:40-42 (src/a.py has 12 lines)
r/plan.md:7: warning: unknown commit: https://github.com/o/r/commit/abc1234def
(not in the source's history)
r/plan.md:9: warning: changed since import: src/a.py (src/a.py differs
from the import commit)
r/plan.md:12: warning: drifted quote: src/a.py (1 of 2 lines found in src/a.py)
r/plan.md:14: warning: moved since import: src/b.py:3-4 (lines 3-4 of
src/b.py: now lines 5-6)
r/plan.md:15: warning: changed since import: src/b.py#L9 (line 9 of
src/b.py: edited (now line 11))
```

(`r/` is the import's folder; long lines are wrapped here, not in the
output.)

| Problem | Meaning | Breaks |
| --- | --- | --- |
| missing | no such file, folder or note | yes |
| absolute path | names one machine's files (`/home/...`, `~/...`, `file:`), or a root link that is not there | yes |
| outside workspace | a relative link climbs above the workspace | yes |
| line out of range | past the end of the file (`:0` names the whole file) | yes |
| unknown commit | a linked commit of the source that its history does not have | no, a warning |
| drifted quote | the block has lines its file does not | no, a warning |
| changed since import | the cited source file differs in the source's working tree, committed or not; for a citation with lines, those lines were edited, deleted, or can no longer be told apart from a copy | no, a warning |
| moved since import | the cited lines are unchanged in the source's working tree, at other line numbers | no, a warning |
| deleted since import | the cited file was in the source at the import commit and is gone from its working tree (renamed counts) | no, a warning |
| added to the source after import | the file is in the source's working tree, committed after the import commit | no, a warning |
| not in the source's history | the file is only in the source's working tree, never committed | no, a warning |
| flagged | a span with open flags ([flag.md](flag.md)) | no, a warning |
| blocker | a span with an open blocker flag | yes |
| rests on a flagged span | a citation of a flagged span, directly or through other notes | no, a warning |

A quote is checked line by line against the file at the import commit (or
the approved note), ignoring indentation, blank lines and lines with an
elision (`...` or `…`). With lines (`quote=a.py:10-20`, `#L10-L20`), only
those lines of the file count; `:0` or none means the whole file. Every
line of the block counts: a block with any line the file does not have
there drifts, even if none of its lines is in the file. A `quote=` that
names a folder or nothing (`quote=`, `quote=:3`) is missing; one that
names a URL is not read. `quote=` may follow the language after a space or
a comma (`rust,quote=a.rs`).

Unknown commits are warnings because a commit can be in the remote and not
in this clone. Drifted quotes are warnings too.

### Cited lines in a changed file

A citation with lines (`src/a.py:3-4`, `src/a.py#L3-L4`) into a file
that changed since the import is followed to its copy in the source's
working tree (edits not committed yet included), so a line added
elsewhere in the file does not flag it. The lines are carried through
each first-parent commit up to HEAD that changed the file, then to the
working tree, in order: whole lines across each diff, then words inside
edited lines (see [reanchor.md](reanchor.md), "With history"). They are
unchanged only when that walk and a context search on the latest copy
agree; then nothing is reported if the line numbers are the same, and
"moved since import" with the new numbers if not. Anything else is
"changed since import", saying whether the lines were edited, deleted,
or now match several copies. When HEAD does not descend from the import
commit (a rewritten history), the import commit's copy is compared with
the latest directly. A commit after which the file is gone, a symlink or
a submodule is skipped. Blank lines at either end of the range move with
the lines between them. A citation without lines, or of blank lines only,
keeps the per-file warning. A source with no working tree (a bare clone) is
read at HEAD.

The exit code is 1 when any citation breaks, 0 when there are only warnings
or nothing to report, and that of the error's class when the check could not
run (see [Exit codes](../README.md#exit-codes)). A source that
cannot be read here (moved, or not a git repository) is named on stderr,
and citations into it that the workspace cannot answer are not checked.
The check still reports what it found and exits 1 if a citation broke;
otherwise it exits 5, since an unchecked source is not a pass.
With `--json` the report on stdout lists such sources under `unchecked`
and unreadable flag files under `unreadable_flags`; stderr carries an error
object only when the exit is 5.

```mermaid
flowchart LR
    N[approved note] --> P[Markdown parser]
    P --> C[links, wikilinks, code paths,<br/>commit links, quote= blocks]
    C --> W{in workspace?}
    W -- yes --> OK[line and quote check]
    W -- no --> S{imported note?}
    S -- yes --> G[source tree at import commit]
    G -- found --> OK
    G -- gone now --> D[warning: deleted]
    G -- differs now --> L{cites lines?}
    L -- no --> CH[warning: changed]
    L -- yes --> F[follow them through<br/>each commit to the working tree]
    F -- same lines --> OK
    F -- other lines --> MV[warning: moved]
    F -- edited, deleted<br/>or ambiguous --> CH
    G -- working tree only --> U[warning: added later,<br/>or not in history]
    G -- not found --> M[missing]
    S -- no --> M
```
