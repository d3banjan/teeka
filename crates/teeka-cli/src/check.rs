//! `teeka check`: every citation in the approved notes, checked against
//! the workspace and, for imported notes, against the source repository
//! at the commit they were imported from. Read-only and deterministic: it
//! knows files, lines, commits, links and quoted blocks, and no language.
//!
//! Notes are read with a Markdown parser. A citation is a link or image,
//! a wikilink, inline code that is wholly a path (with optional lines), a
//! link to a commit of the source repository, or a fenced block that
//! names the file it quotes (` ```py quote=src/a.py `). A path named
//! in prose is read too (a bare name that no file has, or had, is not
//! reported); a hash is a commit only in a commit link.

use crate::error::Error;
use crate::import::{self, Action};
use pulldown_cmark::{
    CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd, TextMergeWithOffset,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::rc::Rc;
use teeka_core::anchor::{self, Alignments, Snapshot, Status, reanchor_history};
use teeka_store::{Channel, Store};

/// What is wrong with a reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Resolves to no file in the workspace or the source.
    Missing,
    /// An absolute path: it names one machine's files.
    Absolute,
    /// A relative link that climbs out of the workspace.
    Outside,
    /// A line number past the end of the file it names.
    LineOutOfRange,
    /// A commit the source repository does not have.
    UnknownCommit,
    /// A cited source file that changed after the import commit: for a
    /// citation with lines, the lines themselves were edited or deleted.
    Changed,
    /// Cited lines whose text is unchanged but now sits at other lines.
    Moved,
    /// A cited source file that was there at the import commit and has
    /// been deleted (or renamed) since.
    Deleted,
    /// A cited file in the source's working tree but not in its history
    /// (ignored or untracked): it can be read, not verified.
    Untracked,
    /// A cited file the source committed after the import commit: it
    /// can be read, but the note predates it.
    AddedLater,
    /// A quoted code block whose lines are not all in the file it quotes.
    DriftedQuote,
    /// A cited file in the working tree of the repository the workspace
    /// sits in that git ignores (generated output, say): it can be read,
    /// not verified.
    Ignored,
    /// A span with open flags (`teeka flag`): caveats someone raised.
    Flagged,
    /// A span with an open blocker flag: someone found a problem that
    /// needs review now, not in the next sweep.
    Blocker,
    /// A citation of a flagged span, or of a citation that rests on one.
    RestsOnFlagged,
}

impl Problem {
    /// The word `teeka check` prints for it.
    pub fn name(self) -> &'static str {
        match self {
            Problem::Missing => "missing",
            Problem::Absolute => "absolute path",
            Problem::Outside => "outside workspace",
            Problem::LineOutOfRange => "line out of range",
            Problem::UnknownCommit => "unknown commit",
            Problem::Changed => "changed since import",
            Problem::Moved => "moved since import",
            Problem::Deleted => "deleted since import",
            Problem::Untracked => "not in the source's history",
            Problem::AddedLater => "added to the source after import",
            Problem::DriftedQuote => "drifted quote",
            Problem::Ignored => "ignored by git",
            Problem::Flagged => "flagged",
            Problem::Blocker => "blocker",
            Problem::RestsOnFlagged => "rests on a flagged span",
        }
    }

    /// Its name in `teeka check --json`: stable, for programs.
    pub fn key(self) -> &'static str {
        match self {
            Problem::Missing => "missing",
            Problem::Absolute => "absolute",
            Problem::Outside => "outside",
            Problem::LineOutOfRange => "line_out_of_range",
            Problem::UnknownCommit => "unknown_commit",
            Problem::Changed => "changed",
            Problem::Moved => "moved",
            Problem::Deleted => "deleted",
            Problem::Untracked => "untracked",
            Problem::AddedLater => "added_later",
            Problem::DriftedQuote => "drifted_quote",
            Problem::Ignored => "ignored",
            Problem::Flagged => "flagged",
            Problem::Blocker => "blocker",
            Problem::RestsOnFlagged => "rests_on_flagged",
        }
    }

    /// Whether the reference is broken, as opposed to a warning. Unknown
    /// commits warn because a commit can be in the remote and not in this
    /// clone; drifted quotes warn too.
    pub fn breaks(self) -> bool {
        matches!(
            self,
            Problem::Missing
                | Problem::Absolute
                | Problem::Outside
                | Problem::LineOutOfRange
                | Problem::Blocker
        )
    }
}

/// One problem with one reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The note, relative to the workspace.
    pub note: String,
    /// Its line, from 1.
    pub line: usize,
    pub problem: Problem,
    /// The reference as written.
    pub reference: String,
    /// What was found instead, for the reader.
    pub detail: String,
}

/// What `teeka check` found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Problems, by note and line.
    pub findings: Vec<Finding>,
    /// Sources that could not be read (moved, or not a git repository
    /// here): references into them were not checked.
    pub unchecked: Vec<String>,
    /// Flag files that could not be read; their flags were left out.
    pub unreadable_flags: Vec<String>,
}

/// File name endings that make inline code a file citation. A folder is
/// cited with a trailing `/`.
const EXTENSIONS: &[&str] = &[
    "md", "lean", "py", "rs", "json", "yaml", "yml", "toml", "sh", "ts", "js", "tsv", "csv", "txt",
    "ipynb", "tex", "bib",
];

/// A file's text, as far as the checks need it.
struct Text {
    /// Its lines, trimmed, in order.
    lines: Vec<String>,
}

impl Text {
    fn new(text: &str) -> Text {
        Text {
            lines: text.lines().map(|l| l.trim().to_string()).collect(),
        }
    }
}

