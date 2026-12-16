//! `teeka import`: bring an existing project's notes into a teeka
//! workspace without touching the original. See `docs/import.md`.

use crate::error::{Class, Error};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use teeka_store::handle::Root;
use teeka_store::{ProposalId, Store};

/// An import plan's number: `i<n>`, kept in `.teeka/imports/i<n>.tsv`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImportId(pub u64);

impl fmt::Display for ImportId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "i{}", self.0)
    }
}

/// What apply does with one source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Copied to the same relative path under the destination, as a new
    /// file on the import proposal: notes and other prose.
    Copy,
    /// Stays in the source and is cited by commit and path: code, config,
    /// data, generated files, submodules.
    Cite,
    /// Not decided: a person changes it to `copy` or `cite` before apply,
    /// which refuses a plan that still has one. Untracked files start here.
    Review,
}

/// One row of a plan: a file, what to do with it, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Relative to the source root.
    pub path: PathBuf,
    pub action: Action,
    pub reason: String,
}

/// Where the files come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub root: PathBuf,
    /// The source's commit, if it is a git repository.
    pub commit: Option<String>,
    /// Tracked files with uncommitted changes: their copies are not at
    /// `commit`.
    pub modified: Vec<PathBuf>,
    /// A digest of every file outside `commit` (modified or untracked) as
    /// it was when planned, so apply can tell if one changed since.
    pub uncommitted: Option<String>,
}

/// A dry run: every source file with its action. The plan file is the
/// approval; apply does exactly what it lists.
///
/// The defaults: a tracked `.md` file is `copy`; a submodule, a symlink, a
/// file with an unresolved merge conflict, a file deleted in the working
/// tree or the index, or any other tracked file is `cite`;
/// an untracked file (not ignored) is `review`. Anything finer, such as
/// generated notes or a project's own records, is an edit to the plan file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub id: ImportId,
    pub source: Source,
    /// Destination, relative to the workspace root.
    pub into: PathBuf,
    pub rows: Vec<Row>,
}

/// What apply did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub copied: usize,
    pub cited: usize,
    /// The proposal that adds the copies, `Import <name>@<commit>`.
    pub proposal: ProposalId,
}

