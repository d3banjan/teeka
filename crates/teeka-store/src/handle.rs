//! File operations relative to one open directory, never through a
//! symlink.
//!
//! Checking a path for symlinks and then opening it by name leaves a gap:
//! another process can swap a checked folder for a symlink in between, and
//! the open follows it. A [`Root`] opens its directory once; every later
//! step walks down from that handle one name at a time, refusing to
//! follow a symlink, and acts on the last name relative to its parent's
//! handle. Nothing can be swapped in between, and nothing reached this way
//! is outside the root.
//!
//! Paths given to a `Root` are relative and `/`-separated, with plain
//! names only (no `.`, `..` or empty parts).

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The error a [`Root`] gives for a symlink on a path: an
/// [`io::Error`] of kind `Other` carrying this, so callers can tell it
/// from other failures with [`symlink_in`].
#[derive(Debug)]
pub struct SymlinkError(pub PathBuf);

impl std::fmt::Display for SymlinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is a symlink", self.0.display())
    }
}

impl std::error::Error for SymlinkError {}

/// The error a [`Root`] gives for something at a path that is not a
/// regular file (a folder, FIFO, socket or device): an [`io::Error`] of
/// kind `InvalidInput` carrying this, found with [`not_a_file_in`].
#[derive(Debug)]
pub struct NotAFileError(pub PathBuf);

impl std::fmt::Display for NotAFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not a regular file", self.0.display())
    }
}

impl std::error::Error for NotAFileError {}

/// The path `e` is about, if it came from a [`Root`] finding something
/// other than a regular file there.
pub fn not_a_file_in(e: &io::Error) -> Option<&Path> {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<NotAFileError>())
        .map(|s| s.0.as_path())
}

/// The symlink `e` is about, if it came from a [`Root`] refusing one.
pub fn symlink_in(e: &io::Error) -> Option<&Path> {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<SymlinkError>())
        .map(|s| s.0.as_path())
}

/// One directory, opened once, that every operation is relative to.
#[derive(Debug)]
pub struct Root {
    dir: Dir,
    path: PathBuf,
}