/// `git cat-file --batch`, kept running: one process for every file read.
struct Blobs {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Blobs {
    fn open(root: &Path) -> Option<Blobs> {
        let mut child = import::git_command(root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = BufReader::new(child.stdout.take()?);
        Some(Blobs {
            child,
            stdin,
            stdout,
        })
    }

    /// The blob `rev:path`; `None` if it is missing, not a blob or not
    /// UTF-8.
    fn read(&mut self, rev: &str, path: &str) -> Option<String> {
        // One request per line: a newline in the path would split it.
        if path.contains('\n') {
            return None;
        }
        writeln!(self.stdin, "{rev}:{path}").ok()?;
        self.stdin.flush().ok()?;
        let mut header = String::new();
        self.stdout.read_line(&mut header).ok()?;
        let mut parts = header.split_whitespace();
        let (_, kind, size) = (parts.next()?, parts.next()?, parts.next());
        let size: usize = size?.parse().ok()?;
        let mut body = vec![0; size + 1];
        self.stdout.read_exact(&mut body).ok()?;
        body.pop();
        (kind == "blob").then(|| String::from_utf8(body).ok())?
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An import's source repository, as at the import commit; or the
/// repository the workspace sits in, as it is now (`live`).
struct Source {
    root: PathBuf,
    commit: String,
    /// The repository the workspace sits in: its files are those at HEAD
    /// and those in the working tree that git does not ignore, and their
    /// text is read from the working tree.
    live: bool,
    /// Files at the import commit.
    files: Files,
    /// Submodule paths at the import commit: citations into them are not
    /// followed.
    submodules: Vec<String>,
    /// Files that differ between the import commit and the source's
    /// working tree, committed or not (a renamed file counts as deleted).
    changed: HashSet<String>,
    /// Every commit the source knows, sorted.
    commits: Vec<String>,
    /// Its remotes, as `host/owner/repo` in lower case: a commit link is
    /// checked only if it points into one of them.
    remotes: Vec<String>,
    /// Every path the source's history has had.
    ever: HashSet<String>,
    /// Symlinks at the import commit: git holds their target's path, not
    /// its text, so their lines and quotes are not checked.
    links: HashSet<String>,
    blobs: Blobs,
    texts: HashMap<String, Option<Rc<Text>>>,
    /// Whether [`Source::changed`] and the latest copies come from the
    /// working tree; else from HEAD.
    has_worktree: bool,
    /// Each followed file's history, see [`Source::history`].
    histories: HashMap<String, Option<Rc<Vec<Snapshot>>>>,
    alignments: Alignments,
}

/// Where cited lines are in the source's latest copy.
enum Follow {
    /// The same lines, with the same text.
    Same,
    /// The same text, now at these lines.
    Moved((usize, usize)),
    /// Edited, or new text added to them; now around these lines.
    Edited((usize, usize)),
    /// The diff walk and the context search disagree, or several copies
    /// fit: a person has to look.
    Unsure,
    /// Gone.
    Deleted,
}

/// Code-point offset where each line starts, then the text's length: line
/// `n` (from 1) is `starts[n - 1]..starts[n]`, with its newline.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut n = 0;
    for c in text.chars() {
        n += 1;
        if c == '\n' {
            starts.push(n);
        }
    }
    if starts[starts.len() - 1] != n {
        starts.push(n);
    }
    starts
}

impl Source {
    fn open(dir: &Path, commit: &str, live: bool) -> Result<Source, String> {
        let tree = import::git(dir, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
        let mut files = Vec::new();
        let mut submodules = Vec::new();
        let mut links = HashSet::new();
        for entry in tree.split_terminator('\0') {
            let (meta, path) = entry
                .split_once('\t')
                .ok_or_else(|| format!("git ls-tree printed {entry:?}"))?;
            if meta.starts_with("160000") {
                submodules.push(path.to_string());
            } else {
                if meta.starts_with("120000") {
                    links.insert(path.to_string());
                }
                files.push(path.to_string());
            }
        }
        if live {
            // Not committed yet, and not ignored: the working tree's.
            // Staged (`--cached`) as well as untracked.
            let others = import::git(
                dir,
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ],
            )?;
            files.extend(others.split_terminator('\0').map(String::from));
            // The index repeats what HEAD has: one entry each, or a bare
            // name would match its own file twice and read as ambiguous.
            files.sort();
            files.dedup();
        }
        // Against the working tree, so an edit not committed yet counts;
        // against HEAD where there is no working tree. The repository the
        // workspace sits in has no earlier copy to compare with: its notes
        // are written against it as it is.
        let worktree = import::git(dir, &["diff", "--name-only", "--no-renames", "-z", commit]);
        let has_worktree = worktree.is_ok();
        let changed = match worktree {
            _ if live => String::new(),
            Ok(names) => names,
            Err(_) => import::git(
                dir,
                &["diff", "--name-only", "--no-renames", "-z", commit, "HEAD"],
            )?,
        }
        .split_terminator('\0')
        .map(String::from)
        .collect();
        // The import commit's own history too: a rewrite can drop it from
        // every branch while its objects stay.
        let mut commits: Vec<String> = import::git(dir, &["rev-list", "--all", commit])?
            .lines()
            .map(String::from)
            .collect();
        // One pass over the history: every path any commit touched.
        let ever = import::git(
            dir,
            &[
                "log",
                "--all",
                "--format=",
                "--name-only",
                "--no-renames",
                "-z",
            ],
        )?
        .split('\0')
        .map(|p| p.trim_start_matches('\n'))
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect();
        commits.sort();
        commits.dedup();
        let remotes = import::git(dir, &["remote", "-v"])?
            .lines()
            .filter_map(|l| l.split_whitespace().nth(1))
            .map(remote_repo)
            .collect();
        let blobs = Blobs::open(dir).ok_or("could not run git cat-file")?;
        Ok(Source {
            root: dir.to_path_buf(),
            commit: commit.to_string(),
            live,
            files: Files::new(files),
            submodules,
            changed,
            commits,
            remotes,
            ever,
            links,
            blobs,
            texts: HashMap::new(),
            histories: HashMap::new(),
            alignments: Alignments::new(),
            has_worktree,
        })
    }

    fn text(&mut self, path: &str) -> Option<Rc<Text>> {
        if let Some(t) = self.texts.get(path) {
            return t.clone();
        }
        // A symlink at the commit holds only a path, not text; in the
        // working tree it may since have become a regular file.
        let link = self.links.contains(path);
        let t = match self.live {
            // What HEAD holds, if the working copy can't be read safely.
            true => self
                .working(path)
                .or_else(|| (!link).then(|| self.blobs.read(&self.commit, path))?),
            false if link => None,
            false => self.blobs.read(&self.commit, path),
        }
        .map(|s| Rc::new(Text::new(&s)));
        self.texts.insert(path.to_string(), t.clone());
        t
    }

    /// `path` as the working tree has it; `None` if it is gone, not a
    /// regular file, reached through a symlink (which could lead out of
    /// the repository) or not UTF-8.
    fn working(&self, path: &str) -> Option<String> {
        if !self.on_disk(path).is_some_and(|m| m.is_file()) {
            return None;
        }
        std::fs::read_to_string(self.root.join(path)).ok()
    }

    /// Whether git ignores `path` in the working tree.
    fn ignored(&self, path: &str) -> bool {
        import::git_command(&self.root)
            .args(["check-ignore", "-q", "--", path])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// What is at `path` in the working tree, if no folder on the way to
    /// it is a symlink; a symlink at `path` itself is returned as one.
    fn on_disk(&self, path: &str) -> Option<std::fs::Metadata> {
        let mut at = self.root.clone();
        let mut parts = Path::new(path).components().peekable();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(part) = part else {
                return None;
            };
            at.push(part);
            let meta = std::fs::symlink_metadata(&at).ok()?;
            if parts.peek().is_none() {
                return Some(meta);
            }
            if !meta.is_dir() {
                return None;
            }
        }
        None
    }

    /// Whether `prefix` (lower-case hex) starts a commit the source knows.
    fn knows(&self, prefix: &str) -> bool {
        let at = self.commits.partition_point(|c| c.as_str() < prefix);
        self.commits.get(at).is_some_and(|c| c.starts_with(prefix))
    }

    /// Where lines `first..=last` of `path` at the import commit are in its
    /// latest copy, carried through every first-parent commit since the
    /// import commit that changed the file (or straight from the import
    /// commit when HEAD does not descend from it). `None` when there is
    /// nothing to follow: the file is gone, a symlink, not a plain file or
    /// not UTF-8, or the lines are blank or past its end.
    fn follow(&mut self, path: &str, first: usize, last: usize) -> Option<Follow> {
        let history = self.history(path)?;
        let old = history[0].text();
        let starts = line_starts(old);
        let first = first.max(1);
        if first > last || last >= starts.len() {
            return None;
        }
        // Blank lines at either end of the range are not anchored: a span
        // can't end on one, so they are put back around the answer.
        let chars: Vec<char> = old.chars().collect();
        let blank = |n: usize| {
            chars[starts[n - 1]..starts[n]]
                .iter()
                .all(|c| c.is_whitespace())
        };
        let (cited_first, cited_last) = (first, last);
        let (mut first, mut last) = (first, last);
        while first <= last && blank(first) {
            first += 1;
        }
        while last >= first && blank(last) {
            last -= 1;
        }
        if first > last {
            return None;
        }
        let start = starts[first - 1];
        let end = starts[last] - usize::from(chars[starts[last] - 1] == '\n');
        let opts = anchor::Options::default();
        let a = anchor::anchor(&history[0], start..end, &opts).ok()?;
        let refs: Vec<&Snapshot> = history.iter().collect();
        let r = reanchor_history(&a, &refs, &opts, &mut self.alignments);
        let latest = history[history.len() - 1].text();
        let new = line_starts(latest);
        let at = |span: &std::ops::Range<usize>| {
            let line = |c: usize| new.partition_point(|&s| s <= c);
            (
                line(span.start).saturating_sub(first - cited_first).max(1),
                line(span.end.max(span.start + 1) - 1) + (cited_last - last),
            )
        };
        let now: Vec<char> = latest.chars().collect();
        let blank_now = |n: usize| {
            n >= 1 && n < new.len() && now[new[n - 1]..new[n]].iter().all(|c| c.is_whitespace())
        };
        // Whole lines still: text added on the same line, even after a
        // space, is an edit of the cited line; so is text on a blank line
        // the range began or ended with.
        let whole = |span: &std::ops::Range<usize>| {
            let line = |c: usize| new.partition_point(|&s| s <= c);
            let (s, e) = (line(span.start), line(span.end.max(span.start + 1) - 1));
            new.binary_search(&span.start).is_ok()
                && now.get(span.end).is_none_or(|&c| c == '\n' || c == '\r')
                && (s.saturating_sub(first - cited_first)..s).all(&blank_now)
                && s > first - cited_first
                && (e + 1..=e + (cited_last - last)).all(&blank_now)
        };
        Some(match (r.status, r.span) {
            (Status::Unchanged | Status::Moved, Some(span)) if !whole(&span) => {
                Follow::Edited(at(&span))
            }
            (Status::Unchanged | Status::Moved, Some(span))
                if at(&span) == (cited_first, cited_last) =>
            {
                Follow::Same
            }
            (Status::Unchanged | Status::Moved, Some(span)) => Follow::Moved(at(&span)),
            (Status::Changed, Some(span)) => Follow::Edited(at(&span)),
            (Status::Ambiguous, _) => Follow::Unsure,
            _ => Follow::Deleted,
        })
    }

    /// The file's latest copy: in the working tree, with edits not
    /// committed yet, or at HEAD where there is no working tree or a sparse
    /// checkout leaves it out. `None` when it is gone, not a plain file,
    /// or not UTF-8.
    fn latest(&mut self, path: &str) -> Option<String> {
        if !self.has_worktree || self.skipped(path) {
            return self.blobs.read("HEAD", path);
        }
        let file = self.root.join(path);
        if !std::fs::symlink_metadata(&file).ok()?.is_file() {
            return None;
        }
        std::fs::read_to_string(file).ok()
    }

    /// Whether a sparse checkout keeps `path` out of the working tree.
    fn skipped(&self, path: &str) -> bool {
        import::git(
            &self.root,
            &["--literal-pathspecs", "ls-files", "-v", "--", path],
        )
        .is_ok_and(|out| out.starts_with("S "))
    }

    /// Whether a file of the import commit is gone from the latest tree.
    /// A parent folder replaced by a file counts as gone.
    fn deleted(&self, path: &str) -> bool {
        let at_head =
            || import::git(&self.root, &["cat-file", "-e", &format!("HEAD:{path}")]).is_ok();
        if !self.has_worktree {
            return !at_head();
        }
        match std::fs::symlink_metadata(self.root.join(path)) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                !(self.skipped(path) && at_head())
            }
            _ => false,
        }
    }