/// `teeka import plan SOURCE --into DIR`: list every file under `source`
/// with an action and a reason, and write the plan to
/// `.teeka/imports/i<n>.tsv` in `workspace`. Copies nothing.
///
/// The source must be the top of a git repository that neither holds the
/// workspace nor overlaps the destination; files it ignores are left out.
pub fn plan(workspace: &Path, source: &Path, into: &Path) -> Result<Plan, Error> {
    check_into(into).map_err(Error::usage)?;
    // In NFC, as apply writes it, so every check sees the same spelling.
    let into = &PathBuf::from(teeka_store::canonical(&into.to_string_lossy()));
    // Only to sort the error: check_source reads it again.
    if std::fs::symlink_metadata(source).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Err(Error::not_found(format!(
            "{}: no such folder",
            source.display()
        )));
    }
    check_source(workspace, source, into).map_err(Error::usage)?;
    let commit = git(source, &["rev-parse", "HEAD"])?.trim().to_string();
    let modified = modified_files(source)?;
    // Files are looked at through one handle on the source, never through
    // a symlink, as apply will read them.
    let files = Root::open(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let mut rows = Vec::new();
    for entry in git(source, &["ls-files", "-s", "-z"])?.split_terminator('\0') {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| format!("unexpected git ls-files line: {entry:?}"))?;
        // `<mode> <object> <stage>`: a path with a merge conflict comes
        // once per stage (1 to 3) and gets one row.
        let unmerged = !meta.ends_with(" 0");
        if unmerged && rows.last().is_some_and(|r: &Row| r.path == Path::new(path)) {
            continue;
        }
        // `Err` for a symlink on the way, which apply would not follow.
        let on_disk = files.metadata(path);
        let (action, reason) = if unmerged {
            // The working copy may hold conflict markers; cite, never copy.
            (Action::Cite, "unmerged")
        } else if meta.starts_with("160000 ") {
            (Action::Cite, "submodule")
        } else if meta.starts_with("120000 ") {
            (Action::Cite, "symlink")
        } else if on_disk.as_ref().is_ok_and(|m| m.is_none()) {
            // Still in the commit, so it can be cited; there is nothing
            // to copy.
            (Action::Cite, "deleted in the working tree")
        } else if !on_disk
            .as_ref()
            .is_ok_and(|m| m.as_ref().is_some_and(|m| m.is_file()))
        {
            // A directory, socket or FIFO cannot be read as a note (a FIFO
            // would block apply).
            (Action::Cite, "not a regular file in the working tree")
        } else if path.ends_with(".md") {
            // Checked here, so apply does not refuse a default plan.
            // Apply stores the name in NFC; the source may spell it NFD.
            if teeka_store::check_path(&teeka_store::canonical(path)).is_err() {
                (Action::Cite, "a name teeka cannot store")
            } else if path
                .split('/')
                .next()
                .is_some_and(|top| top.eq_ignore_ascii_case("SOURCE.md"))
            {
                (Action::Cite, "named like the source note")
            } else if files
                .read(path)
                .map(|b| b.is_none_or(|b| String::from_utf8(b).is_err()))
                .unwrap_or(true)
            {
                (Action::Cite, "not UTF-8 text")
            } else {
                (Action::Copy, "prose note")
            }
        } else {
            (Action::Cite, "code, config or data")
        };
        rows.push(Row {
            path: PathBuf::from(path),
            action,
            reason: reason.into(),
        });
    }
    let untracked = git_paths(
        source,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?;
    // A file deleted with `git rm` is gone from the index but still in the
    // commit, so it can be cited. One removed with `git rm --cached` and
    // kept on disk is untracked, and gets that row instead.
    let listed: std::collections::HashSet<PathBuf> = rows
        .iter()
        .map(|r| r.path.clone())
        .chain(untracked.iter().cloned())
        .collect();
    for path in git_paths(source, &["ls-tree", "-r", "-z", "--name-only", "HEAD"])? {
        if !listed.contains(&path) {
            rows.push(Row {
                path,
                action: Action::Cite,
                reason: "deleted in the index".into(),
            });
        }
    }
    for path in untracked {
        rows.push(Row {
            path,
            action: Action::Review,
            reason: "untracked".into(),
        });
    }
    // Two copies whose names differ only in letter case (one file on macOS
    // and Windows) or Unicode form (one on macOS) cannot both be written,
    // and apply refuses them: cite the later.
    let mut first: HashMap<String, PathBuf> = HashMap::new();
    for row in rows.iter_mut().filter(|r| r.action == Action::Copy) {
        let key = fold(&row.path.to_string_lossy());
        match first.get(&key) {
            Some(other) => {
                row.action = Action::Cite;
                row.reason = format!(
                    "differs from {} only in letter case or Unicode form",
                    other.display()
                );
            }
            None => {
                first.insert(key, row.path.clone());
            }
        }
    }
    let mut plan = Plan {
        id: next_id(workspace)?,
        source: Source {
            root: std::fs::canonicalize(source)
                .map_err(|e| format!("{}: {e}", source.display()))?,
            uncommitted: Some(uncommitted_digest(source, &modified)?),
            commit: Some(commit),
            modified,
        },
        into: into.to_path_buf(),
        rows,
    };
    // Made before any file is, so a plan that can't be written leaves none.
    let text = plan.to_text()?;
    // The plan is written inside the workspace, never through a symlink;
    // a workspace not made yet is made now.
    let files = Root::create(workspace).map_err(|e| format!("{}: {e}", workspace.display()))?;
    teeka_store::upgrade_format(&files, true)?;
    loop {
        let rel = plan_rel(plan.id);
        // Another plan made at the same moment may have taken this ID;
        // never write over it, take the next one. A write that fails
        // partway leaves no half plan to apply.
        match files.create_new(&rel, text.as_bytes(), false) {
            Ok(_) => return Ok(plan),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                plan.id = next(plan.id, &workspace.join(IMPORTS))?;
            }
            Err(e) => return Err(format!("{}: {e}", workspace.join(rel).display()).into()),
        }
    }
}

/// Read plan `id` back from the workspace, with any edits made to it.
pub fn read_plan(workspace: &Path, id: ImportId) -> Result<Plan, Error> {
    let file = workspace.join(plan_rel(id));
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let files = Root::open(workspace).map_err(|e| fail(&e))?;
    teeka_store::upgrade_format(&files, false)?;
    let text = files
        .read_to_string(&plan_rel(id))
        .map_err(|e| fail(&e))?
        .ok_or_else(|| Error::not_found(fail(&"no such plan")))?;
    // The plan is the person's to edit; a line it cannot read is theirs
    // to fix.
    Plan::from_text(id, &text).map_err(|e| Error::refused(fail(&e)))
}

