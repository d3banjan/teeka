//! `teeka import`: bring an existing project's notes into a teeka
//! workspace without touching the original. See `docs/import.md`.
//!
//! Scaffolding: the types and verbs are defined, the bodies are not
//! implemented yet.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    pub proposal: String,
}

/// `teeka import plan SOURCE --into DIR`: list every file under `source`
/// with an action and a reason, and write the plan to
/// `.teeka/imports/i<n>.tsv` in `workspace`. Copies nothing.
///
/// The source must be the top of a git repository that neither holds the
/// workspace nor overlaps the destination; files it ignores are left out.
pub fn plan(workspace: &Path, source: &Path, into: &Path) -> Result<Plan, String> {
    check_into(into)?;
    check_source(workspace, source, into)?;
    let commit = git(source, &["rev-parse", "HEAD"])?.trim().to_string();
    let modified = modified_files(source)?;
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
        let on_disk = std::fs::symlink_metadata(source.join(path));
        let (action, reason) = if unmerged {
            // The working copy may hold conflict markers; cite, never copy.
            (Action::Cite, "unmerged")
        } else if meta.starts_with("160000 ") {
            (Action::Cite, "submodule")
        } else if meta.starts_with("120000 ") {
            (Action::Cite, "symlink")
        } else if on_disk.is_err() {
            // Still in the commit, so it can be cited; there is nothing
            // to copy.
            (Action::Cite, "deleted in the working tree")
        } else if !on_disk.as_ref().is_ok_and(|m| m.is_file()) {
            // A directory, socket or FIFO cannot be read as a note (a FIFO
            // would block apply).
            (Action::Cite, "not a regular file in the working tree")
        } else if path.ends_with(".md") {
            (Action::Copy, "prose note")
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
    loop {
        let file = plan_path(workspace, plan.id);
        std::fs::create_dir_all(file.parent().expect("plan files live in a directory"))
            .map_err(|e| e.to_string())?;
        // Another plan made at the same moment may have taken this ID;
        // never write over it, take the next one.
        let opened = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file);
        match opened {
            Ok(mut out) => {
                use std::io::Write;
                if let Err(e) = out.write_all(text.as_bytes()) {
                    // Half a plan must not be left to apply.
                    let _ = std::fs::remove_file(&file);
                    return Err(format!("{}: {e}", file.display()));
                }
                return Ok(plan);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                plan.id = next(
                    plan.id,
                    file.parent().expect("plan files live in a directory"),
                )?;
            }
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
    }
}

/// Read plan `id` back from the workspace, with any edits made to it.
pub fn read_plan(workspace: &Path, id: ImportId) -> Result<Plan, String> {
    let file = plan_path(workspace, id);
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    Plan::from_text(id, &text).map_err(|e| format!("{}: {e}", file.display()))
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
        let into = PathBuf::from(into.ok_or("no `# into:` line")?);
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
    use std::path::Component;
    let plain = !into.as_os_str().is_empty()
        && into.components().all(|c| matches!(c, Component::Normal(_)))
        && !into
            .components()
            .next()
            // Any case: on a case-insensitive file system `.Teeka` is the
            // store's own directory.
            .is_some_and(|c| {
                c.as_os_str()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with(".teeka")
            });
    if plain {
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

fn plan_path(workspace: &Path, id: ImportId) -> PathBuf {
    workspace
        .join(".teeka")
        .join("imports")
        .join(format!("{id}.tsv"))
}

/// One past the highest plan number in the workspace.
fn next_id(workspace: &Path) -> Result<ImportId, String> {
    let dir = workspace.join(".teeka").join("imports");
    let mut last = 0;
    match std::fs::read_dir(&dir) {
        Ok(entries) => {
            for entry in entries {
                let name = entry.map_err(|e| e.to_string())?.file_name();
                let n = name
                    .to_str()
                    .and_then(|n| n.strip_prefix('i')?.strip_suffix(".tsv")?.parse().ok());
                last = last.max(n.unwrap_or(0));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    }
    next(ImportId(last), &dir)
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

/// Whether `path` is `dir` or under it, ignoring letter case: on macOS and
/// Windows `vendor/lean` is `vendor/Lean`, and refusing a near miss on
/// Linux costs little.
fn within(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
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
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_with_input(dir, args, "")
}

fn git_with_input(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
    use std::io::Write;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0")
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
/// modified files, date, and the `cite` rows). Files are written on approve,
/// like any other change. Refuses a plan with `review` rows.
pub fn apply(workspace: &Path, plan: &Plan) -> Applied {
    let _ = (workspace, plan);
    unimplemented!("teeka import apply")
}