    /// The file at the import commit, then after each first-parent commit
    /// since it, up to HEAD, that changed the file, ending with its latest
    /// copy. Kept per path. Snapshot ids name the path as well as the
    /// commit: one cache serves every file of the source.
    fn history(&mut self, path: &str) -> Option<Rc<Vec<Snapshot>>> {
        if let Some(h) = self.histories.get(path) {
            return h.clone();
        }
        let h = self.read_history(path).map(Rc::new);
        self.histories.insert(path.to_string(), h.clone());
        h
    }

    fn read_history(&mut self, path: &str) -> Option<Vec<Snapshot>> {
        if self.links.contains(path) {
            return None;
        }
        let first = self.blobs.read(&self.commit, path)?;
        let latest = self.latest(path)?;
        let range = format!("{}..HEAD", self.commit);
        let descends = import::git_command(&self.root)
            .args(["merge-base", "--is-ancestor", &self.commit, "HEAD"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let log = if descends {
            import::git(
                &self.root,
                &[
                    // A path is a path, never pathspec magic or a glob.
                    "--literal-pathspecs",
                    "log",
                    "--first-parent",
                    // Only commits that descend from the import commit: when
                    // it came in through a merge's second parent, the
                    // mainline before that merge never held its text.
                    "--ancestry-path",
                    "--reverse",
                    "--no-renames",
                    // Each commit's file mode after it, to read plain files
                    // only.
                    "--raw",
                    "--format=commit %H",
                    &range,
                    "--",
                    path,
                ],
            )
            .ok()?
        } else {
            String::new()
        };
        let id = |rev: &str| format!("{rev}:{path}");
        let mut out = vec![Snapshot::with_id(id(&self.commit), first)];
        for c in plain_file_commits(&log) {
            // A commit that deleted the file, or made it a symlink or a
            // submodule, is skipped: the next one with a plain file is
            // compared with the last one that had it.
            if let Some(text) = self.blobs.read(c, path) {
                if text != out[out.len() - 1].text() {
                    out.push(Snapshot::with_id(id(c), text));
                }
            }
        }
        if latest != out[out.len() - 1].text() {
            out.push(Snapshot::with_id(id("latest"), latest));
        }
        Some(out)
    }

    fn in_submodule(&self, path: &str) -> bool {
        self.submodules
            .iter()
            .any(|m| path == m || path.starts_with(&format!("{m}/")))
    }
}

/// The commits in `git log --raw --format="commit %H"` output after which
/// the file is a plain file (mode 100644 or 100755).
fn plain_file_commits(log: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut commit = None;
    for line in log.lines() {
        if let Some(c) = line.strip_prefix("commit ") {
            commit = Some(c);
        } else if let Some(raw) = line.strip_prefix(':') {
            let mode = raw.split(' ').nth(1).unwrap_or("");
            if let (Some(c), true) = (commit.take(), mode.starts_with("100")) {
                out.push(c);
            }
        }
    }
    out
}

/// An imported folder: the notes it copied, and its source, if it can be
/// read here.
struct Import {
    into: String,
    /// Copied notes, relative to the workspace (in Unicode NFC, as teeka
    /// names them), to their paths in the source (as git spells them). A
    /// note added later (by propose) is the workspace's, not the import's.
    copies: HashMap<String, String>,
    source: Option<Source>,
}

impl Import {
    fn holds(&self, note: &str) -> bool {
        self.copies.contains_key(note)
    }

    fn source_note(&self) -> String {
        format!("{}/SOURCE.md", self.into)
    }
}

/// Where a citation leads.
enum Target {
    /// A workspace file (or folder).
    Workspace(String),
    /// A file (or folder) in the note's source, at the import commit.
    Source(String),
    /// In the source's working tree and never in its history.
    Untracked(String),
    /// In the source's working tree and committed after the import.
    Later(String),
    /// In the working tree of the repository the workspace sits in, and
    /// ignored by git.
    Ignored(String),
    /// A bare file name that more than one file has: found, but which one
    /// is not known, so its lines are not checked.
    Ambiguous,
    /// Inside a submodule of the source: not followed.
    Submodule,
    /// Not found, in a source that cannot be read here: not checked.
    Unchecked,
    /// Not at the import commit, but a path in the source's history ends
    /// that way: deleted or moved before the import.
    Gone,
    Missing,
    Outside,
}

/// The commit an approved `SOURCE.md` records ("at commit `<hash>`"),
/// and the plan applied ("plan `i3`"), if it says.
fn recorded(source_note: &str) -> Option<(String, Option<String>)> {
    let (_, rest) = source_note.split_once(" at commit `")?;
    let (commit, rest) = rest.split_once('`')?;
    let plan = rest
        .lines()
        .next()
        .and_then(|l| l.split_once(", plan `"))
        .and_then(|(_, p)| p.split_once('`'))
        .map(|(p, _)| p.to_string());
    Some((commit.to_string(), plan))
}

/// The files `teeka check` reads as notes.
const NOTE_EXTENSIONS: [&str; 3] = [".md", ".markdown", ".mdx"];

/// `teeka check`: every citation in every approved Markdown note.
pub fn check(workspace: &Path) -> Result<Report, Error> {
    // Typed, so a store from a newer teeka is refused (4), not failed.
    let store = Store::open(workspace)?;
    let tracked = store.tracked().map_err(|e| e.to_string())?;
    let ws = Files::new(tracked.iter().cloned());
    let render = |path: &str| -> Result<String, String> {
        Ok(store
            .render(path, Channel::Main)
            .map_err(|e| format!("{path}: {e}"))?
            .text())
    };
    // An import counts once its SOURCE.md is approved; the plan behind it
    // is the one SOURCE.md names, at the commit it records.
    let mut plans = Vec::new();
    let mut broken = Vec::new();
    for (id, plan) in import::plans(workspace)? {
        match plan {
            Ok(plan) => plans.push(plan),
            Err(e) => broken.push((id.to_string(), e)),
        }
    }
    // A plan that cannot be read matters only if an import rests on it:
    // one its SOURCE.md names, or any, for a SOURCE.md that names none. A
    // plan an import rests on that is gone stops the check too, rather
    // than read its notes as the workspace's.
    // A SOURCE.md that an approved import copied from its source is a
    // note, not a record. Records are read shallowest first, so the import
    // that copied a nested one is known before it is reached.
    let mut sources: Vec<&String> = tracked
        .iter()
        .filter(|p| *p == "SOURCE.md" || p.ends_with("/SOURCE.md"))
        .collect();
    sources.sort_by_key(|p| p.matches('/').count());
    let mut copied: HashSet<String> = HashSet::new();
    for note in sources {
        if copied.contains(note) {
            continue;
        }
        let Some((commit, applied)) = recorded(&render(note)?) else {
            continue;
        };
        if let Some((_, e)) = broken
            .iter()
            .find(|(id, _)| applied.as_ref().is_none_or(|a| a == id))
        {
            return Err(format!("{note} rests on a plan that cannot be read: {e}").into());
        }
        let into = note
            .strip_suffix("SOURCE.md")
            .unwrap_or("")
            .trim_end_matches('/');
        let Some(plan) = plans.iter().rev().find(|p| {
            p.into.to_string_lossy().trim_end_matches('/') == into
                && p.source.commit.as_deref() == Some(commit.as_str())
                && applied.as_ref().is_none_or(|id| p.id.to_string() == *id)
        }) else {
            let which = applied.map_or_else(|| "its plan".to_string(), |id| format!("plan {id}"));
            return Err(format!("{note} names {which}, which is not in .teeka/imports").into());
        };
        copied.extend(
            plan.rows
                .iter()
                .filter(|r| r.action == Action::Copy)
                .map(|r| {
                    let rel = r.path.to_string_lossy();
                    teeka_store::canonical(&if into.is_empty() {
                        rel.to_string()
                    } else {
                        format!("{into}/{rel}")
                    })
                }),
        );
    }
    let mut imports: Vec<Import> = Vec::new();
    let mut unchecked = Vec::new();
    for plan in plans.iter().rev() {
        let into = plan
            .into
            .to_string_lossy()
            .trim_end_matches('/')
            .to_string();
        if imports.iter().any(|i| i.into == into) {
            continue;
        }
        let note = format!("{into}/SOURCE.md");
        if !ws.files.contains(&note) {
            continue;
        }
        let Some((commit, applied)) = recorded(&render(&note)?) else {
            continue;
        };
        // The plan SOURCE.md names; without one, the latest for this
        // folder at that commit.
        let Some(plan) = plans.iter().rev().find(|p| {
            p.into == plan.into
                && p.source.commit.as_deref() == Some(commit.as_str())
                && applied.as_ref().is_none_or(|id| p.id.to_string() == *id)
        }) else {
            continue;
        };
        let source = match Source::open(&plan.source.root, &commit, false) {
            Ok(s) => Some(s),
            Err(_) => {
                unchecked.push(plan.source.root.display().to_string());
                None
            }
        };
        let copies = plan
            .rows
            .iter()
            .filter(|r| r.action == Action::Copy)
            .map(|r| {
                let rel = r.path.to_string_lossy().to_string();
                (teeka_store::canonical(&format!("{into}/{rel}")), rel)
            })
            .collect();
        imports.push(Import {
            into,
            copies,
            source,
        });
    }
    // The deepest folder first: a note copied by two imports (a later
    // one into a subfolder) belongs to the nearest.
    imports.sort_by_key(|i| std::cmp::Reverse(i.into.len()));
    // Every other note rests on the repository the workspace sits in, if
    // there is one: last, so an import's notes stay the import's.
    let notes: Vec<&String> = tracked
        .iter()
        .filter(|p| NOTE_EXTENSIONS.iter().any(|e| p.ends_with(e)))
        .collect();
    if let Some((root, prefix)) = enclosing(workspace) {
        let copies = notes
            .iter()
            .filter(|n| !imports.iter().any(|i| i.holds(n)))
            .map(|n| {
                (
                    (*n).clone(),
                    join(&prefix, n).unwrap_or_else(|| (*n).clone()),
                )
            })
            .collect();
        let source = match Source::open(&root, "HEAD", true) {
            Ok(s) => Some(s),
            Err(_) => {
                unchecked.push(root.display().to_string());
                None
            }
        };
        imports.push(Import {
            into: String::new(),
            copies,
            source,
        });
    }
    let mut checker = Checker {
        store: &store,
        ws,
        texts: HashMap::new(),
        edges: Vec::new(),
    };
    let mut findings = Vec::new();
    for note in notes {
        if imports.iter().any(|i| *note == i.source_note()) {
            continue;
        }
        let text = render(note)?;
        let import = imports.iter_mut().find(|i| i.holds(note));
        findings.extend(checker.note(note, &text, import));
    }
    let flags = crate::flag::listed(&store).map_err(|e| e.to_string())?;
    findings.extend(flagged(&flags.listed, &checker.edges));
    findings.sort_by(|a, b| (&a.note, a.line).cmp(&(&b.note, b.line)));
    unchecked.sort();
    unchecked.dedup();
    Ok(Report {
        findings,
        unchecked,
        unreadable_flags: flags.unreadable,
    })
}

/// The git repository `workspace` sits in, with a commit at HEAD, and the
/// workspace's place in it (`""` at its top); `None` if there is none.
fn enclosing(workspace: &Path) -> Option<(PathBuf, String)> {
    let top = import::git(workspace, &["rev-parse", "--show-toplevel"]).ok()?;
    import::git(workspace, &["rev-parse", "--verify", "-q", "HEAD"]).ok()?;
    let top = std::fs::canonicalize(top.trim()).ok()?;
    let here = std::fs::canonicalize(workspace).ok()?;
    let prefix = here.strip_prefix(&top).ok()?;
    let prefix = prefix
        .components()
        .map(|c| c.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?
        .join("/");
    Some((top, prefix))
}

/// A set of file paths, with their folders and base names.
struct Files {
    files: HashSet<String>,
    dirs: HashSet<String>,
    /// Base name to the paths that have it, sorted.
    names: HashMap<String, Vec<String>>,
    /// Base name to the folders that have it, sorted.
    dir_names: HashMap<String, Vec<String>>,
    /// Lower-case base names without a note extension, for wikilinks,
    /// to the paths that have them, sorted.
    wiki: HashMap<String, Vec<String>>,
}

impl Files {
    fn new(paths: impl IntoIterator<Item = String>) -> Files {
        let mut f = Files {
            files: HashSet::new(),
            dirs: HashSet::new(),
            names: HashMap::new(),
            dir_names: HashMap::new(),
            wiki: HashMap::new(),
        };
        for p in paths {
            let mut d = p.as_str();
            while let Some((parent, _)) = d.rsplit_once('/') {
                if f.dirs.insert(parent.to_string()) {
                    let dirs = f.dir_names.entry(base(parent).to_string());
                    dirs.or_default().push(parent.to_string());
                }
                d = parent;
            }
            let name = base(&p);
            f.wiki.entry(wiki_name(name)).or_default().push(p.clone());
            f.names.entry(name.to_string()).or_default().push(p.clone());
            f.files.insert(p);
        }
        for paths in f
            .names
            .values_mut()
            .chain(f.dir_names.values_mut())
            .chain(f.wiki.values_mut())
        {
            paths.sort();
        }
        f
    }

    /// A file or folder; `""` is the root.
    fn has(&self, p: &str) -> bool {
        p.is_empty() || self.files.contains(p) || self.dirs.contains(p)
    }

    /// The files and folders that end in `path` (a bare name, or a
    /// partial path such as `shapes/circle.py`), sorted.
    fn ending(&self, path: &str) -> Vec<&String> {
        let tail = format!("/{path}");
        let name = base(path);
        [&self.names, &self.dir_names]
            .into_iter()
            .filter_map(|m| m.get(name))
            .flatten()
            .filter(|f| *f == path || f.ends_with(&tail))
            .collect()
    }
}

fn base(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// A wikilink's name as matched: its base name, lower case, without `.md`.
fn wiki_name(name: &str) -> String {
    let name = teeka_store::canonical(base(name.trim().trim_end_matches('\\'))).to_lowercase();
    NOTE_EXTENSIONS
        .iter()
        .find_map(|e| name.strip_suffix(e))
        .unwrap_or(&name)
        .to_string()
}

/// `rel` joined onto the folder `dir`, with `.` and `..` resolved; `None`
/// if it climbs above the top.
fn join(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A Markdown link or image.
    Link,
    /// Inline code that is a path, or the file a block quotes: a bare
    /// name or partial path may end a longer one.
    Code,
    /// A path-shaped word in prose: a guess, so a bare name that no file
    /// has is not reported.
    Prose,
}

/// A cited path, as it is to be resolved.
struct Cite {
    /// The path, decoded, without lines or fragment.
    path: String,
    /// The first and last line it names.
    lines: Option<(usize, usize)>,
    /// Whether it is from the root (`/docs/a.md` in a link).
    rooted: bool,
}

struct Checker<'a> {
    store: &'a Store,
    ws: Files,
    texts: HashMap<String, Option<Rc<Text>>>,
    /// Citations of workspace files, for flags to travel along.
    edges: Vec<Edge>,
}

/// One citation of a workspace file.
struct Edge {
    note: String,
    line: usize,
    /// Its last line in `note`: past `line` for a quoting block, whose
    /// every line rests on what it quotes.
    last: usize,
    reference: String,
    target: String,
    /// The lines it cites; `None` for the whole file.
    lines: Option<RangeInclusive<usize>>,
}

impl Checker<'_> {
    fn ws_text(&mut self, path: &str) -> Option<Rc<Text>> {
        if let Some(t) = self.texts.get(path) {
            return t.clone();
        }
        let t = self
            .store
            .render(path, Channel::Main)
            .ok()
            .map(|r| Rc::new(Text::new(&r.text())));
        self.texts.insert(path.to_string(), t.clone());
        t
    }

    fn text(&mut self, target: &Target, import: &mut Option<&mut Import>) -> Option<Rc<Text>> {
        match target {
            Target::Workspace(p) if self.ws.files.contains(p) => self.ws_text(p),
            Target::Source(p) => import.as_deref_mut()?.source.as_mut()?.text(p),
            _ => None,
        }
    }

    fn resolve(&self, note: &str, cite: &Cite, kind: Kind, import: Option<&Import>) -> Target {
        let source = import.and_then(|i| i.source.as_ref());
        let here = if cite.rooted {
            join("", &cite.path)
        } else {
            join(parent(note), &cite.path)
        };
        // Above the workspace's top is outside it, unless the note's source
        // has it: a workspace in a subfolder of its repository citing
        // `../src/a.py`.
        let outside = here.is_none();
        if outside && source.is_none() {
            return Target::Outside;
        }
        // The workspace names files in Unicode NFC; the source keeps git's
        // spelling, so only workspace lookups are normalised.
        if let Some(here) = here.map(|h| teeka_store::canonical(&h)) {
            if self.ws.has(&here) {
                return Target::Workspace(here);
            }
        }
        if let (Some(i), Some(s)) = (import, source) {
            let rel = i.copies.get(note).map_or("", String::as_str);
            let tries = if cite.rooted {
                vec![join("", &cite.path)]
            } else {
                vec![join(parent(rel), &cite.path), join("", &cite.path)]
            };
            let tries: Vec<String> = tries.into_iter().flatten().collect();
            for cand in &tries {
                if s.in_submodule(cand) {
                    return Target::Submodule;
                }
                if s.files.has(cand) {
                    return Target::Source(cand.clone());
                }
            }
            if kind != Kind::Link {
                match s.files.ending(&cite.path)[..] {
                    [one] => return Target::Source(one.clone()),
                    [] => {}
                    _ => return Target::Ambiguous,
                }
            }
            for cand in &tries {
                if cand.is_empty() {
                    continue;
                }
                if s.live {
                    // On disk but not listed: ignored, or a folder git
                    // can't list (an empty one), which is not found.
                    if s.on_disk(cand).is_some() && s.ignored(cand) {
                        return Target::Ignored(cand.clone());
                    }
                    continue;
                }
                if s.root.join(cand).exists() {
                    return if s.ever.contains(cand) {
                        Target::Later(cand.clone())
                    } else {
                        Target::Untracked(cand.clone())
                    };
                }
            }
        }
        if outside {
            return Target::Outside;
        }
        let tail = format!("/{}", cite.path);
        let gone =
            source.is_some_and(|s| s.ever.iter().any(|p| *p == cite.path || p.ends_with(&tail)));
        if kind != Kind::Link {
            match self.ws.ending(&teeka_store::canonical(&cite.path))[..] {
                [one] => return Target::Workspace(one.clone()),
                [] if kind == Kind::Prose && !cite.path.contains('/') && !gone => {
                    return Target::Unchecked;
                }
                [] => {}
                _ => return Target::Ambiguous,
            }
        }
        if import.is_some() && source.is_none() {
            return Target::Unchecked;
        }
        if gone {
            return Target::Gone;
        }
        Target::Missing
    }

    fn note(&mut self, note: &str, text: &str, mut import: Option<&mut Import>) -> Vec<Finding> {
        let starts: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let line_of = |at: usize| starts.partition_point(|&s| s <= at);
        let mut out = Vec::new();
        // The open quoting block: its line, the file it quotes, its text.
        let mut block: Option<(usize, String, String)> = None;
        let mut in_link = 0usize;
        let mut in_meta = false;
        let mut in_code = false;
        let options = Options::ENABLE_WIKILINKS
            | Options::ENABLE_TABLES
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        // Merged, so a path split by an escape (`a\\_b.md`) reads whole.
        let events = TextMergeWithOffset::new(Parser::new_ext(text, options).into_offset_iter());
        for (event, range) in events {
            let n = line_of(range.start);
            let finding = |problem, reference: &str, detail: String| Finding {
                note: note.to_string(),
                line: n,
                problem,
                reference: reference.to_string(),
                detail,
            };
            match event {
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    ..
                })
                | Event::Start(Tag::Image {
                    link_type,
                    dest_url,
                    ..
                }) => {
                    in_link += 1;
                    match link_type {
                        LinkType::Email => {}
                        LinkType::WikiLink { .. } => {
                            let name = wiki_name(dest_url.split('#').next().unwrap_or(""));
                            let src_has = import
                                .as_deref()
                                .and_then(|i| i.source.as_ref())
                                .is_some_and(|s| s.files.wiki.contains_key(&name));
                            let unreadable = import.as_deref().is_some_and(|i| i.source.is_none());
                            // Note names cannot hold `[`, `]` or `^`: such a
                            // "wikilink" is text, like `[[1, 2], [3, 4]]`.
                            let text = dest_url.contains(['[', ']', '^']);
                            let notes = (!name.is_empty() && !text)
                                .then(|| self.ws.wiki.get(&name))
                                .flatten();
                            // A wikilink names a whole note (a heading or
                            // block in it is not a line range), and every
                            // note by that name, as it cannot say which.
                            for p in notes.into_iter().flatten() {
                                self.edges.push(Edge {
                                    note: note.to_string(),
                                    line: n,
                                    last: n,
                                    reference: dest_url.trim_end_matches('\\').to_string(),
                                    target: p.clone(),
                                    lines: None,
                                });
                            }
                            if !name.is_empty()
                                && !text
                                && notes.is_none()
                                && !src_has
                                && !unreadable
                            {
                                out.push(finding(
                                    Problem::Missing,
                                    dest_url.trim_end_matches('\\'),
                                    "no note by that name".into(),
                                ));
                            }
                        }
                        _ => {
                            let source = import.as_deref().and_then(|i| i.source.as_ref());
                            if let Some((repo, sha)) = commit_link(&dest_url) {
                                if source
                                    .is_some_and(|s| s.remotes.contains(&repo) && !s.knows(&sha))
                                {
                                    out.push(finding(
                                        Problem::UnknownCommit,
                                        &dest_url,
                                        "not in the source's history".into(),
                                    ));
                                }
                            } else if link_type == LinkType::Autolink {
                                // `<https://...>`: a URL, not a path.
                            } else if let Some(cite) = link_cite(&dest_url) {
                                out.extend(self.cite(
                                    note,
                                    &dest_url,
                                    cite,
                                    Kind::Link,
                                    &mut import,
                                    n,
                                    None,
                                ));
                            } else if is_absolute(&dest_url) {
                                out.push(finding(
                                    Problem::Absolute,
                                    &dest_url,
                                    "names one machine's files".into(),
                                ));
                            }
                        }
                    }
                }
                Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => {
                    in_link = in_link.saturating_sub(1);
                }
                Event::Code(code) if in_link == 0 => {
                    let code = code.trim();
                    if is_absolute(code) && code_cite(code).is_some() {
                        out.push(finding(
                            Problem::Absolute,
                            code,
                            "names one machine's files".into(),
                        ));
                    } else if let Some(cite) = code_cite(code) {
                        out.extend(self.cite(note, code, cite, Kind::Code, &mut import, n, None));
                    }
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    in_code = true;
                    // Only a fenced block can say what it quotes.
                    block = match kind {
                        CodeBlockKind::Fenced(info) => {
                            quote_of(&info).map(|q| (n, q.to_string(), String::new()))
                        }
                        CodeBlockKind::Indented => None,
                    };
                }
                Event::Start(Tag::MetadataBlock(_)) => in_meta = true,
                Event::End(TagEnd::MetadataBlock(_)) => in_meta = false,
                Event::Text(t) => {
                    if let Some((_, _, body)) = block.as_mut() {
                        body.push_str(&t);
                    } else if in_link == 0 && !in_meta && !in_code {
                        // Paths only: a hash in prose is not a commit.
                        for word in prose_words(&t) {
                            let Some(cite) = prose_cite(word) else {
                                continue;
                            };
                            if is_absolute(word) {
                                out.push(finding(
                                    Problem::Absolute,
                                    word,
                                    "names one machine's files".into(),
                                ));
                            } else {
                                out.extend(self.cite(
                                    note,
                                    word,
                                    cite,
                                    Kind::Prose,
                                    &mut import,
                                    n,
                                    None,
                                ));
                            }
                        }
                    }
                }
                Event::End(TagEnd::CodeBlock) => {
                    in_code = false;
                    if let Some((start, quotes, body)) = block.take() {
                        let end = line_of(range.end.saturating_sub(1));
                        let (path, lines) = split_range(&quotes);
                        let found = |problem, detail: &str| Finding {
                            note: note.to_string(),
                            line: start,
                            problem,
                            reference: quotes.clone(),
                            detail: detail.into(),
                        };
                        if is_absolute(path) {
                            out.push(found(Problem::Absolute, "names one machine's files"));
                        } else if path.trim_end_matches('/').is_empty() {
                            out.push(found(Problem::Missing, "a quote names no file"));
                        } else {
                            // A folder, with or without its `/`, is reported
                            // once it is found.
                            let cite = Cite {
                                path: path.trim_end_matches('/').to_string(),
                                lines,
                                rooted: false,
                            };
                            let edges = self.edges.len();
                            out.extend(self.cite(
                                note,
                                &quotes,
                                cite,
                                Kind::Code,
                                &mut import,
                                start,
                                Some((&body, lines)),
                            ));
                            for e in &mut self.edges[edges..] {
                                e.last = end;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Checks one cited path, and the block that quotes it, if any.
    #[allow(clippy::too_many_arguments)]
    fn cite(
        &mut self,
        note: &str,
        shown: &str,
        cite: Cite,
        kind: Kind,
        import: &mut Option<&mut Import>,
        n: usize,
        quoted: Option<(&str, Option<(usize, usize)>)>,
    ) -> Option<Finding> {
        let finding = |problem, detail: String| Finding {
            note: note.to_string(),
            line: n,
            problem,
            reference: shown.to_string(),
            detail,
        };
        let target = self.resolve(note, &cite, kind, import.as_deref());
        let (path, file) = match &target {
            Target::Missing if cite.rooted => {
                return Some(finding(
                    Problem::Absolute,
                    "not found from the root either".into(),
                ));
            }
            Target::Missing => return Some(finding(Problem::Missing, String::new())),
            Target::Gone => {
                return Some(finding(
                    Problem::Missing,
                    "in the source's history, not at the import commit".into(),
                ));
            }
            Target::Outside => return Some(finding(Problem::Outside, String::new())),
            Target::Untracked(p) => {
                return Some(finding(
                    Problem::Untracked,
                    format!("{p} is in the source's working tree only"),
                ));
            }
            Target::Later(p) => {
                return Some(finding(
                    Problem::AddedLater,
                    format!("{p} was committed after the import commit"),
                ));
            }
            Target::Ignored(p) => {
                return Some(finding(
                    Problem::Ignored,
                    format!("{p} is ignored by git: it can be read, not verified"),
                ));
            }
            Target::Ambiguous | Target::Submodule | Target::Unchecked => return None,
            // Whether it is a file, not a folder: a quote needs one.
            Target::Workspace(p) => (p.clone(), self.ws.files.contains(p)),
            Target::Source(p) => (
                p.clone(),
                import
                    .as_deref()
                    .and_then(|i| i.source.as_ref())
                    .is_some_and(|s| s.files.files.contains(p)),
            ),
        };
        if let Target::Workspace(p) = &target {
            self.edges.push(Edge {
                note: note.to_string(),
                line: n,
                last: n,
                reference: shown.to_string(),
                target: p.clone(),
                lines: cite.lines.filter(|&(a, _)| a > 0).map(|(a, b)| a..=b),
            });
        }
        // `:0` names the whole file.
        if let Some((_, line)) = cite.lines.filter(|&(_, l)| l > 0) {
            if let Some(text) = self.text(&target, import) {
                if line > text.lines.len() {
                    return Some(finding(
                        Problem::LineOutOfRange,
                        format!("{path} has {} lines", text.lines.len()),
                    ));
                }
            }
        }
        if let Some((body, lines)) = quoted {
            if !file {
                return Some(finding(
                    Problem::Missing,
                    "a quote names a file, not a folder".into(),
                ));
            }
            if let Some(found) = self.quote(note, n, &target, body, lines, import) {
                return Some(found);
            }
        }
        if let (
            Target::Source(p),
            Some(Import {
                source: Some(s), ..
            }),
        ) = (&target, import.as_deref_mut())
        {
            if s.changed.contains(p) && s.deleted(p) {
                return Some(finding(
                    Problem::Deleted,
                    format!("{p} was in the source at the import commit, and is gone now"),
                ));
            }
            if s.changed.contains(p) {
                let lines = cite.lines.filter(|&(_, l)| l > 0);
                let span = |(a, b): (usize, usize)| {
                    if a == b {
                        format!("line {a}")
                    } else {
                        format!("lines {a}-{b}")
                    }
                };
                return match lines.and_then(|(a, b)| s.follow(p, a, b).map(|f| (a, b, f))) {
                    Some((_, _, Follow::Same)) => None,
                    Some((a, b, Follow::Moved(now))) => Some(finding(
                        Problem::Moved,
                        format!("{} of {p}: now {}", span((a, b)), span(now)),
                    )),
                    Some((a, b, Follow::Edited(now))) => Some(finding(
                        Problem::Changed,
                        format!("{} of {p}: edited (now {})", span((a, b)), span(now)),
                    )),
                    Some((a, b, Follow::Unsure)) => Some(finding(
                        Problem::Changed,
                        format!("{} of {p}: cannot tell where they are now", span((a, b))),
                    )),
                    Some((a, b, Follow::Deleted)) => Some(finding(
                        Problem::Changed,
                        format!("{} of {p}: deleted", span((a, b))),
                    )),
                    None => Some(finding(
                        Problem::Changed,
                        format!("{p} differs from the import commit"),
                    )),
                };
            }
        }
        None
    }

    /// A fenced block quoting `target` (only `lines`, first to last, if
    /// given) with a line the file does not have there.
    fn quote(
        &mut self,
        note: &str,
        start: usize,
        target: &Target,
        body: &str,
        lines: Option<(usize, usize)>,
        import: &mut Option<&mut Import>,
    ) -> Option<Finding> {
        // Elisions ("...", "…") stand for lines left out.
        let code: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains("...") && !l.contains('…'))
            .collect();
        if code.is_empty() {
            return None;
        }
        let (Target::Workspace(path) | Target::Source(path)) = target else {
            return None;
        };
        let text = self.text(target, import)?;
        // `:0` names the whole file; a range past its end was reported.
        let quoted: HashSet<&str> = match lines {
            Some((first, last)) if first > 0 => text
                .lines
                .iter()
                .skip(first - 1)
                .take(last + 1 - first)
                .map(String::as_str)
                .collect(),
            _ => text.lines.iter().map(String::as_str).collect(),
        };
        let hit = code.iter().filter(|l| quoted.contains(**l)).count();
        (hit < code.len()).then(|| Finding {
            note: note.to_string(),
            line: start,
            problem: Problem::DriftedQuote,
            reference: path.clone(),
            detail: format!("{hit} of {} lines found in {path}", code.len()),
        })
    }
}

/// The file a fenced block's info string says it quotes, as written:
/// ` ```lean quote=src/A.lean:10-20 ` (or `rust,quote=a.rs`). It may be
/// empty, which is reported. A URL is not read.
fn quote_of(info: &str) -> Option<&str> {
    info.split(|c: char| c.is_whitespace() || c == ',')
        .find_map(|w| w.strip_prefix("quote="))
        .filter(|p| !p.contains("://"))
}

/// A path that names one machine's files.
fn is_absolute(p: &str) -> bool {
    // `//host/path` is a URL without its scheme, not a path.
    p.starts_with("file:") || p.starts_with("~/") || (p.starts_with('/') && !p.starts_with("//"))
}

/// A link's target as a citation: decoded, without `?query` or
/// `#fragment`, with its lines from `#L12` or `#L12-L14`. `None` for a
/// URL (any scheme, or none after `//`), an anchor in the same note, or a
/// `file:` or `~/` path.
fn link_cite(dest: &str) -> Option<Cite> {
    if dest.is_empty()
        || dest.contains("://")
        || dest.starts_with("//")
        || dest.starts_with('#')
        || dest.starts_with("~/")
        || has_scheme(dest)
    {
        return None;
    }
    let (rest, fragment) = match dest.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (dest, None),
    };
    let path = rest.split('?').next().unwrap_or(rest);
    let path = percent_decode(path);
    if path.is_empty() {
        return None;
    }
    let lines = fragment.and_then(|f| f.strip_prefix('L')).and_then(|f| {
        let (a, b) = f.split_once("-L").unwrap_or((f, f));
        Some((a.parse().ok()?, b.parse().ok()?)).map(|(a, b): (usize, usize)| (a.min(b), a.max(b)))
    });
    let rooted = path.starts_with('/');
    Some(Cite {
        path: path.trim_start_matches('/').to_string(),
        lines,
        rooted,
    })
}

/// Whether `dest` starts with a URI scheme (`tel:`, `data:`, `doi:`...):
/// a letter, then letters, digits, `+`, `-` or `.`, then a colon.
fn has_scheme(dest: &str) -> bool {
    let Some((scheme, _)) = dest.split_once(':') else {
        return false;
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |j: usize| bytes.get(j).and_then(|b| (*b as char).to_digit(16));
        if bytes[i] == b'%' {
            if let (Some(hi), Some(lo)) = (hex(i + 1), hex(i + 2)) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Inline code that is wholly a path, with `:12`, `:12-14`, `:12:5` or
/// `#L12`: a file with one of [`EXTENSIONS`], or a folder ending in `/`.
fn code_cite(code: &str) -> Option<Cite> {
    if code.contains("://") || code.chars().any(char::is_whitespace) {
        return None;
    }
    let (path, lines) = split_range(code);
    let bare = path.trim_start_matches("~/").trim_start_matches('/');
    if bare.is_empty()
        || !bare
            .chars()
            .all(|c| c.is_alphanumeric() || "._-/@+".contains(c))
    {
        return None;
    }
    let file = bare
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| EXTENSIONS.contains(&ext) && !base(stem).is_empty());
    if !file && !bare.ends_with('/') {
        return None;
    }
    Some(Cite {
        path: path.trim_end_matches('/').to_string(),
        lines,
        rooted: false,
    })
}

/// `path:12`, `path:12-14`, `path:12:5` or `path#L12` into the path and
/// its first and last line.
fn split_range(word: &str) -> (&str, Option<(usize, usize)>) {
    let (path, spec) = match word.split_once("#L").or_else(|| word.split_once(':')) {
        Some(x) => x,
        None => return (word, None),
    };
    let spec = spec.split(':').next().unwrap_or(spec);
    let mut nums = spec
        .split(['-', '–'])
        .map(|n| n.trim_start_matches('L').parse::<usize>());
    match (nums.next(), nums.next()) {
        (Some(Ok(a)), None) => (path, Some((a, a))),
        (Some(Ok(a)), Some(Ok(b))) => (path, Some((a.min(b), a.max(b)))),
        _ => (word, None),
    }
}

/// A link to a commit: `https://<host>/<owner>/<repo>/commit/<hash>`
/// (or `/-/commit/`, as GitLab writes it), as the repository in
/// [`remote_repo`]'s form and the hash in lower case. The hash is 7 to 40
/// hex digits.
fn commit_link(dest: &str) -> Option<(String, String)> {
    let rest = dest
        .strip_prefix("https://")
        .or_else(|| dest.strip_prefix("http://"))?;
    let (repo, after) = rest
        .rsplit_once("/-/commit/")
        // The last one: a repository may be named `commit`.
        .or_else(|| rest.rsplit_once("/commit/"))?;
    let sha = after.split(['/', '#', '?']).next()?;
    // GitHub serves a commit as `.patch` and `.diff` too.
    let sha = sha
        .strip_suffix(".patch")
        .or_else(|| sha.strip_suffix(".diff"))
        .unwrap_or(sha)
        .to_ascii_lowercase();
    let hex = (7..=40).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit());
    // With its scheme, so a port (`github.com:443`) reads as one.
    let repo = &dest[..dest.len() - rest.len() + repo.len()];
    hex.then(|| (remote_repo(repo), sha))
}

/// A remote URL as `host/owner/repo`, lower case, without `www.`:
/// `https://host/o/r.git`, `ssh://git@host:22/o/r`, `git@host:o/r.git` all
/// give `host/o/r`.
fn remote_repo(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let url = lower.as_str();
    // Only a URL with a scheme can have a port: in scp-like
    // `host:123/r`, `123` is the owner.
    let (schemed, url) = url
        .split_once("://")
        .map_or((false, url), |(_, rest)| (true, rest));
    let url = url.split_once('@').map_or(url, |(_, rest)| rest);
    let url = url.strip_prefix("www.").unwrap_or(url);
    let url = match url.split_once(':') {
        // `ssh://host:22/o/r`: a port, digits up to the next `/`.
        Some((host, rest))
            if schemed
                && rest
                    .split('/')
                    .next()
                    .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) =>
        {
            format!("{host}{}", &rest[rest.find('/').unwrap_or(rest.len())..])
        }
        // scp-like `host:owner/repo`, an owner like `1password` included.
        Some((host, path)) => format!("{host}/{path}"),
        None => url.to_string(),
    };
    let url = url.trim_end_matches('/');
    url.strip_suffix(".git").unwrap_or(url).to_string()
}

/// The words of a piece of prose, without the punctuation around them.
/// A word holding `://` is a URL and is left out.
fn prose_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(char::is_whitespace)
        .map(|w| {
            w.trim_start_matches(['(', '[', '<', '"', '\'', '*', '_'])
                .trim_end_matches([
                    ')', ']', '>', '"', '\'', '*', '_', ',', ';', '.', ':', '!', '?',
                ])
        })
        .filter(|w| !w.is_empty() && !w.contains("://"))
}

/// A word in prose that is a file path with one of [`EXTENSIONS`], and
/// optional lines. Folders are not guessed at in prose.
fn prose_cite(word: &str) -> Option<Cite> {
    let cite = code_cite(word)?;
    (!word.ends_with('/')).then_some(cite)
}

/// Open flags, one finding per flagged span, and a finding for every
/// citation that rests on one: of its lines (or of the whole note), or of
/// a citation that does in turn.
fn flagged(flags: &[crate::flag::Listed], edges: &[Edge]) -> Vec<Finding> {
    // Per span: its authors, and whether any of them flagged a blocker.
    let mut spans: BTreeMap<(String, usize, usize), (Vec<String>, bool)> = BTreeMap::new();
    for l in flags {
        if let Some(r) = &l.lines {
            let (by, blocker) = spans
                .entry((l.flag.path.clone(), *r.start(), *r.end()))
                .or_default();
            *blocker |= l.flag.blocker;
            if !by.contains(&l.flag.by) {
                by.push(l.flag.by.clone());
            }
        }
    }
    let mut out = Vec::new();
    // Each path's flagged lines, with the flagged span they trace back to
    // and whether a blocker holds it.
    let mut tainted: HashMap<String, Vec<(RangeInclusive<usize>, String, bool)>> = HashMap::new();
    for ((path, a, b), (by, blocker)) in &spans {
        let span = format!("{path}#L{a}-L{b}");
        out.push(Finding {
            note: path.clone(),
            line: *a,
            problem: if *blocker {
                Problem::Blocker
            } else {
                Problem::Flagged
            },
            reference: span.clone(),
            detail: format!("by {}", by.join(", ")),
        });
        // What a citation resting on it names: the span, and whether a
        // blocker holds it.
        let traced = if *blocker {
            format!("{span}, a blocker")
        } else {
            span
        };
        tainted
            .entry(path.clone())
            .or_default()
            .push((*a..=*b, traced, *blocker));
    }
    let mut done = vec![false; edges.len()];
    // Blockers travel first, so a citation resting on both a blocker and
    // a caveat always names the blocker, however the paths interleave.
    for blockers_only in [true, false] {
        loop {
            let mut more = false;
            for (e, done) in edges.iter().zip(done.iter_mut()) {
                if *done {
                    continue;
                }
                let hit = tainted.get(&e.target).and_then(|t| {
                    t.iter()
                        .filter(|(r, _, blocker)| {
                            (*blocker || !blockers_only)
                                && e.lines
                                    .as_ref()
                                    .is_none_or(|l| l.start() <= r.end() && r.start() <= l.end())
                        })
                        .max_by_key(|(_, _, blocker)| *blocker)
                });
                let Some((_, span, blocker)) = hit else {
                    continue;
                };
                let (span, blocker) = (span.clone(), *blocker);
                *done = true;
                more = true;
                out.push(Finding {
                    note: e.note.clone(),
                    line: e.line,
                    problem: Problem::RestsOnFlagged,
                    reference: e.reference.clone(),
                    detail: span.clone(),
                });
                tainted
                    .entry(e.note.clone())
                    .or_default()
                    .push((e.line..=e.last, span, blocker));
            }
            if !more {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_in_every_spelling_name_one_repository() {
        for url in [
            "https://github.com/O/R.git",
            "http://github.com/o/r/",
            "ssh://git@github.com/o/r.git",
            "git@github.com:o/r.git",
            "ssh://git@github.com:22/o/r",
            "https://www.github.com/o/r",
            "https://WWW.GitHub.com/o/r",
            "git@github.com:o/r.GIT",
        ] {
            assert_eq!(remote_repo(url), "github.com/o/r", "{url}");
        }
        // An owner that starts with digits is not a port.
        assert_eq!(
            remote_repo("git@github.com:1password/r.git"),
            "github.com/1password/r"
        );
        assert_eq!(
            remote_repo("git@github.com:3b1b/manim"),
            "github.com/3b1b/manim"
        );
        assert_eq!(
            remote_repo("git@github.com:123/tools.git"),
            "github.com/123/tools"
        );
    }

    #[test]
    fn commit_links_give_their_repository_and_hash() {
        let got = |d| commit_link(d);
        assert_eq!(
            got("https://github.com/o/r/commit/ABC1234#diff-1"),
            Some(("github.com/o/r".into(), "abc1234".into()))
        );
        assert_eq!(
            got("https://gitlab.com/g/s/r/-/commit/abc1234def"),
            Some(("gitlab.com/g/s/r".into(), "abc1234def".into()))
        );
        assert_eq!(
            got("https://github.com/o/commit/commit/abc1234"),
            Some(("github.com/o/commit".into(), "abc1234".into()))
        );
        assert_eq!(
            got("https://github.com:443/o/r/commit/abc1234"),
            Some(("github.com/o/r".into(), "abc1234".into()))
        );
        assert_eq!(
            got("https://github.com/o/r/commit/abc1234.patch"),
            Some(("github.com/o/r".into(), "abc1234".into()))
        );
        assert_eq!(got("https://github.com/o/r/commit/abc"), None);
        assert_eq!(got("https://github.com/o/r/commits/main"), None);
        assert_eq!(got("../commit/abc1234"), None);
    }
}
