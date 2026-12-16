//! `teeka approve`, `teeka write` and `teeka status`: the verbs import
//! needs besides its own. Approved files are written here, read-only; the
//! store never writes them.

use crate::error::Error;
use std::path::Path;
pub use teeka_store::HashCheck as FileState;
use teeka_store::handle::Root;
use teeka_store::{Channel, ProposalId, Store};

/// What `teeka status` shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// Open proposals with their intents, oldest first.
    pub proposals: Vec<(ProposalId, String)>,
    /// Tracked files that are not the approved text on disk.
    pub files: Vec<(String, FileState)>,
}

/// `teeka status`: open proposals, and every tracked file whose bytes on
/// disk are not the approved text.
pub fn status(workspace: &Path) -> Result<Status, Error> {
    let store = Store::open(workspace)?;
    let mut proposals = Vec::new();
    for p in store.proposals()? {
        let intent = store.proposal(p)?.intent;
        proposals.push((p, intent));
    }
    let mut files = Vec::new();
    for path in store.tracked()? {
        match store.check(&path).map_err(|e| Error::from(e).at(&path))? {
            FileState::Clean => {}
            state => files.push((path, state)),
        }
    }
    Ok(Status { proposals, files })
}

/// `teeka approve P`: approve proposal `p`, then write each file it
/// changes as the approved text, read-only, and record its hash. Returns
/// the files written.
///
/// Every file is written beside its place before the proposal is
/// approved, and moved into place after, so a failed write approves
/// nothing.
///
/// Refuses, changing nothing, if one of those files was changed outside
/// teeka, is new to teeka but already on disk, or sits under a symlink
/// (which could point outside the workspace). A file changed while
/// approve runs is left as it is, and the error says so.
pub fn approve(workspace: &Path, p: ProposalId) -> Result<Vec<String>, Error> {
    let mut store = Store::open(workspace)?;
    // The folder the store opened, not the path again: what is checked
    // and what is written are in one folder.
    let files = store.files().try_clone().map_err(|e| e.to_string())?;
    let paths = store.changed_paths(p)?;
    let tracked = store.tracked()?;
    // Every problem at once, so one run names all there is to fix.
    let mut problems = Vec::new();
    // Whether one is a tracked file changed outside teeka, which status
    // lists; a new file already on disk is not one.
    let mut overwrites = false;
    // Each file as checked, to see it is still so just before it is
    // replaced.
    let mut checked = std::collections::HashMap::new();
    for path in &paths {
        // Read without following a symlink, here or on the way.
        let now = files.read(path).map_err(|e| format!("{path}: {e}"))?;
        let on_disk = files
            .metadata(path)
            .map_err(|e| format!("{path}: {e}"))?
            .is_some();
        checked.insert(path, now);
        let ok = if tracked.contains(path) {
            let ok = matches!(
                store.check(path).map_err(|e| Error::from(e).at(path))?,
                FileState::Clean | FileState::Unbaked | FileState::Missing
            );
            overwrites |= !ok;
            ok
        } else {
            !on_disk
        };
        if !ok {
            problems.push(format!(
                "{path} on disk is not what teeka wrote; approving would overwrite it"
            ));
        }
        let tmp = temp_path(path);
        if files.metadata(&tmp).map_err(|e| e.to_string())?.is_some() {
            problems.push(in_the_way(workspace, &tmp));
        }
    }
    if !problems.is_empty() {
        let e = Error::refused(problems.join("\n"));
        return Err(match overwrites {
            true => e.next("teeka status"),
            false => e,
        });
    }
    // Every text first, so a failure here stages nothing.
    let mut texts = Vec::new();
    for path in &paths {
        let text = store
            .render(path, Channel::Proposal(p))
            .map_err(|e| Error::from(e).at(path))?
            .text();
        texts.push((path, text));
    }
    // A failed approve takes away its temps and the folders it made for
    // them (only those, deepest first, and only if still empty).
    let undo = |staged: &[(&String, String, String)], made: &[String]| {
        for (_, tmp, _) in staged {
            remove_temp(&files, tmp);
        }
        let mut made = made.to_vec();
        made.sort_by_key(|f| std::cmp::Reverse(f.matches('/').count()));
        for folder in &made {
            let _ = files.remove_empty_dir(folder);
        }
    };
    // Write every file next to its place first, so a failed write leaves
    // the proposal open and nothing approved.
    let mut staged: Vec<(&String, String, String)> = Vec::new();
    let mut made = Vec::new();
    for (path, text) in texts {
        let tmp = temp_path(path);
        match create_read_only(&files, workspace, &tmp, text.as_bytes()) {
            Ok(folders) => made.extend(folders),
            Err(e) => {
                undo(&staged, &made);
                return Err(Error::from(e).at(path));
            }
        }
        staged.push((path, tmp, text));
    }
    match store.approve(p) {
        Ok(_) => {}
        // Approved all the same: its files are written by `teeka write`.
        Err(e @ teeka_store::Error::Approved(..)) => {
            undo(&staged, &made);
            return Err(
                Error::refused(format!("{e}; run `teeka write` to write its files"))
                    .next("teeka write"),
            );
        }
        Err(e) => {
            undo(&staged, &made);
            return Err(e.into());
        }
    }
    // Flags whose lines this approval changed close now, for good.
    let closed = crate::flag::close_broken(&store);
    let mut finish = || -> Result<(), String> {
        for (path, tmp, text) in &staged {
            let approved = store
                .render(path, Channel::Main)
                .map_err(|e| format!("{path}: {e}"))?
                .text();
            if approved != *text {
                return Err(format!("{path}: approved text differs from the proposal's"));
            }
            // Changed since it was checked: keep that edit, not ours.
            if files.read(path).ok().as_ref() != Some(&checked[path]) {
                return Err(format!(
                    "{path} changed outside teeka during approve; left as it is"
                ));
            }
            files
                .rename(tmp, path)
                .map_err(|e| format!("{path}: {e}"))?;
            store.baked(path).map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(())
    };
    if let Err(e) = finish() {
        // Temp files left behind would block the next approve.
        undo(&staged, &made);
        return Err(Error::refused(format!(
            "{e}; {p} is approved: run `teeka write` to write the rest"
        ))
        .next("teeka write"));
    }
    closed.map_err(|e| {
        Error::from(format!(
            "{p} is approved and written, but its flags could not be closed: {}",
            e.message
        ))
    })?;
    Ok(paths)
}

/// `teeka deny P`: close proposal `p` without approving it. Nothing is
/// written; the files it added are free for another proposal.
pub fn deny(workspace: &Path, p: ProposalId) -> Result<(), Error> {
    let mut store = Store::open(workspace)?;
    Ok(store.deny(p)?)
}

/// `teeka write`: write every approved file that is not on disk yet, or
/// is still what teeka wrote before a newer approval, and record the hash
/// of one that holds the approved text but has none recorded (all after
/// an approve that stopped partway). Any other file changed outside teeka
/// is left alone; `teeka status` shows it. Returns the files written. A
/// file that cannot be written is reported after the rest are written.
pub fn write(workspace: &Path) -> Result<Vec<String>, Error> {
    let mut store = Store::open(workspace)?;
    // The folder the store opened, not the path again: what is checked
    // and what is written are in one folder.
    let files = store.files().try_clone().map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    // A file that cannot be written does not stop the rest: every failure
    // is reported at the end.
    let mut failed = Vec::new();
    for path in store.tracked()? {
        match write_one(&mut store, &files, workspace, &path) {
            Ok(true) => written.push(path),
            Ok(false) => {}
            Err(e) => failed.push(format!("{path}: {e}")),
        }
    }
    if failed.is_empty() {
        return Ok(written);
    }
    Err(Error::from(format!(
        "wrote {}; could not write {}:\n{}",
        count_files(written.len()),
        failed.len(),
        failed.join("\n")
    )))
}

/// Write `path` if it needs it; `false` if it is clean or changed outside
/// teeka.
fn write_one(
    store: &mut Store,
    files: &Root,
    workspace: &Path,
    path: &str,
) -> Result<bool, String> {
    let state = store.check(path).map_err(|e| e.to_string())?;
    if state == FileState::Clean {
        return Ok(false);
    }
    let text = store
        .render(path, Channel::Main)
        .map_err(|e| e.to_string())?
        .text();
    let before = files.read(path).map_err(|e| e.to_string())?;
    // A changed file is left alone, unless it is the approved text: an
    // approve that stopped after moving it into place, before recording
    // its hash.
    if state == FileState::External && before.as_deref() != Some(text.as_bytes()) {
        return Ok(false);
    }
    let tmp = temp_path(path);
    create_read_only(files, workspace, &tmp, text.as_bytes())?;
    // Saved since it was checked: keep that save, not ours.
    if files.read(path).ok().as_ref() != Some(&before) {
        remove_temp(files, &tmp);
        return Err("changed outside teeka during write; left as it is".into());
    }
    if let Err(e) = files.rename(&tmp, path) {
        remove_temp(files, &tmp);
        return Err(e.to_string());
    }
    store.baked(path).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Where a file is written before it is moved into place: beside it, under
/// a `.teeka` name, which is never a document's. A name too long to take
/// the prefix (most file systems allow 255 bytes) is replaced by its hash.
fn temp_path(path: &str) -> String {
    let (dir, base) = match path.rsplit_once('/') {
        Some((dir, base)) => (format!("{dir}/"), base),
        None => (String::new(), path),
    };
    let prefix = ".teeka-new.";
    if base.len() + prefix.len() > 255 {
        let hash = blake3::hash(base.as_bytes()).to_hex();
        format!("{dir}{prefix}{}", &hash.as_str()[..32])
    } else {
        format!("{dir}{prefix}{base}")
    }
}

fn in_the_way(workspace: &Path, tmp: &str) -> String {
    format!(
        "{} is in the way (perhaps left by an interrupted teeka run); \
         remove it and run again",
        workspace.join(tmp).display()
    )
}

/// Create `tmp` with `bytes`, synced and read-only, so edits go through
/// teeka. Refuses if anything is already there, a symlink included, and
/// names it: it may be left by a killed run, but teeka does not delete what
/// it did not create.
fn create_read_only(
    files: &Root,
    workspace: &Path,
    tmp: &str,
    bytes: &[u8],
) -> Result<Vec<String>, String> {
    files.create_new(tmp, bytes, true).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            in_the_way(workspace, tmp)
        } else {
            format!("{}: {e}", workspace.join(tmp).display())
        }
    })
}

