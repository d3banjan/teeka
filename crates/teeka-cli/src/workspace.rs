//! `teeka approve`, `teeka write` and `teeka status`: the verbs import
//! needs besides its own. Approved files are written here, read-only; the
//! store never writes them.

use std::path::{Path, PathBuf};
pub use teeka_store::HashCheck as FileState;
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
pub fn status(workspace: &Path) -> Result<Status, String> {
    let store = Store::open(workspace).map_err(|e| e.to_string())?;
    let mut proposals = Vec::new();
    for p in store.proposals().map_err(|e| e.to_string())? {
        let intent = store.proposal(p).map_err(|e| e.to_string())?.intent;
        proposals.push((p, intent));
    }
    let mut files = Vec::new();
    for path in store.tracked().map_err(|e| e.to_string())? {
        match store.check(&path).map_err(|e| format!("{path}: {e}"))? {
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
pub fn approve(workspace: &Path, p: ProposalId) -> Result<Vec<String>, String> {
    let mut store = Store::open(workspace).map_err(|e| e.to_string())?;
    let paths = store.changed_paths(p).map_err(|e| e.to_string())?;
    let tracked = store.tracked().map_err(|e| e.to_string())?;
    // Every problem at once, so one run names all there is to fix.
    let mut problems = Vec::new();
    // Each file as checked, to see it is still so just before it is
    // replaced.
    let mut checked = std::collections::HashMap::new();
    for path in &paths {
        crate::import::no_symlinks(workspace, Path::new(path))?;
        checked.insert(
            path,
            bytes(&workspace.join(path)).map_err(|e| format!("{path}: {e}"))?,
        );
        let on_disk = workspace.join(path).exists();
        let ok = if tracked.contains(path) {
            matches!(
                store.check(path).map_err(|e| format!("{path}: {e}"))?,
                FileState::Clean | FileState::Unbaked | FileState::Missing
            )
        } else {
            !on_disk
        };
        if !ok {
            problems.push(format!(
                "{path} on disk is not what teeka wrote; approving would overwrite it"
            ));
        }
        let tmp = temp_path(&workspace.join(path));
        if std::fs::symlink_metadata(&tmp).is_ok() {
            problems.push(in_the_way(&tmp));
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    // Write every file next to its place first, so a failed write leaves
    // the proposal open and nothing approved.
    let mut staged: Vec<(&String, PathBuf, String)> = Vec::new();
    for path in &paths {
        let text = store
            .render(path, Channel::Proposal(p))
            .map_err(|e| format!("{path}: {e}"))?
            .text();
        let tmp = temp_path(&workspace.join(path));
        if let Err(e) = create_read_only(&tmp, text.as_bytes()) {
            for (_, tmp, _) in &staged {
                remove_temp(tmp);
            }
            return Err(format!("{path}: {e}"));
        }
        staged.push((path, tmp, text));
    }
    if let Err(e) = store.approve(p) {
        for (_, tmp, _) in &staged {
            remove_temp(tmp);
        }
        return Err(e.to_string());
    }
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
            if bytes(&workspace.join(path)).ok().as_ref() != Some(&checked[path]) {
                return Err(format!(
                    "{path} changed outside teeka during approve; left as it is"
                ));
            }
            move_into_place(tmp, &workspace.join(path)).map_err(|e| format!("{path}: {e}"))?;
            store.baked(path).map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(())
    };
    if let Err(e) = finish() {
        // Temp files left behind would block the next approve.
        for (_, tmp, _) in &staged {
            remove_temp(tmp);
        }
        return Err(format!(
            "{e}; {p} is approved: run `teeka write` to write the rest"
        ));
    }
    Ok(paths)
}

/// `teeka deny P`: close proposal `p` without approving it. Nothing is
/// written; the files it added are free for another proposal.
pub fn deny(workspace: &Path, p: ProposalId) -> Result<(), String> {
    let mut store = Store::open(workspace).map_err(|e| e.to_string())?;
    store.deny(p).map_err(|e| e.to_string())
}

/// `teeka write`: write every approved file that is not on disk yet, or
/// is still what teeka wrote before a newer approval, and record the hash
/// of one that holds the approved text but has none recorded (all after
/// an approve that stopped partway). Any other file changed outside teeka
/// is left alone; `teeka status` shows it. Returns the files written. A
/// file that cannot be written is reported after the rest are written.
pub fn write(workspace: &Path) -> Result<Vec<String>, String> {
    let mut store = Store::open(workspace).map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    // A file that cannot be written does not stop the rest: every failure
    // is reported at the end.
    let mut failed = Vec::new();
    for path in store.tracked().map_err(|e| e.to_string())? {
        match write_one(&mut store, workspace, &path) {
            Ok(true) => written.push(path),
            Ok(false) => {}
            Err(e) => failed.push(format!("{path}: {e}")),
        }
    }
    if failed.is_empty() {
        return Ok(written);
    }
    Err(format!(
        "wrote {} files; could not write {}:\n{}",
        written.len(),
        failed.len(),
        failed.join("\n")
    ))
}

/// Write `path` if it needs it; `false` if it is clean or changed outside
/// teeka.
fn write_one(store: &mut Store, workspace: &Path, path: &str) -> Result<bool, String> {
    let state = store.check(path).map_err(|e| e.to_string())?;
    if state == FileState::Clean {
        return Ok(false);
    }
    crate::import::no_symlinks(workspace, Path::new(path))?;
    let text = store
        .render(path, Channel::Main)
        .map_err(|e| e.to_string())?
        .text();
    let file = workspace.join(path);
    let before = bytes(&file).map_err(|e| e.to_string())?;
    // A changed file is left alone, unless it is the approved text: an
    // approve that stopped after moving it into place, before recording
    // its hash.
    if state == FileState::External && before.as_deref() != Some(text.as_bytes()) {
        return Ok(false);
    }
    let tmp = temp_path(&file);
    create_read_only(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
    // Saved since it was checked: keep that save, not ours.
    if bytes(&file).ok().as_ref() != Some(&before) {
        remove_temp(&tmp);
        return Err("changed outside teeka during write; left as it is".into());
    }
    if let Err(e) = move_into_place(&tmp, &file) {
        remove_temp(&tmp);
        return Err(e.to_string());
    }
    store.baked(path).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Where a file is written before it is moved into place: beside it, under
/// a `.teeka` name, which is never a document's. A name too long to take
/// the prefix (most file systems allow 255 bytes) is replaced by its hash.
fn temp_path(file: &Path) -> std::path::PathBuf {
    let base = file.file_name().unwrap_or_default();
    let mut name = std::ffi::OsString::from(".teeka-new.");
    if base.len() + name.len() > 255 {
        let hash = blake3::hash(base.as_encoded_bytes()).to_hex();
        name.push(&hash.as_str()[..32]);
    } else {
        name.push(base);
    }
    file.with_file_name(name)
}

fn in_the_way(file: &Path) -> String {
    format!(
        "{} is in the way (perhaps left by an interrupted teeka run); \
         remove it and run again",
        file.display()
    )
}

/// Create `file` with `bytes` and leave it read-only, so edits go
/// through teeka. Refuses if anything is already at `file`, a symlink
/// included, and names it: it may be left by a killed run, but teeka does
/// not delete what it did not create. Removes what it created if a later
/// step fails.
fn create_read_only(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
    {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(std::io::Error::new(e.kind(), in_the_way(file)));
        }
        Err(e) => return Err(e),
    };
    // Synced, so a crash after the store records it cannot leave an
    // empty or partial file in its place.
    let done = out.write_all(bytes).and_then(|()| {
        let mut perms = out.metadata()?.permissions();
        perms.set_readonly(true);
        out.set_permissions(perms)?;
        out.sync_all()
    });
    if done.is_err() {
        remove_temp(file);
    }
    done
}

/// Let `file`, which teeka wrote read-only, be replaced or removed.
/// Windows refuses both for a read-only file; Unix asks only for a
/// writable directory, so there this does nothing.
fn replaceable(file: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    #[allow(clippy::permissions_set_readonly_false)] // Unix's concern only
    {
        let mut perms = std::fs::symlink_metadata(file)?.permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(file, perms)?;
    }
    #[cfg(not(windows))]
    let _ = file;
    Ok(())
}

/// Remove a temp file teeka wrote, read-only, ignoring any failure.
fn remove_temp(file: &Path) {
    let _ = replaceable(file);
    let _ = std::fs::remove_file(file);
}

/// Rename a synced temp file over `file`, then sync the directory so the
/// rename itself survives a crash before the store records the file.
fn move_into_place(tmp: &Path, file: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(file).is_ok() {
        replaceable(file)?;
    }
    std::fs::rename(tmp, file)?;
    #[cfg(unix)]
    if let Some(dir) = file.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// A file's bytes, or `None` if there is no file: a file that exists but
/// cannot be read is an error, never taken for a missing one.
fn bytes(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
