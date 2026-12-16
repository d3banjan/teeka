//! `teeka edit`: a person's edit, through teeka. The file's text as the
//! proposal would leave it is copied to a writable file under
//! `.teeka/pending/`, opened in the editor, and whatever is saved there
//! is staged on the proposal when the editor exits, the way `crontab -e`
//! works. Approved files stay read-only: nothing here writes them.

use crate::error::Error;
use std::path::Path;
use teeka_store::{Channel, ProposalId, Store};

/// Which proposal an edit goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    /// A new proposal with this intent, opened only if the edit changes
    /// something.
    New(&'a str),
    /// An open proposal.
    Open(ProposalId),
}

/// What an edit did to its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Saved as it was, or the editor failed: nothing was staged.
    Unchanged,
    /// A file teeka has, with new text.
    Changed,
    /// A file teeka did not have.
    Added,
}

/// What `teeka edit` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edited {
    /// The proposal the edit went to; `None` when nothing was staged on a
    /// new one, so none was opened.
    pub proposal: Option<ProposalId>,
    /// The file, as teeka names it.
    pub path: String,
    pub outcome: Outcome,
}

/// `teeka edit`: see the module docs. `editor` is given the copy's path
/// and returns once the person is done; an error from it stages nothing.
///
/// Refused before the editor opens: an empty intent, a proposal that is
/// not open, a path teeka cannot hold or add, and a copy left in the way
/// by an earlier run (teeka never overwrites it: it may hold someone's
/// work). A save that cannot be staged is kept, and the error names it.
pub fn edit(
    workspace: &Path,
    target: Target,
    path: &str,
    editor: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Edited, Error> {
    let mut rel = path;
    while let Some(rest) = rel.strip_prefix("./") {
        rel = rest;
    }
    let path = teeka_store::canonical(rel);
    let mut store = Store::open(workspace)?;
    let at = match target {
        Target::New(intent) if intent.trim().is_empty() => {
            return Err(Error::usage("an intent is required: say why with -m"));
        }
        Target::New(_) => Channel::Main,
        Target::Open(p) => {
            store.proposal(p)?;
            Channel::Proposal(p)
        }
    };
    teeka_store::check_path(&path)?;
    // The files the edit can change: those approved, and those the
    // proposal adds. Anything else is a file to add (a folder is refused
    // as one).
    let mut known = store.tracked()?;
    if let Target::Open(p) = target {
        known.extend(store.changed_paths(p)?);
    }
    // The text the edit starts from; `None` for a file to add.
    let before = if known.contains(&path) {
        let r = store.render(&path, at).map_err(|e| match (target, e) {
            (Target::Open(p), teeka_store::Error::NotTracked(_)) => Error::refused(format!(
                "{path} was approved after {p} was opened, so {p} does not have it; \
                 edit it on a new proposal (-m)"
            )),
            (_, e) => Error::from(e).at(&path),
        })?;
        Some(r.text())
    } else {
        match target {
            Target::New(_) => store.check_new_files(&[&path]),
            Target::Open(p) => store.check_new_files_on(p, &[&path]),
        }?;
        None
    };
    let start = before.as_deref().unwrap_or("");

    let files = store.files().try_clone().map_err(|e| e.to_string())?;
    let folder = match target {
        Target::New(_) => "new".to_string(),
        Target::Open(p) => p.to_string(),
    };
    let top = format!(".teeka/pending/{folder}");
    let copy = format!("{top}/{path}");
    // What to do with a copy teeka keeps, which no command picks up yet.
    let kept = format!(
        "your text is kept in {copy}: copy out what you need, remove it, \
         and run teeka edit again"
    );
    files
        .create_new(&copy, start.as_bytes(), false)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Error::refused(format!(
                "{copy} is in the way: another teeka edit of {path} is open, or \
                 an earlier one kept it there; if it holds text you need, copy \
                 it out, then remove it and run again"
            )),
            _ => Error::from(format!("{copy}: {e}")),
        })?;
    // Takes the copy away, and the folders between it and `.teeka/pending`
    // (which stays) that are left empty. Another edit may make one of
    // them again at once; at worst it fails before its editor opens.
    let discard = || {
        let _ = files.remove_file(&copy);
        let mut dir = copy.as_str();
        while let Some((parent, _)) = dir.rsplit_once('/') {
            if parent == ".teeka/pending" {
                break;
            }
            let _ = files.remove_empty_dir(parent);
            dir = parent;
        }
    };
    // The copy as the editor left it; `None` if it is gone.
    let read_back = || -> Result<Option<Vec<u8>>, String> {
        files
            .read(&copy)
            .map_err(|e| format!("{copy}: {e}; nothing staged, {kept}"))
    };

    if let Err(e) = editor(&workspace.join(&copy)) {
        // A crashed editor may have saved first: keep what differs.
        return Err(match read_back() {
            Ok(Some(saved)) if saved != start.as_bytes() => {
                format!("{e}; nothing staged, {kept}")
            }
            Ok(_) => {
                discard();
                format!("{e}; nothing staged")
            }
            Err(read) => format!("{e}; {read}"),
        }
        .into());
    }
    let Some(saved) = read_back()? else {
        discard();
        return Err(format!("{copy} is gone; nothing staged").into());
    };
    let Ok(text) = String::from_utf8(saved) else {
        return Err(format!("{copy} is not UTF-8 text; nothing staged, {kept}").into());
    };
    if text == start {
        discard();
        return Ok(Edited {
            proposal: match target {
                Target::New(_) => None,
                Target::Open(p) => Some(p),
            },
            path,
            outcome: Outcome::Unchanged,
        });
    }

    let file = [(path.as_str(), text.as_str())];
    let (new, edits) = match before {
        Some(_) => (&[][..], &file[..]),
        None => (&file[..], &[][..]),
    };
    let staged = match target {
        Target::New(intent) => {
            stage_new_proposal(&mut store, intent, &path, before.as_deref(), new, edits)
        }
        Target::Open(p) => store
            .stage_files(p, new, edits)
            .map(|_| p)
            .map_err(Error::from),
    };
    match staged {
        Ok(p) => {
            discard();
            Ok(Edited {
                proposal: Some(p),
                path,
                outcome: match before {
                    Some(_) => Outcome::Changed,
                    None => Outcome::Added,
                },
            })
        }
        // Its class stays: a proposal denied meanwhile is still not found.
        Err(e) => Err(Error {
            message: format!("{path}: {}; nothing staged, {kept}", e.message),
            ..e
        }),
    }
}