impl Plan {
    fn to_text(&self) -> Result<String, String> {
        let field = |p: &Path| -> Result<String, String> {
            let s = p
                .to_str()
                .ok_or_else(|| format!("not a UTF-8 path: {}", p.display()))?;
            if s.contains(['\t', '\n', '\r']) {
                return Err(format!("a path with a tab or line break: {s:?}"));
            }
            Ok(s.to_string())
        };
        let mut text = format!("# source: {}\n", field(&self.source.root)?);
        if let Some(commit) = &self.source.commit {
            text += &format!("# commit: {commit}\n");
        }
        for m in &self.source.modified {
            text += &format!("# modified: {}\n", field(m)?);
        }
        if let Some(digest) = &self.source.uncommitted {
            text += &format!("# uncommitted: {digest}\n");
        }
        text += &format!("# into: {}\n", field(&self.into)?);
        for row in &self.rows {
            text += &format!("{}\t{}\t{}\n", row.action, field(&row.path)?, row.reason);
        }
        Ok(text)
    }

    fn from_text(id: ImportId, text: &str) -> Result<Plan, String> {
        let (mut root, mut commit, mut modified, mut into) =
            (None::<String>, None, Vec::new(), None::<String>);
        let mut uncommitted = None;
        let mut rows = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let bad = || format!("line {}: {line:?}", n + 1);
            if let Some(header) = line.strip_prefix("# ") {
                let (key, value) = header.split_once(": ").ok_or_else(bad)?;
                // Only `modified` may repeat; a second value for any other
                // header is an editing slip, not a choice.
                let once = |slot: &mut Option<String>| match slot {
                    Some(_) => Err(format!("{}: `# {key}:` is given twice", bad())),
                    None => {
                        *slot = Some(value.to_string());
                        Ok(())
                    }
                };
                match key {
                    "source" => once(&mut root)?,
                    "commit" => once(&mut commit)?,
                    "modified" => modified.push(PathBuf::from(value)),
                    "uncommitted" => once(&mut uncommitted)?,
                    "into" => once(&mut into)?,
                    _ => return Err(bad()),
                }
            } else if !line.trim().is_empty() {
                let mut fields = line.splitn(3, '\t');
                let (Some(action), Some(path)) = (fields.next(), fields.next()) else {
                    return Err(bad());
                };
                rows.push(Row {
                    action: action.parse().map_err(|_| bad())?,
                    path: PathBuf::from(path),
                    reason: fields.next().unwrap_or("").to_string(),
                });
            }
        }
        let into = PathBuf::from(teeka_store::canonical(&into.ok_or("no `# into:` line")?));
        check_into(&into)?;
        Ok(Plan {
            id,
            source: Source {
                root: PathBuf::from(root.ok_or("no `# source:` line")?),
                commit,
                modified,
                uncommitted,
            },
            into,
            rows,
        })
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Action::Copy => "copy",
            Action::Cite => "cite",
            Action::Review => "review",
        })
    }
}

impl std::str::FromStr for Action {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        match s {
            "copy" => Ok(Action::Copy),
            "cite" => Ok(Action::Cite),
            "review" => Ok(Action::Review),
            _ => Err(()),
        }
    }
}

/// The destination must be a plain relative path inside the workspace,
/// and not in the store's own directory.
fn check_into(into: &Path) -> Result<(), String> {
    // The store's own rule, so a plan never names a destination that
    // apply would refuse for every copy.
    if into
        .to_str()
        .is_some_and(|s| teeka_store::check_path(&teeka_store::canonical(s)).is_ok())
    {
        Ok(())
    } else {
        Err(format!(
            "not a plain path inside the workspace: {}",
            into.display()
        ))
    }
}