/// Remove a temp file teeka wrote, read-only, ignoring any failure.
fn remove_temp(files: &Root, tmp: &str) {
    let _ = files.remove_file(tmp);
}

/// Whether a command may make the folder it runs in a new workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// It writes a proposal or a setting: the first one makes the folder
    /// a workspace.
    Allowed,
    /// It reads or acts on what a workspace already holds.
    Refused,
}

/// Check that a command can run in `dir` before it opens the store, which
/// would make `dir` a workspace. A folder inside another workspace is
/// refused, naming the workspace to run from: run there, the command would
/// see an empty workspace of its own and report all in order. A folder
/// that is no workspace is refused too, unless `start` allows making one.
///
/// A folder above is a workspace if its `.teeka/` holds anything, so a
/// stray empty `.teeka/` does not lock every folder below it.
pub fn locate(dir: &Path, start: Start) -> Result<(), Error> {
    let store = |d: &Path| d.join(teeka_store::STORE_DIR);
    let is_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    // A `.teeka/` that cannot be listed counts as a store: guessing it
    // empty would let a second workspace start inside the first.
    let holds_store = |d: &Path| {
        is_dir(&store(d))
            && std::fs::read_dir(store(d)).map_or(true, |mut entries| entries.next().is_some())
    };
    if let Ok(m) = std::fs::symlink_metadata(store(dir))
        && !m.is_dir()
    {
        return Err(Error::refused(
            ".teeka is not a folder (a file or a symlink); teeka keeps its store \
             in a .teeka/ folder of the workspace itself",
        ));
    }
    let here = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Some(above) = here.ancestors().skip(1).find(|a| holds_store(a)) {
        return Err(Error::refused(format!(
            "this folder is inside the teeka workspace {0}; run teeka from there \
             (if {0} is not a workspace, remove its .teeka/)",
            above.display()
        ))
        .next(format!("cd {}", shell_quoted(&above.display().to_string()))));
    }
    if is_dir(&store(dir)) {
        return Ok(());
    }
    match start {
        Start::Allowed => Ok(()),
        Start::Refused => Err(Error::not_found(
            "no teeka workspace here: this folder has no .teeka/",
        )
        .next("teeka import plan SOURCE --into DIR")),
    }
}

/// `s` as one shell word: as is if it is plain, else in single quotes.
fn shell_quoted(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// `n` files, as a person would write it.
pub fn count_files(n: usize) -> String {
    match n {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    }
}
