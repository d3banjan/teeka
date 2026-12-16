//! `teeka settings`: read and change the workspace's settings through
//! its change log (see [`teeka_settings`]). Every file access goes
//! through a workspace handle that never follows a symlink.

use crate::error::Error;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};
use teeka_settings::{Change, LOG_PATH, Log};
use teeka_store::handle::Root;

/// The workspace's settings log; empty when there is none yet. Reading
/// creates nothing.
pub fn read(workspace: &Path) -> Result<Log, Error> {
    let text = match Root::open(workspace) {
        Ok(root) => {
            // A newer teeka's settings may mean something else.
            teeka_store::upgrade_format(&root, false)?;
            root.read_to_string(LOG_PATH)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
    .map_err(|e| format!("{}: {e}", workspace.join(LOG_PATH).display()))?;
    Ok(Log::parse(text.as_deref().unwrap_or(""))?)
}

/// Held while a change is read, checked and written, so two teeka runs
/// can't both read the same log and each drop the other's line.
const LOCK_PATH: &str = ".teeka/settings.lock";

/// How long a change waits for another run's lock before giving up.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The settings lock, removed when dropped.
struct Lock<'a>(&'a Root);

impl<'a> Lock<'a> {
    /// Take the lock by creating its file, which must not exist, waiting
    /// up to [`LOCK_WAIT`] for another run to drop it.
    fn take(root: &'a Root, workspace: &Path) -> Result<Lock<'a>, Error> {
        let start = Instant::now();
        loop {
            match root.create_new(LOCK_PATH, b"", false) {
                Ok(_) => return Ok(Lock(root)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if start.elapsed() >= LOCK_WAIT {
                        return Err(Error::refused(format!(
                            "{} is held by another teeka run (or one that was killed); \
                             if none is running, remove it and run again",
                            workspace.join(LOCK_PATH).display()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    return Err(format!("{}: {e}", workspace.join(LOCK_PATH).display()).into());
                }
            }
        }
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        let _ = self.0.remove_file(LOCK_PATH);
    }
}

/// Check `change` against the log and append it, under the settings
/// lock. Its time is taken once the lock is held, so the log's times
/// follow its line order. The file is replaced whole, so a crash leaves
/// either the old log or the new one.
pub fn record(workspace: &Path, change: Change) -> Result<(), Error> {
    let path = workspace.join(LOG_PATH);
    // A change the log as it stands refuses (an unknown key, a value out
    // of range, unsetting what is not set) fails here, as bad usage,
    // before the workspace's .teeka folder or the lock is created. It is
    // checked again under the lock, against the log as it is then.
    read(workspace)?
        .record(change.clone(), "")
        .map_err(Error::usage)?;
    let root = Root::create(workspace).map_err(|e| format!("{}: {e}", workspace.display()))?;
    teeka_store::upgrade_format(&root, true)?;
    let _lock = Lock::take(&root, workspace)?;
    let mut text = root
        .read_to_string(LOG_PATH)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .unwrap_or_default();
    let mut log = Log::parse(&text)?;
    let line = log.record(change, &now()).map_err(Error::usage)?;
    // A last line written without its newline (by hand, or by another
    // tool) stays a line of its own.
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text += &line;
    root.write(LOG_PATH, text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()).into())
}

/// Now, on this machine's clock and in its time zone, as RFC 3339.
fn now() -> String {
    let now = jiff::Zoned::now();
    now.timestamp()
        .display_with_offset(now.offset())
        .to_string()
}