/// A digest of the files under `source` that are not as at its commit:
/// the `modified` ones and every untracked file git does not ignore.
/// Symlinks are hashed by their target, not followed.
fn uncommitted_digest(source: &Path, modified: &[PathBuf]) -> Result<String, String> {
    let mut paths = git_paths(
        source,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?;
    paths.extend(modified.iter().cloned());
    paths.sort();
    paths.dedup();
    let mut hash = blake3::Hasher::new();
    for path in &paths {
        let file = source.join(path);
        hash.update(path.to_string_lossy().as_bytes());
        hash.update(b"\0");
        match std::fs::symlink_metadata(&file) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let to =
                    std::fs::read_link(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                hash.update(b"L");
                hash.update(to.to_string_lossy().as_bytes());
            }
            Ok(meta) if meta.is_file() => {
                let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                hash.update(b"F");
                hash.update(&(bytes.len() as u64).to_le_bytes());
                hash.update(&bytes);
            }
            Ok(_) => {
                hash.update(b"D");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                hash.update(b"-");
            }
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
        hash.update(b"\0");
    }
    Ok(format!("blake3:{}", hash.finalize().to_hex()))
}

/// Where plans are kept, under the workspace.
const IMPORTS: &str = ".teeka/imports";

fn plan_rel(id: ImportId) -> String {
    format!("{IMPORTS}/{id}.tsv")
}

/// The numbers of the plans in the workspace, in order; none if the
/// workspace is not made yet.
fn plan_ids(workspace: &Path) -> Result<Vec<u64>, String> {
    let dir = workspace.join(IMPORTS);
    let files = match Root::open(workspace) {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", workspace.display())),
    };
    let mut ids: Vec<u64> = files
        .names(IMPORTS)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .iter()
        .filter_map(|name| name.strip_prefix('i')?.strip_suffix(".tsv")?.parse().ok())
        .collect();
    ids.sort();
    Ok(ids)
}

/// A plan as read, or the reason it could not be.
pub(crate) type Read = Result<Plan, String>;

/// Every plan in the workspace, in ID order, each read or not.
pub(crate) fn plans(workspace: &Path) -> Result<Vec<(ImportId, Read)>, String> {
    Ok(plan_ids(workspace)?
        .into_iter()
        .map(|n| {
            let id = ImportId(n);
            (id, read_plan(workspace, id).map_err(|e| e.message))
        })
        .collect())
}

/// One past the highest plan number in the workspace.
fn next_id(workspace: &Path) -> Result<ImportId, String> {
    let last = plan_ids(workspace)?.last().copied().unwrap_or(0);
    next(ImportId(last), &workspace.join(IMPORTS))
}

/// The ID after `id`; refused past the largest there can be.
fn next(id: ImportId, dir: &Path) -> Result<ImportId, String> {
    id.0.checked_add(1)
        .map(ImportId)
        .ok_or_else(|| format!("{}: no import ID left after i{}", dir.display(), id.0))
}

/// The tracked files whose bytes on disk are not the commit's: what
/// `git diff HEAD` lists, and the changes it hides (a file marked
/// assume-unchanged or skip-worktree, or one whose bytes a filter such as
/// a line-ending rule changes on the way in), found by hashing each
/// regular file as it is, with no filters. Sorted.
fn modified_files(source: &Path) -> Result<Vec<PathBuf>, String> {
    let mut modified = git_paths(source, &["diff", "--name-only", "-z", "HEAD"])?;
    let mut paths = Vec::new();
    let mut blobs = Vec::new();
    for entry in git(source, &["ls-files", "-s", "-z"])?.split_terminator('\0') {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut meta = meta.split(' ');
        let (Some(mode), Some(blob), Some("0")) = (meta.next(), meta.next(), meta.next()) else {
            continue;
        };
        let regular = std::fs::symlink_metadata(source.join(path)).is_ok_and(|m| m.is_file());
        if (mode == "100644" || mode == "100755") && regular && !path.contains('\n') {
            paths.push(path.to_string());
            blobs.push(blob.to_string());
        }
    }
    if !paths.is_empty() {
        let out = git_with_input(
            source,
            &["hash-object", "--no-filters", "--stdin-paths"],
            &paths.iter().map(|p| c_quote(p) + "\n").collect::<String>(),
        )?;
        for ((path, blob), now) in paths.iter().zip(&blobs).zip(out.lines()) {
            if blob != now {
                modified.push(PathBuf::from(path));
            }
        }
    }
    modified.sort();
    modified.dedup();
    Ok(modified)
}

/// `path` quoted as git reads a quoted name on a line: in double quotes,
/// with `"`, `\` and control characters escaped. Unquoted, a name that
/// starts with `"` would be read as quoted.
fn c_quote(path: &str) -> String {
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            c if c.is_ascii_control() => quoted += &format!("\\{:03o}", c as u32),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// The source must be the top of its git repository: git prints some
/// paths relative to the top and some relative to the current directory,
/// and a plan's paths must all be the source's own. The workspace must not
/// be inside it, or the plan file itself would change the source, and the
/// destination must not overlap it, or approve would.
fn check_source(workspace: &Path, source: &Path, into: &Path) -> Result<(), String> {
    let root = std::fs::canonicalize(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let top = git(source, &["rev-parse", "--show-toplevel"])?;
    let top = std::fs::canonicalize(top.trim()).map_err(|e| format!("{}: {e}", top.trim()))?;
    if top != root {
        return Err(format!(
            "{} is not the top of a git repository (it is inside {}); plan from there",
            source.display(),
            top.display()
        ));
    }
    // The workspace may not exist yet; plan makes it, so judge where it
    // would be.
    let ws = resolve(workspace)?;
    if within(&ws, &root) {
        return Err(format!(
            "the workspace {} is inside the source {}; import from outside it",
            workspace.display(),
            source.display()
        ));
    }
    // Approve writes under the destination, which must not reach into
    // the source, nor hold it.
    let dest = resolve(&ws.join(into))?;
    if within(&dest, &root) || within(&root, &dest) {
        return Err(format!(
            "{} and the source {} overlap; import somewhere beside it",
            into.display(),
            source.display()
        ));
    }
    Ok(())
}

/// Whether `path` is `dir` or under it, ignoring letter case and Unicode
/// form: on macOS and Windows `vendor/lean` is `vendor/Lean`, and refusing
/// a near miss on Linux costs little.
fn within(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(fold(&p.to_string_lossy()));
    lower(path).starts_with(lower(dir))
}

/// `path` with symlinks resolved, though its last parts may not exist
/// yet: the nearest existing ancestor is resolved and the rest appended.
fn resolve(path: &Path) -> Result<PathBuf, String> {
    let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut base = path.as_path();
    let mut rest = Vec::new();
    loop {
        match std::fs::canonicalize(base) {
            Ok(mut found) => {
                found.extend(rest.iter().rev());
                return Ok(found);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let (Some(name), Some(parent)) = (base.file_name(), base.parent()) else {
                    return Err(format!("{}: {e}", path.display()));
                };
                rest.push(name);
                base = parent;
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

/// Run git in `dir`, never in a repository named by the environment (as
/// inside a git hook), and without refreshing the source's index.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_with_input(dir, args, "")
}

/// `git -C dir`, ignoring any repository the environment points at.
pub(crate) fn git_command(dir: &Path) -> Command {
    let mut git = Command::new("git");
    git.arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0");
    git
}

fn git_with_input(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
    use std::io::Write;
    let mut child = git_command(dir)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("running git: {e}"))?;
    // Written from its own thread, so a large input cannot deadlock against
    // git's output.
    let mut stdin = child.stdin.take().expect("piped");
    let input = input.to_string();
    let feeder = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child
        .wait_with_output()
        .map_err(|e| format!("running git: {e}"))?;
    feeder
        .join()
        .expect("the stdin writer does not panic")
        .map_err(|e| format!("running git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|_| "git printed a path that is not UTF-8".into())
}

/// The NUL-separated paths git prints for `args`.
fn git_paths(dir: &Path, args: &[&str]) -> Result<Vec<PathBuf>, String> {
    Ok(git(dir, args)?
        .split_terminator('\0')
        .map(PathBuf::from)
        .collect())
}

/// `teeka import apply ID`: open one proposal that adds every `copy` row
/// (read from the source, never moved) and `SOURCE.md` (source, commit,
/// modified files, date, and the `cite` rows) under the destination.
/// Files are written on approve, like any other change.
///
/// Refuses a plan with `review` rows, without its `# commit:` or
/// `# uncommitted:` line, or whose rows are not one per source file; a
/// source that changed since the plan (its commit, its set of uncommitted
/// files, or any file outside the commit); and a copy under a symlink.
/// Every copy is read before anything is staged, and if staging fails
/// the proposal is denied, so a failed apply leaves nothing behind.
pub fn apply(workspace: &Path, plan: &Plan) -> Result<Applied, Error> {
    let open = plan
        .rows
        .iter()
        .filter(|r| r.action == Action::Review)
        .count();
    if open > 0 {
        return Err(Error::refused(format!(
            "{}: {open} rows still to review; set each to copy or cite",
            plan.id
        )));
    }
    // Without these, apply could not tell if the source changed, and
    // SOURCE.md would cite files by a commit it does not know.
    let missing = |header: &str| {
        Error::refused(format!(
            "{}: the plan has no `{header}` line; plan again",
            plan.id
        ))
    };
    let commit = plan
        .source
        .commit
        .as_deref()
        .ok_or_else(|| missing("# commit:"))?;
    let digest = plan
        .source
        .uncommitted
        .as_deref()
        .ok_or_else(|| missing("# uncommitted:"))?;
    // The plan's `# source:` and `# into:` lines can be edited; check
    // them again, as plan did.
    check_source(workspace, &plan.source.root, &plan.into).map_err(Error::refused)?;
    check_unchanged(plan, commit, digest)?;
    check_rows(plan, commit)?;
    let in_commit = git_paths(
        &plan.source.root,
        &["ls-tree", "-r", "-z", "--name-only", commit],
    )?;
    // Store paths are `/`-separated on every system; `Path::join` would
    // use `\` on Windows.
    let utf8 = |p: &Path| {
        p.to_str()
            .map(str::to_string)
            .ok_or_else(|| format!("not a UTF-8 path: {}", p.display()))
    };
    let into = utf8(&plan.into)?;
    let dest = |p: &Path| -> Result<String, String> {
        let rel: Vec<String> = p
            .components()
            .map(|c| utf8(Path::new(c.as_os_str())))
            .collect::<Result<_, _>>()?;
        // In NFC, as the store keeps names; SOURCE.md keeps the source's.
        Ok(teeka_store::canonical(&format!("{into}/{}", rel.join("/"))))
    };
    // Opened once: every copy is read relative to this handle.
    let source = Root::open(&plan.source.root)
        .map_err(|e| format!("{}: {e}", plan.source.root.display()))?;
    let mut files = Vec::new();
    // Every copy that cannot be made, at once, so one run names them all.
    let mut refused = Vec::new();
    // Two source names that are one name in NFC.
    let mut spelt: HashMap<String, &Path> = HashMap::new();
    for row in plan.rows.iter().filter(|r| r.action == Action::Copy) {
        let to = dest(&row.path)?;
        if let Some(other) = spelt.insert(to.clone(), &row.path) {
            refused.push(format!(
                "{} and {} differ only in Unicode form",
                other.display(),
                row.path.display()
            ));
            continue;
        }
        match read_copy(&source, &row.path) {
            Ok(text) => files.push((to, text)),
            Err(e) if e.class == Class::Refused => refused.push(e.message),
            Err(e) => return Err(e),
        }
    }
    if !refused.is_empty() {
        return Err(Error::refused(refused.join("\n")));
    }
    // Again, now the copies are read: a file edited while they were read
    // would otherwise be staged as if it were the commit's.
    check_unchanged(plan, commit, digest)?;
    let note = dest(Path::new("SOURCE.md"))?;
    files.push((note, source_note(plan, commit, &in_commit)));

    let mut store = Store::open(workspace)?;
    // Files on `main` and on every open proposal: whichever is approved
    // first, the other must still fit on disk.
    let mut existing = store.tracked().map_err(|e| e.to_string())?;
    for q in store.proposals().map_err(|e| e.to_string())? {
        existing.extend(store.changed_paths(q).map_err(|e| e.to_string())?);
    }
    check_clashes(&files, &existing).map_err(Error::refused)?;
    let p = store
        .open_proposal(&intent(plan, commit))
        .map_err(|e| e.to_string())?;
    // All or none: an apply that fails or is stopped never leaves a
    // proposal with only some of the files.
    let staged: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    if let Err(e) = store.stage_new_files(p, &staged) {
        let _ = store.deny(p);
        return Err(e.into());
    }
    Ok(Applied {
        copied: files.len() - 1,
        cited: plan
            .rows
            .iter()
            .filter(|r| r.action == Action::Cite)
            .count(),
        proposal: p,
    })
}

/// Refuse a source whose commit, set of uncommitted files, or any file
/// outside the commit is not what the plan recorded, so `SOURCE.md`
/// describes the files that are copied.
fn check_unchanged(plan: &Plan, commit: &str, digest: &str) -> Result<(), Error> {
    let root = &plan.source.root;
    let now = git(root, &["rev-parse", "HEAD"])?;
    let modified = modified_files(root)?;
    let mut planned = plan.source.modified.clone();
    planned.sort();
    let changed = uncommitted_digest(root, &modified)? != digest;
    if now.trim() != commit || modified != planned || changed {
        return Err(Error::refused(format!(
            "{} changed since {} was planned; plan again",
            root.display(),
            plan.id
        ))
        .next(format!(
            "teeka import plan {} --into {}",
            shell_word(&root.display().to_string()),
            shell_word(&plan.into.display().to_string())
        )));
    }
    Ok(())
}

/// `s` as one word for a POSIX shell, so a `next:` command runs as
/// shown: as it is if it is made only of characters no shell treats
/// specially, else in single quotes.
fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@,=%".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Refuse a plan whose rows are not exactly the source's files, one row
/// each: a lost row would leave a file out of both the copies and
/// `SOURCE.md`, and an extra one (a typo, an ignored file, a path outside
/// the source, a second row for a file) would copy or cite something the
/// plan never checked.
/// Git failing is a failure; rows that don't match the source are refused.
fn check_rows(plan: &Plan, commit: &str) -> Result<(), Error> {
    let root = &plan.source.root;
    // The commit too, for files deleted in the index since.
    let source: std::collections::HashSet<PathBuf> = git_paths(root, &["ls-files", "-z"])?
        .into_iter()
        .chain(git_paths(
            root,
            &["ls-files", "-z", "--others", "--exclude-standard"],
        )?)
        .chain(git_paths(
            root,
            &["ls-tree", "-r", "-z", "--name-only", commit],
        )?)
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut extra: Vec<&Path> = Vec::new();
    for r in &plan.rows {
        if !seen.insert(r.path.as_path()) || !source.contains(&r.path) {
            extra.push(&r.path);
        }
    }
    if !extra.is_empty() {
        return Err(Error::refused(format!(
            "{}: {} rows are not one per source file (a second row, or a file the \
             source does not have): {}",
            plan.id,
            extra.len(),
            shown(extra.iter().copied())
        )));
    }
    let mut missing: Vec<&Path> = source
        .iter()
        .map(PathBuf::as_path)
        .filter(|p| !seen.contains(p))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    missing.sort();
    Err(Error::refused(format!(
        "{}: {} source files have no row (every file needs copy or cite): {}",
        plan.id,
        missing.len(),
        shown(missing.into_iter())
    )))
}

/// The first five paths, then `...` if there are more.
fn shown<'a>(paths: impl ExactSizeIterator<Item = &'a Path>) -> String {
    let more = paths.len() > 5;
    let mut text: Vec<String> = paths.take(5).map(|p| p.display().to_string()).collect();
    if more {
        text.push("...".into());
    }
    text.join(", ")
}

/// Refuse new files (copies and `SOURCE.md`) that cannot all sit on disk
/// beside each other and the `existing` files: two paths that differ only
/// in letter case (one file on macOS and Windows) or Unicode form (one on
/// macOS), or a file where another path needs a folder.
pub(crate) fn check_clashes(files: &[(String, String)], existing: &[String]) -> Result<(), String> {
    let mut seen: HashMap<String, &str> = existing.iter().map(|t| (fold(t), t.as_str())).collect();
    let there: std::collections::HashSet<&str> = existing.iter().map(String::as_str).collect();
    let mut clashes = Vec::new();
    for (path, _) in files {
        match seen.insert(fold(path), path) {
            Some(other) if other == path && there.contains(other) => clashes.push(format!(
                "{path} is already tracked or added by an open proposal"
            )),
            Some(other) if other == path => clashes.push(format!("{path} would be added twice")),
            Some(other) => clashes.push(format!("{path} and {other} differ only in letter case")),
            None => {}
        }
    }
    for path in seen.values() {
        let mut dir = String::new();
        for part in path
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .map_or(&[][..], |(_, d)| d)
        {
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(part);
            if let Some(file) = seen.get(&fold(&dir)) {
                clashes.push(format!("{file} is a file, so {path} cannot go under it"));
            }
        }
    }
    if clashes.is_empty() {
        Ok(())
    } else {
        clashes.sort();
        Err(clashes.join("\n"))
    }
}

/// `name` with letter case and Unicode form left out, as macOS compares
/// names (Windows ignores case only). Upper then lower case, so letters
/// with two lower-case forms, such as `µ` and `μ` or `ς` and `σ`, fold
/// to one.
fn fold(name: &str) -> String {
    teeka_store::canonical(&name.to_uppercase().to_lowercase())
}

/// The text of a `copy` row, read from the source through its handle:
/// never through a symlink (which could point outside the source), and
/// never a FIFO or other file that is not a regular one.
/// A copy teeka won't make is refused; a read that fails is a failure.
fn read_copy(source: &Root, path: &Path) -> Result<String, Error> {
    let from = source.path().join(path);
    let rel = path
        .to_str()
        .ok_or_else(|| Error::refused(format!("not a UTF-8 path: {}", from.display())))?;
    let bytes = match source.read(rel) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Err(Error::refused(format!("{}: not found", from.display()))),
        Err(e) if teeka_store::handle::symlink_in(&e).is_some() => {
            return Err(Error::refused(format!(
                "{}: {e}, which could point outside {}",
                from.display(),
                source.path().display()
            )));
        }
        Err(e) if teeka_store::handle::not_a_file_in(&e).is_some() => {
            return Err(Error::refused(format!(
                "{}: not a regular file; cite it instead",
                from.display()
            )));
        }
        Err(e) => return Err(Error::from(format!("{}: {e}", from.display()))),
    };
    String::from_utf8(bytes).map_err(|_| {
        Error::refused(format!(
            "{}: not UTF-8 text; cite it instead",
            from.display()
        ))
    })
}

/// `Import <source name>@<short commit>`.
fn intent(plan: &Plan, commit: &str) -> String {
    let name = plan
        .source
        .root
        .file_name()
        .map_or("source".into(), |n| n.to_string_lossy());
    format!("Import {name}@{}", &commit[..commit.len().min(7)])
}

/// `SOURCE.md`: where the copies came from, and what stayed behind.
fn source_note(plan: &Plan, commit: &str, in_commit: &[PathBuf]) -> String {
    let src = &plan.source;
    let mut text = format!(
        "# Source\n\nImported on {} from {}",
        today(),
        code(&src.root.display().to_string())
    );
    text += &format!(" at commit `{commit}`, plan `{}`.\n", plan.id);
    if !src.modified.is_empty() {
        text += "\nWith uncommitted changes when planned, so not as at that commit:\n\n";
        for m in &src.modified {
            text += &format!("- {}\n", code(&m.display().to_string()));
        }
    }
    let outside: Vec<_> = plan
        .rows
        .iter()
        .filter(|r| r.action == Action::Copy)
        .filter(|r| !in_commit.contains(&r.path))
        .collect();
    if !outside.is_empty() {
        text += "\nCopied from the working tree, not in that commit (untracked or only \
                 staged when planned):\n\n";
        for r in outside {
            text += &format!("- {}\n", code(&r.path.display().to_string()));
        }
    }
    // The copy's name is in NFC; git knows the file by the source's
    // spelling, which looks the same but is not byte for byte.
    let respelt: Vec<_> = plan
        .rows
        .iter()
        .filter(|r| r.action == Action::Copy)
        .filter(|r| {
            let name = r.path.to_string_lossy();
            teeka_store::canonical(&name) != name
        })
        .collect();
    if !respelt.is_empty() {
        text += "\nCopied under the name in Unicode NFC; the source spells it \
                 another way:\n\n";
        for r in respelt {
            text += &format!("- {}\n", code(&r.path.display().to_string()));
        }
    }
    let (cited, untracked): (Vec<_>, Vec<_>) = plan
        .rows
        .iter()
        .filter(|r| r.action == Action::Cite)
        .partition(|r| in_commit.contains(&r.path));
    if !cited.is_empty() {
        text += "\nLeft in the source and cited by commit and path:\n\n";
        for r in cited {
            text += &format!(
                "- {} ({})\n",
                code(&r.path.display().to_string()),
                plain(&r.reason)
            );
        }
    }
    if !untracked.is_empty() {
        text += "\nNot in that commit (untracked or only staged when planned), so cited by path \
                 only, with no fixed version:\n\n";
        for r in untracked {
            text += &format!(
                "- {} ({})\n",
                code(&r.path.display().to_string()),
                plain(&r.reason)
            );
        }
    }
    text
}

/// `text` as a Markdown code span, fenced with more backticks than any
/// run inside it, so a file name cannot end the span early.
fn code(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    // Markdown strips one space from each edge of a span that starts and
    // ends with one, and a span can't start or end with its own fence.
    let spaced = text.starts_with(' ') && text.ends_with(' ') && !text.trim().is_empty();
    let pad = if text.starts_with('`') || text.ends_with('`') || spaced {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// `text` with Markdown's punctuation escaped, so a reason edited into the
/// plan reads as the words typed, not as links or HTML.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>#|!".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Today's date in UTC, `YYYY-MM-DD`.
fn today() -> String {
    jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date()
        .to_string()
}