/// Open a proposal with `intent` and stage the edit on it. The proposal
/// forks `main` as it is now; if `path` there is no longer `before`
/// (another proposal changing it was approved while the editor was
/// open), staging the saved text would quietly undo that change, so it
/// is refused. A proposal that ends up with nothing staged is denied.
fn stage_new_proposal(
    store: &mut Store,
    intent: &str,
    path: &str,
    before: Option<&str>,
    new: &[(&str, &str)],
    edits: &[(&str, &str)],
) -> Result<ProposalId, Error> {
    let p = store.open_proposal(intent)?;
    let result = match before {
        Some(before) => match store.render(path, Channel::Proposal(p)) {
            Ok(r) if r.text() == before => Ok(()),
            Ok(_) => Err(Error::refused(
                "a proposal changing it was approved while you edited; \
                 staging your text would undo that change",
            )),
            Err(e) => Err(e.into()),
        },
        None => Ok(()),
    }
    .and_then(|()| Ok(store.stage_files(p, new, edits).map(|_| ())?));
    match result {
        Ok(()) => Ok(p),
        Err(e) => Err(match store.deny(p) {
            Ok(()) => e,
            Err(d) => Error::from(format!(
                "{e}; and {p} could not be denied ({d}): run teeka deny {p}"
            ))
            .next(format!("teeka deny {p}")),
        }),
    }
}

/// Run the person's editor on `file` and wait for it: `$VISUAL`, else
/// `$EDITOR`, else `vi`, through `sh` so a value with arguments
/// (`code --wait`) works, as git runs it. A non-zero exit is an error.
pub fn system_editor(file: &Path) -> Result<(), String> {
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|e| !e.trim().is_empty())
        .unwrap_or_else(|| "vi".into());
    let mut command = std::process::Command::new("sh");
    command
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("teeka-edit")
        .arg(file);
    // Ctrl-C goes to the editor, which decides what it means; teeka waits
    // for it instead of dying and leaving it writing to a copy no one
    // reads. As git does, teeka ignores SIGINT and SIGQUIT meanwhile.
    // Ignored before the editor starts, so no Ctrl-C can reach teeka
    // first; the editor gets them as teeka got them (an inherited ignore,
    // as under nohup, stays).
    let quiet = Quiet::new();
    quiet.restore_in(&mut command);
    let status = command
        .status()
        .map_err(|e| format!("could not run {editor}: {e}"))?;
    drop(quiet);
    if status.success() {
        Ok(())
    } else {
        Err(format!("{editor} exited with {status}"))
    }
}

/// SIGINT and SIGQUIT ignored in this process while it lives, and put
/// back as they were when it drops.
struct Quiet {
    #[cfg(unix)]
    was: [libc::sighandler_t; 2],
}

impl Quiet {
    fn new() -> Quiet {
        #[cfg(unix)]
        // SAFETY: `signal` with SIG_IGN only changes this process's
        // dispositions; the old ones are kept and put back on drop.
        unsafe {
            Quiet {
                was: [
                    libc::signal(libc::SIGINT, libc::SIG_IGN),
                    libc::signal(libc::SIGQUIT, libc::SIG_IGN),
                ],
            }
        }
        #[cfg(not(unix))]
        Quiet {}
    }

    /// Make `command`'s child start with SIGINT and SIGQUIT as they were
    /// before this ignored them: an ignored signal stays ignored across
    /// `exec`, so without this the editor could not be interrupted.
    fn restore_in(&self, command: &mut std::process::Command) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let was = self.was;
            // SAFETY: only `signal`, which is async-signal-safe, runs
            // between fork and exec.
            unsafe {
                command.pre_exec(move || {
                    libc::signal(libc::SIGINT, was[0]);
                    libc::signal(libc::SIGQUIT, was[1]);
                    Ok(())
                });
            }
        }
        #[cfg(not(unix))]
        let _ = command;
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: puts back the dispositions `new` replaced.
        unsafe {
            libc::signal(libc::SIGINT, self.was[0]);
            libc::signal(libc::SIGQUIT, self.was[1]);
        }
    }
}
