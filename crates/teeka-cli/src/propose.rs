//! `teeka propose -m INTENT DIR`: open one proposal that brings every file
//! under DIR into the workspace at the same relative path. A file teeka
//! does not track yet is added; a tracked one whose text differs is
//! staged as an edit; one whose text is the same is left out. This is how
//! a tool that writes notes, such as a marking plugin, hands its output
//! to teeka: teeka never runs the tool, and a person approves or denies
//! the proposal like any other.

use crate::error::Error;
use std::collections::HashSet;
use std::path::Path;
use teeka_store::handle::Root;
use teeka_store::{ProposalId, Store};

/// What `teeka propose` opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposed {
    /// The proposal it opened.
    pub proposal: ProposalId,
    /// Files new to the workspace, in path order.
    pub added: Vec<String>,
    /// Tracked files whose text it changes, in path order.
    pub changed: Vec<String>,
}

/// `teeka propose`: see the module docs.
///
/// All or none: every file is read and checked, against the store's own
/// rules too, before the proposal is opened, and the files are staged in
/// one transaction; if staging still fails the proposal is denied. A run
/// killed between opening and staging leaves an empty open proposal,
/// which `teeka deny` closes. Refuses a folder that holds a symlink (it
/// could point outside), a git folder, a file that is not UTF-8 text, a
/// name teeka cannot store, and a folder with nothing new or changed.
pub fn propose(workspace: &Path, intent: &str, from: &Path) -> Result<Proposed, Error> {
    if intent.trim().is_empty() {
        return Err(Error::usage("an intent is required: say why with -m"));
    }
    let root = Root::open(from).map_err(|e| {
        let message = format!("{}: {e}", from.display());
        match e.kind() {
            std::io::ErrorKind::NotFound => Error::not_found(message),
            // A file where a folder is asked for: the call is wrong.
            std::io::ErrorKind::NotADirectory => Error::usage(message),
            _ => Error::from(message),
        }
    })?;
    let mut paths = Vec::new();
    let mut refused = Vec::new();
    walk(&root, "", &mut paths, &mut refused)?;
    let mut files = Vec::new();
    // Names that differ only in Unicode form (`café` precomposed and
    // decomposed) become one name in teeka, so the folder is ambiguous.
    let mut seen: std::collections::BTreeMap<String, String> = Default::default();
    for rel in paths {
        let name = teeka_store::canonical(&rel);
        if let Err(e) = teeka_store::check_path(&name) {
            refused.push(format!("{rel}: {e}"));
            continue;
        }
        if let Some(first) = seen.insert(name.clone(), rel.clone()) {
            refused.push(format!(
                "{rel}: the same name as {first} once in Unicode NFC"
            ));
            continue;
        }
        match root.read(&rel) {
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(text) => files.push((name, text)),
                Err(_) => refused.push(format!("{rel}: not UTF-8 text")),
            },
            Ok(None) => refused.push(format!("{rel}: gone while reading")),
            // Swapped for a symlink or a folder since it was listed.
            Err(e)
                if teeka_store::handle::symlink_in(&e).is_some()
                    || teeka_store::handle::not_a_file_in(&e).is_some() =>
            {
                refused.push(format!("{rel}: {e}"))
            }
            // A read that fails is not the folder's fault: exit 5.
            Err(e) => return Err(Error::from(format!("{rel}: {e}"))),
        }
    }
    if !refused.is_empty() {
        return Err(Error::refused(listed(&refused)));
    }
    files.sort();

    let mut store = Store::open(workspace)?;
    let tracked = store.tracked()?;
    let is_tracked: HashSet<&str> = tracked.iter().map(String::as_str).collect();
    let mut added = Vec::new();
    let mut edits = Vec::new();
    for (path, text) in &files {
        if is_tracked.contains(path.as_str()) {
            let now = store
                .render(path, teeka_store::Channel::Main)
                .map_err(|e| Error::from(e).at(path))?
                .text();
            if &now != text {
                edits.push((path.as_str(), text.as_str()));
            }
        } else {
            added.push((path.as_str(), text.as_str()));
        }
    }
    // Files on `main` and on every open proposal: whichever is approved
    // first, the new ones must still fit on disk beside them.
    let mut existing = tracked.clone();
    for q in store.proposals()? {
        existing.extend(store.changed_paths(q)?);
    }
    let new: Vec<(String, String)> = added
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
    crate::import::check_clashes(&new, &existing).map_err(Error::refused)?;
    if added.is_empty() && edits.is_empty() {
        return Err(Error::refused(format!(
            "nothing to propose: every file under {} is already as approved",
            from.display()
        )));
    }
    // The store's own refusals (a parent folder only another open
    // proposal adds, say) come before anything is opened.
    let names: Vec<&str> = added.iter().map(|(p, _)| *p).collect();
    store.check_new_files(&names).map_err(|e| {
        Error::refused(format!(
            "{e}; approve or deny the open proposals first (teeka status lists them)"
        ))
        .next("teeka status")
    })?;
    let p = store.open_proposal(intent)?;
    // One call, so a run cut short never leaves part of the folder staged.
    if let Err(e) = store.stage_files(p, &added, &edits) {
        return Err(match store.deny(p) {
            Ok(()) => e.into(),
            Err(d) => Error::from(format!(
                "{e}; and {p} could not be denied ({d}): run teeka deny {p}"
            ))
            .next(format!("teeka deny {p}")),
        });
    }
    Ok(Proposed {
        proposal: p,
        added: added.iter().map(|(p, _)| p.to_string()).collect(),
        changed: edits.iter().map(|(p, _)| p.to_string()).collect(),
    })
}

/// Every regular file under `rel`, depth first; a symlink or anything
/// else that is not a file or folder goes to `refused`.
fn walk(
    root: &Root,
    rel: &str,
    files: &mut Vec<String>,
    refused: &mut Vec<String>,
) -> Result<(), String> {
    let (names, not_utf8) = root
        .utf8_names(rel)
        .map_err(|e| format!("{}: {e}", root.path().join(rel).display()))?;
    for name in not_utf8 {
        let path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        refused.push(format!("{path}: a name that is not UTF-8"));
    }
    for name in names {
        let path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        if path.rsplit('/').next() == Some(".git") {
            refused.push(format!(
                "{path}: a git folder; propose a plain folder of output"
            ));
            continue;
        }
        match root.metadata(&path) {
            Err(e) => return Err(format!("{path}: {e}")),
            Ok(Some(m)) if m.file_type().is_symlink() => {
                refused.push(format!("{path}: a symlink, which could point outside"));
            }
            Ok(Some(m)) if m.is_dir() => walk(root, &path, files, refused)?,
            Ok(Some(m)) if m.is_file() => files.push(path),
            Ok(Some(_)) => refused.push(format!("{path}: not a regular file")),
            Ok(None) => refused.push(format!("{path}: gone while listing")),
        }
    }
    Ok(())
}

/// The first ten refusals, then how many more.
fn listed(refused: &[String]) -> String {
    let mut text: Vec<String> = refused.iter().take(10).cloned().collect();
    if refused.len() > 10 {
        text.push(format!("... and {} more", refused.len() - 10));
    }
    text.join("\n")
}