impl Root {
    /// Open `path`, which must be a directory and not a symlink.
    ///
    /// The last name is opened from its parent's handle without following
    /// a symlink, in one step, so the folder can't be swapped for one
    /// between a check and the open. Folders above it are the user's own
    /// layout and are followed as usual.
    pub fn open(path: &Path) -> io::Result<Root> {
        let dir = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => {
                let parent = match parent.as_os_str().is_empty() {
                    true => Path::new("."),
                    false => parent,
                };
                let above = Dir::open_ambient_dir(parent, ambient_authority())?;
                above
                    .open_dir_nofollow(name)
                    .map_err(|e| match above.symlink_metadata(name) {
                        Ok(m) if m.file_type().is_symlink() => symlink(path.to_path_buf()),
                        _ => e,
                    })?
            }
            // `/`, `.` or a path ending in `..`: a folder already reached,
            // with no name of its own to swap.
            _ => Dir::open_ambient_dir(path, ambient_authority())?,
        };
        Ok(Root {
            dir,
            path: path.to_path_buf(),
        })
    }

    /// Open `path` as [`Root::open`] does, making it and any missing
    /// folders above it first.
    pub fn create(path: &Path) -> io::Result<Root> {
        match Root::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // The folders to make, outermost first, so each is made
                // and its parent synced before the next.
                let mut missing = Vec::new();
                let mut at = path;
                while std::fs::symlink_metadata(at).is_err() {
                    missing.push(at);
                    match at.parent() {
                        Some(parent) if !parent.as_os_str().is_empty() => at = parent,
                        _ => break,
                    }
                }
                for folder in missing.into_iter().rev() {
                    match std::fs::create_dir(folder) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(e),
                    }
                    if let Some(parent) = folder.parent() {
                        let parent = match parent.as_os_str().is_empty() {
                            true => Path::new("."),
                            false => parent,
                        };
                        sync_dir(&Dir::open_ambient_dir(parent, ambient_authority())?)?;
                    }
                }
                Root::open(path)
            }
            opened => opened,
        }
    }

    /// A second handle on the same folder, not reopened by path.
    pub fn try_clone(&self) -> io::Result<Root> {
        Ok(Root {
            dir: self.dir.try_clone()?,
            path: self.path.clone(),
        })
    }

    /// The path the root was opened at, for messages.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The handle of `rel`'s parent folder and `rel`'s last name. With
    /// `create`, missing folders are made; without, a missing one is
    /// `NotFound`.
    fn parent<'a>(&self, rel: &'a str, create: bool) -> io::Result<(Dir, &'a str)> {
        self.parent_making(rel, create)
            .map(|(dir, name, _)| (dir, name))
    }

    /// [`Root::parent`], also naming the folders this call made, outermost
    /// first: not those another process made in the meantime.
    fn parent_making<'a>(
        &self,
        rel: &'a str,
        create: bool,
    ) -> io::Result<(Dir, &'a str, Vec<String>)> {
        let mut parts: Vec<&str> = rel.split('/').collect();
        let name = parts.pop().unwrap_or_default();
        if name.is_empty()
            || parts
                .iter()
                .chain([&name])
                // `\` separates folders on Windows; refused everywhere so a
                // part is always one name.
                .any(|p| matches!(*p, "" | "." | "..") || p.contains('\\'))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a plain relative path: {rel}"),
            ));
        }
        let mut dir = self.dir.try_clone()?;
        let mut at = String::new();
        let mut made = Vec::new();
        for part in parts {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(part);
            dir = match dir.open_dir_nofollow(part) {
                Ok(next) => next,
                Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
                    match dir.create_dir(part) {
                        Ok(()) => made.push(at.clone()),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => {
                            self.unmake(&made);
                            return Err(e);
                        }
                    }
                    let opened = sync_dir(&dir).and_then(|()| {
                        dir.open_dir_nofollow(part)
                            .map_err(|e| self.label(&dir, part, &at, e))
                    });
                    match opened {
                        Ok(next) => next,
                        Err(e) => {
                            self.unmake(&made);
                            return Err(e);
                        }
                    }
                }
                Err(e) => {
                    self.unmake(&made);
                    return Err(self.label(&dir, part, &at, e));
                }
            };
        }
        Ok((dir, name, made))
    }

    /// `e` as a [`SymlinkError`] if `name` in `dir` is a symlink.
    fn label(&self, dir: &Dir, name: &str, at: &str, e: io::Error) -> io::Error {
        match dir.symlink_metadata(name) {
            Ok(m) if m.file_type().is_symlink() => symlink(self.path.join(at)),
            _ => e,
        }
    }

    /// What is at `rel`, without following a symlink; `None` if nothing
    /// is.
    pub fn metadata(&self, rel: &str) -> io::Result<Option<Metadata>> {
        let (dir, name) = match self.parent(rel, false) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        match dir.symlink_metadata(name) {
            Ok(m) => Ok(Some(m)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The bytes of the file at `rel`; `None` if there is none. A symlink
    /// there, or on the way, is an error, never followed.
    pub fn read(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        let (dir, name) = match self.parent(rel, false) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // Checked before opening for a clear error; the open itself does
        // not block on a FIFO swapped in since, and the type is checked
        // again on what was opened.
        match dir.symlink_metadata(name) {
            Ok(m) if m.file_type().is_symlink() => return Err(symlink(self.path.join(rel))),
            Ok(m) if !m.is_file() => return Err(not_a_file(&self.path.join(rel))),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = match dir.open_with(name, &options) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(self.label(&dir, name, rel, e)),
        };
        if !file.metadata()?.is_file() {
            return Err(not_a_file(&self.path.join(rel)));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    /// The text of the file at `rel`, as [`Root::read`].
    pub fn read_to_string(&self, rel: &str) -> io::Result<Option<String>> {
        self.read(rel)?
            .map(|b| {
                String::from_utf8(b).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
            })
            .transpose()
    }

    /// Make the folder at `rel` and any missing above it, each synced into
    /// its parent.
    pub fn create_dir_all(&self, rel: &str) -> io::Result<()> {
        let (dir, name, made) = self.parent_making(rel, true)?;
        match dir.create_dir(name) {
            Ok(()) => sync_dir(&dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                // There already: fine if it is a folder, never a symlink.
                dir.open_dir_nofollow(name)
                    .map(drop)
                    .map_err(|e| self.label(&dir, name, rel, e))
            }
            Err(e) => {
                self.unmake(&made);
                Err(e)
            }
        }
    }

    /// Create the file at `rel`, which must not exist, with `bytes`,
    /// synced to disk, and read-only if asked. Missing folders are made;
    /// returns those, outermost first, so a caller can take them away
    /// again.
    pub fn create_new(&self, rel: &str, bytes: &[u8], read_only: bool) -> io::Result<Vec<String>> {
        let (dir, name, made) = self.parent_making(rel, true)?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut file = match dir.open_with(name, &options) {
            Ok(file) => file,
            Err(e) => {
                self.unmake(&made);
                return Err(self.label(&dir, name, rel, e));
            }
        };
        let written = (|| {
            file.write_all(bytes)?;
            if read_only {
                let mut perms = file.metadata()?.permissions();
                perms.set_readonly(true);
                file.set_permissions(perms)?;
            }
            file.sync_all()
        })();
        if let Err(e) = written {
            drop(file);
            let _ = self.remove_file(rel);
            self.unmake(&made);
            return Err(e);
        }
        sync_dir(&dir)?;
        Ok(made)
    }

    /// Take away the folders a call made (outermost first, as
    /// [`Root::parent_making`] names them) after it failed, if empty.
    fn unmake(&self, made: &[String]) {
        for folder in made.iter().rev() {
            let _ = self.remove_empty_dir(folder);
        }
    }

    /// Replace the file at `rel` with `bytes` so that a crash or power loss
    /// leaves either the old file or the new one: written and synced beside
    /// it under a `.teeka-tmp.` name (never a document's), renamed over it,
    /// and the folder synced. Missing folders are made.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> io::Result<()> {
        let (dir, name, made) = self.parent_making(rel, true)?;
        // A name too long to take the prefix (most file systems allow 255
        // bytes) is replaced by its hash.
        let tmp = if name.len() + ".teeka-tmp.".len() > 255 {
            let hash = blake3::hash(name.as_bytes()).to_hex();
            format!(".teeka-tmp.{}", &hash.as_str()[..32])
        } else {
            format!(".teeka-tmp.{name}")
        };
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create(true)
            .truncate(true)
            .follow(FollowSymlinks::No);
        let tmp_rel = match rel.rsplit_once('/') {
            Some((folder, _)) => format!("{folder}/{tmp}"),
            None => tmp.clone(),
        };
        let mut file = match dir.open_with(&tmp, &options) {
            Ok(file) => file,
            Err(e) => {
                self.unmake(&made);
                return Err(self.label(&dir, &tmp, &tmp_rel, e));
            }
        };
        let written = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            dir.rename(&tmp, &dir, name)
        })();
        drop(file);
        if let Err(e) = written {
            let _ = dir.remove_file(&tmp);
            self.unmake(&made);
            return Err(e);
        }
        sync_dir(&dir)
    }

    /// Move the file at `from` over `to`, which may exist, in a folder that
    /// already does. On Windows a read-only file at `to` is made writable
    /// first, or the rename fails.
    pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (from_dir, from_name) = self.parent(from, false)?;
        // The target's folder must exist: a rename that fails makes none.
        let (to_dir, to_name) = self.parent(to, false)?;
        replaceable(&to_dir, to_name)?;
        from_dir.rename(from_name, &to_dir, to_name)?;
        sync_dir(&to_dir)
    }

    /// Remove the file at `rel`; read-only files too, on every system.
    pub fn remove_file(&self, rel: &str) -> io::Result<()> {
        let (dir, name) = self.parent(rel, false)?;
        replaceable(&dir, name)?;
        dir.remove_file(name)?;
        sync_dir(&dir)
    }

    /// Remove the folder at `rel` if it is empty; a folder with anything
    /// in it, or none there, is left as it is.
    pub fn remove_empty_dir(&self, rel: &str) -> io::Result<()> {
        let (dir, name) = match self.parent(rel, false) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        match dir.symlink_metadata(name) {
            Ok(m) if m.is_dir() => {}
            _ => return Ok(()),
        }
        match dir.remove_dir(name) {
            Ok(()) => sync_dir(&dir),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Remove the folder at `rel` and everything in it; nothing there is
    /// fine. A symlink at `rel` or on the way to it is an error and stays;
    /// a symlink inside is removed, never followed. Walked here rather
    /// than with cap-std's `remove_dir_all`, which on Windows deletes by
    /// absolute path.
    pub fn remove_dir_all(&self, rel: &str) -> io::Result<()> {
        let (dir, name) = match self.parent(rel, false) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        match dir.symlink_metadata(name) {
            Ok(m) if m.file_type().is_symlink() => return Err(symlink(self.path.join(rel))),
            Ok(m) if !m.is_dir() => {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!("{} is not a folder", self.path.join(rel).display()),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        remove_tree(&dir, name.as_ref()).map_err(|e| self.label(&dir, name, rel, e))?;
        sync_dir(&dir)
    }

    /// The names in the folder at `rel` (`""` for the root itself); empty
    /// if there is no such folder.
    pub fn names(&self, rel: &str) -> io::Result<Vec<String>> {
        let mut names: Vec<String> = self
            .raw_names(rel, false)?
            .into_iter()
            .map(|n| n.to_string_lossy().into_owned())
            .collect();
        names.sort();
        Ok(names)
    }

    /// [`Root::names`], split into the names that are UTF-8 and, shown
    /// with replacement characters, the ones that are not: those cannot
    /// be read back by name, so a caller that must see every file refuses
    /// them instead of skipping them. A folder that is not there is an
    /// error here, not an empty list, for the same reason.
    pub fn utf8_names(&self, rel: &str) -> io::Result<(Vec<String>, Vec<String>)> {
        let mut names = Vec::new();
        let mut not_utf8 = Vec::new();
        for name in self.raw_names(rel, true)? {
            match name.into_string() {
                Ok(name) => names.push(name),
                Err(name) => not_utf8.push(name.to_string_lossy().into_owned()),
            }
        }
        names.sort();
        not_utf8.sort();
        Ok((names, not_utf8))
    }

    fn raw_names(&self, rel: &str, must_exist: bool) -> io::Result<Vec<std::ffi::OsString>> {
        let dir = if rel.is_empty() {
            self.dir.try_clone()?
        } else {
            match self.parent(&format!("{rel}/x"), false) {
                Ok((dir, _)) => dir,
                Err(e) if e.kind() == io::ErrorKind::NotFound && !must_exist => {
                    return Ok(Vec::new());
                }
                Err(e) => return Err(e),
            }
        };
        let mut names = Vec::new();
        for entry in dir.entries()? {
            names.push(entry?.file_name());
        }
        Ok(names)
    }
}

fn not_a_file(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        NotAFileError(path.to_path_buf()),
    )
}

/// Remove the folder `name` in `dir` and everything in it, each entry
/// relative to its own folder's handle. A folder swapped for a symlink
/// is refused by the no-follow open; a symlink inside is unlinked.
fn remove_tree(dir: &Dir, name: &std::ffi::OsStr) -> io::Result<()> {
    let sub = match dir.open_dir_nofollow(name) {
        Ok(sub) => sub,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in sub.entries()? {
        let entry = entry?;
        let child = entry.file_name();
        // The entry's own type: a symlink is never taken for a folder.
        if entry.file_type()?.is_dir() {
            remove_tree(&sub, &child)?;
        } else {
            sub.remove_file_or_symlink(&child)?;
        }
    }
    drop(sub);
    match dir.remove_dir(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

fn symlink(path: PathBuf) -> io::Error {
    io::Error::other(SymlinkError(path))
}

/// Flush `dir`'s entries to disk where the system can open a directory
/// as a file; on Windows the file's own sync covers it.
fn sync_dir(dir: &Dir) -> io::Result<()> {
    // Opened afresh: a handle from a walk is a path handle, which cannot
    // be synced.
    #[cfg(unix)]
    dir.open(".")?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// On Windows, clear the read-only flag on `name` in `dir` so it can be
/// replaced or removed; elsewhere the folder's permissions decide that.
fn replaceable(dir: &Dir, name: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        // Opening a read-only file for writing is refused on Windows, so
        // the flag is changed through the folder, after making sure the
        // name is a plain file and not a symlink.
        let meta = match dir.symlink_metadata(name) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if meta.is_file() && meta.permissions().readonly() {
            let mut perms = meta.permissions();
            perms.set_readonly(false);
            dir.set_permissions(name, perms)?;
        }
    }
    #[cfg(not(windows))]
    let _ = (dir, name);
    Ok(())
}
