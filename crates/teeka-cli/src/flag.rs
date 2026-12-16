//! `teeka flag`: sticky notes on spans of approved notes.
//!
//! Anyone can flag a span (a person, a marking model, a coding agent that
//! found something odd during an audit): free text, with what it cites as
//! evidence. A flag changes no note, so it goes on at once, without
//! approval, and the next reader sees it; people review flags later, in
//! batches. Flags on one span stack, so agreement shows as the number of
//! authors. A blocker flag needs review now: `teeka check` fails on it,
//! while other flags wait for the next sweep. A flag stays open until an
//! approved change touches its lines (it is then "updated") or someone
//! dismisses it.
//!
//! Each flag is one read-only file, `.teeka/flags/<id>.json`, and a
//! dismissal another, `<id>.dismissed.<hash>.json`, both named by their
//! content: files are only ever added, so flags and dismissals from two
//! machines never clash. A span is pinned by the permanent IDs of all its
//! lines, so it follows them when text is added around them, and closes
//! for good (`<id>.updated.json`, written by approve) once an approval
//! changes them.

use crate::error::Error;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;
use teeka_core::pointer::LineId;
use teeka_store::{Channel, HashCheck, Rendered, Store};

/// Where flags are kept, under the workspace.
const FLAGS: &str = ".teeka/flags";

/// One flag, as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    /// `f` and ten hex digits of the hash of the flag's file.
    pub id: String,
    /// The note, relative to the workspace.
    pub path: String,
    /// The permanent IDs of the span's lines, first to last.
    pub lines: Vec<LineId>,
    /// The span's lines when it was flagged, joined by `\n`.
    pub quote: String,
    pub comment: String,
    /// What the flag cites as evidence, as written.
    pub cites: Vec<String>,
    /// Who flagged it: a person, a model or an agent.
    pub by: String,
    /// Whether it needs review now: work that rests on it cannot safely go
    /// on. Other flags wait for the next sweep.
    pub blocker: bool,
    /// When, as an RFC 3339 timestamp.
    pub at: String,
}

/// Where a flag stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    /// An approved change touched its lines, or the note is gone.
    Updated,
    Dismissed {
        by: String,
        reason: String,
    },
}

impl State {
    /// Its name in `--json` output.
    pub fn key(&self) -> &'static str {
        match self {
            State::Open => "open",
            State::Updated => "updated",
            State::Dismissed { .. } => "dismissed",
        }
    }
}

/// Every flag that could be read, and the files that could not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub listed: Vec<Listed>,
    /// Flag or dismissal files that are not what teeka writes: empty,
    /// not JSON, missing a field, or edited since (their content no
    /// longer hashes to their id). Their flags are left out.
    pub unreadable: Vec<String>,
}

/// A flag and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub flag: Flag,
    pub state: State,
    /// Its lines now, from 1, while it is open.
    pub lines: Option<RangeInclusive<usize>>,
}

/// The arguments of [`add`] that need no workspace: a comment and an
/// author. Checked first, so a bad call is a usage error wherever it runs.
pub fn check_add(comment: &str, by: &str) -> Result<(), Error> {
    if comment.trim().is_empty() {
        return Err(Error::usage("a flag needs a comment (-m)"));
    }
    author(by)
}

/// The arguments of [`dismiss`] that need no workspace.
pub fn check_dismiss(id: &str, by: &str, reason: &str) -> Result<(), Error> {
    if reason.trim().is_empty() {
        return Err(Error::usage("a dismissal needs a reason (-m)"));
    }
    author(by)?;
    if !is_id(id) {
        return Err(Error::usage(format!("not a flag id: {id}")));
    }
    Ok(())
}

/// Flags `lines` (from 1, inclusive) of the approved note `path`.
pub fn add(
    workspace: &Path,
    path: &str,
    lines: RangeInclusive<usize>,
    comment: &str,
    cites: &[String],
    by: &str,
    blocker: bool,
) -> Result<Flag, Error> {
    check_add(comment, by)?;
    let path = teeka_store::canonical(path);
    teeka_store::check_path(&path)?;
    let store = Store::open(workspace)?;
    let rendered = store.render(&path, Channel::Main)?;
    // Line numbers are read off the file on disk; they name the approved
    // lines only if the file is the approved text.
    if store.check(&path)? != HashCheck::Clean {
        return Err(Error::refused(format!(
            "{path} on disk is not the approved text, so its line numbers may not be the approved lines"
        ))
        .next("teeka status"));
    }
    let (start, end) = (*lines.start(), *lines.end());
    if start == 0 || end < start || end > rendered.lines.len() {
        return Err(Error::usage(format!(
            "{path} has {} lines; no lines {start}-{end} to flag",
            rendered.lines.len()
        )));
    }
    let span = &rendered.lines[start - 1..end];
    let quote = span
        .iter()
        .map(|(_, l)| l.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let body = json!({
        "path": path,
        "lines": span.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>(),
        "quote": quote,
        "comment": comment,
        "cites": cites,
        "by": by,
        "blocker": blocker,
        "at": jiff::Timestamp::now().to_string(),
    });
    let bytes = format!("{body}\n");
    let id = id_of(&bytes);
    // Written beside its place, then moved there, so no reader sees a
    // half-written flag. The name is the content's hash: a file already
    // there has these same bytes.
    let files = store.files();
    let rel = format!("{FLAGS}/{id}.json");
    let temp = format!("{FLAGS}/.{id}.{}.tmp", std::process::id());
    files
        .create_new(&temp, bytes.as_bytes(), true)
        .and_then(|_| files.rename(&temp, &rel))
        .map_err(|e| {
            let _ = files.remove_file(&temp);
            Error::from(format!("{rel}: {e}"))
        })?;
    parse(&id, &bytes)
}

/// Dismisses the flag `id`, with a reason.
pub fn dismiss(workspace: &Path, id: &str, by: &str, reason: &str) -> Result<(), Error> {
    check_dismiss(id, by, reason)?;
    let store = Store::open(workspace)?;
    let files = store.files();
    let rel = format!("{FLAGS}/{id}.json");
    let Some(bytes) = files
        .read_to_string(&rel)
        .map_err(|e| Error::from(format!("{rel}: {e}")))?
    else {
        return Err(Error::not_found(format!("no flag {id}")).next("teeka flags"));
    };
    // A dismissal of a flag no one can read would close nothing visible.
    if parse(id, &bytes).is_err() {
        return Err(Error::refused(format!(
            "{rel} is not a flag teeka wrote; it cannot be dismissed"
        )));
    }
    let names = files
        .names(FLAGS)
        .map_err(|e| Error::from(format!("{FLAGS}: {e}")))?;
    if dismissals_of(files, id, &names).iter().any(Result::is_ok) {
        return Err(Error::refused(format!("flag {id} is already dismissed")));
    }
    let body = json!({"by": by, "reason": reason, "at": jiff::Timestamp::now().to_string()});
    let bytes = format!("{body}\n");
    // Named by its content, like a flag, and written the same way: no
    // reader sees half of it, and two machines' dismissals never clash.
    let rel = format!("{FLAGS}/{id}.dismissed.{}.json", id_of(&bytes));
    let temp = format!("{FLAGS}/.{id}.{}.tmp", std::process::id());
    files
        .create_new(&temp, bytes.as_bytes(), true)
        .and_then(|_| files.rename(&temp, &rel))
        .map_err(|e| {
            let _ = files.remove_file(&temp);
            Error::from(format!("{rel}: {e}"))
        })
}

/// The dismissals of flag `id` among `names` (the flag folder's files):
/// for each, its author and reason, or its file if it cannot be read as a
/// dismissal teeka wrote.
fn dismissals_of(
    files: &teeka_store::handle::Root,
    id: &str,
    names: &[String],
) -> Vec<Result<(String, String), String>> {
    let prefix = format!("{id}.dismissed.");
    names
        .iter()
        .filter_map(|n| {
            n.strip_prefix(&prefix)?
                .strip_suffix(".json")
                .map(|h| (n, h))
        })
        .map(|(name, hash)| {
            let rel = format!("{FLAGS}/{name}");
            let read = files
                .read_to_string(&rel)
                .ok()
                .flatten()
                .filter(|d| is_id(hash) && id_of(d) == hash)
                .and_then(|d| serde_json::from_str::<Value>(&d).ok())
                .and_then(|d| {
                    // The same checks as `dismiss` makes: an author on one
                    // line, and a reason of free text, like a comment.
                    let by = d["by"].as_str().filter(|b| author(b).is_ok())?;
                    let reason = d["reason"].as_str().filter(|r| !r.trim().is_empty())?;
                    Some((by.to_string(), reason.to_string()))
                });
            read.ok_or(rel)
        })
        .collect()
}

/// Every flag, or those on the tracked file `path`, with where each
/// stands: by note, then span, then time.
pub fn list(workspace: &Path, path: Option<&str>) -> Result<Flags, Error> {
    let store = Store::open(workspace)?;
    let path = match path {
        Some(p) => {
            let p = teeka_store::canonical(p);
            teeka_store::check_path(&p)?;
            // An empty list must mean "no flags", never "no such note".
            if !store.tracked()?.contains(&p) {
                return Err(teeka_store::Error::NotTracked(p).into());
            }
            Some(p)
        }
        None => None,
    };
    let mut flags = listed(&store)?;
    flags
        .listed
        .retain(|l| path.as_ref().is_none_or(|p| l.flag.path == *p));
    Ok(flags)
}

/// [`list`] on an open store, every flag.
pub(crate) fn listed(store: &Store) -> Result<Flags, Error> {
    let files = store.files();
    let names = files
        .names(FLAGS)
        .map_err(|e| Error::from(format!("{FLAGS}: {e}")))?;
    let mut texts: HashMap<String, Option<Rendered>> = HashMap::new();
    let mut out = Flags::default();
    for name in &names {
        let Some(id) = name.strip_suffix(".json").filter(|id| is_id(id)) else {
            continue;
        };
        let rel = format!("{FLAGS}/{name}");
        // A file that is not what teeka writes is named, not fatal: one
        // bad file must not hide every other flag and citation.
        let Some(flag) = files
            .read_to_string(&rel)
            .ok()
            .flatten()
            .and_then(|bytes| parse(id, &bytes).ok())
        else {
            out.unreadable.push(rel);
            continue;
        };
        // A dismissal that cannot be read closes nothing: a half-written
        // or edited file must never hide a flag, least of all a blocker.
        let mut dismissed = None;
        for d in dismissals_of(files, id, &names) {
            match d {
                Ok(d) => dismissed = dismissed.or(Some(d)),
                Err(rel) => out.unreadable.push(rel),
            }
        }
        if let Some((by, reason)) = dismissed {
            out.listed.push(Listed {
                state: State::Dismissed { by, reason },
                lines: None,
                flag,
            });
            continue;
        }
        if !texts.contains_key(&flag.path) {
            // A note that is gone closes its flags; any other error is
            // the store's, and stops the listing rather than close them.
            let text = match store.render(&flag.path, Channel::Main) {
                Ok(r) => Some(r),
                Err(teeka_store::Error::NotTracked(_) | teeka_store::Error::BadPath(_)) => None,
                Err(e) => return Err(e.into()),
            };
            texts.insert(flag.path.clone(), text);
        }
        // Once an approval broke the span, the flag stays closed even if
        // a later one puts the same lines back together.
        let closed = format!("{FLAGS}/{id}.updated.json");
        let closed = match files.read_to_string(&closed) {
            Ok(None) => false,
            Ok(Some(c)) if serde_json::from_str::<Value>(&c).is_ok_and(|c| c["at"].is_string()) => {
                true
            }
            _ => {
                out.unreadable.push(closed);
                false
            }
        };
        let lines = (!closed)
            .then(|| texts[&flag.path].as_ref().and_then(|r| span(r, &flag)))
            .flatten();
        out.listed.push(Listed {
            state: if lines.is_some() {
                State::Open
            } else {
                State::Updated
            },
            lines,
            flag,
        });
    }
    let key = |l: &Listed| {
        let span = l.lines.as_ref().map(|r| (*r.start(), *r.end()));
        (
            l.flag.path.clone(),
            span,
            l.flag.at.clone(),
            l.flag.id.clone(),
        )
    };
    out.listed.sort_by_key(key);
    out.unreadable.sort();
    Ok(out)
}

/// After an approval: records every open flag whose span the approved
/// text no longer holds as closed for good (`<id>.updated.json`), so a
/// later approval that restores the lines does not reopen it.
pub(crate) fn close_broken(store: &Store) -> Result<(), Error> {
    let files = store.files();
    for l in listed(store)?.listed {
        if l.state != State::Updated {
            continue;
        }
        let id = &l.flag.id;
        let rel = format!("{FLAGS}/{id}.updated.json");
        if files
            .metadata(&rel)
            .map_err(|e| Error::from(format!("{rel}: {e}")))?
            .is_some()
        {
            continue;
        }
        let body = format!("{}\n", json!({"at": jiff::Timestamp::now().to_string()}));
        let temp = format!("{FLAGS}/.{id}.updated.{}.tmp", std::process::id());
        files
            .create_new(&temp, body.as_bytes(), true)
            .and_then(|_| files.rename(&temp, &rel))
            .map_err(|e| {
                let _ = files.remove_file(&temp);
                Error::from(format!("{rel}: {e}"))
            })?;
    }
    Ok(())
}

/// The flag's lines in `r`, from 1, if they are all still there as
/// flagged.
fn span(r: &Rendered, flag: &Flag) -> Option<RangeInclusive<usize>> {
    // Every flagged line, by its permanent ID, in order and with nothing
    // between: a line replaced (even by the same text) gets a new ID, so
    // a flag an approved change closed stays closed.
    let head = flag.lines.first()?;
    let first = r.lines.iter().position(|(l, _)| l == head)?;
    let now = r.lines.get(first..first + flag.lines.len())?;
    now.iter()
        .map(|(l, _)| l)
        .eq(flag.lines.iter())
        .then(|| first + 1..=first + flag.lines.len())
}

/// `f` and ten hex digits of the hash of a flag file's bytes.
fn id_of(bytes: &str) -> String {
    format!("f{}", &blake3::hash(bytes.as_bytes()).to_hex()[..10])
}

/// Who flags or dismisses: a name on one line, of plain characters, so
/// it cannot forge or reorder what `teeka flags` and `teeka check` print.
fn author(by: &str) -> Result<(), Error> {
    if by.trim().is_empty() {
        return Err(Error::usage("who flags or dismisses needs a name (--by)"));
    }
    // A comma would fake a second author in "2 flags (alice, bob)".
    if by.contains(',') {
        return Err(Error::usage(format!(
            "an author is one name, without commas, not {by:?}"
        )));
    }
    // Controls, separators, bidi and invisible characters: none can make
    // a name print as another, or reorder the line it is printed on.
    if by.chars().any(crate::show::hidden) {
        return Err(Error::usage(format!(
            "an author is a name on one line, in plain characters, not {by:?}"
        )));
    }
    Ok(())
}

fn is_id(id: &str) -> bool {
    id.len() == 11
        && id.starts_with('f')
        && id[1..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A flag file's contents, if they are what teeka wrote under that id.
fn parse(id: &str, bytes: &str) -> Result<Flag, Error> {
    let bad = |what: &str| Error::from(format!("{FLAGS}/{id}.json: {what}"));
    if id_of(bytes) != id {
        return Err(bad("its content does not hash to its id"));
    }
    let v: Value = serde_json::from_str(bytes).map_err(|e| bad(&e.to_string()))?;
    let text = |k: &str| {
        v[k].as_str()
            .map(String::from)
            .ok_or_else(|| bad(&format!("no {k}")))
    };
    let line = |s: &str| -> Result<LineId, Error> {
        let (change, offset) = s
            .rsplit_once('@')
            .and_then(|(c, o)| Some((c, o.parse().ok()?)))
            .ok_or_else(|| bad(&format!("{s:?} is not a line id")))?;
        Ok(LineId::new(change, offset))
    };
    let lines = v["lines"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| bad("no lines"))?
        .iter()
        .map(|l| line(l.as_str().unwrap_or("")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Flag {
        id: id.to_string(),
        path: text("path")?,
        lines,
        quote: text("quote")?,
        comment: text("comment")?,
        cites: v["cites"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        by: text("by").and_then(|b| author(&b).map(|()| b).map_err(|_| bad("a bad by")))?,
        blocker: v["blocker"].as_bool().unwrap_or(false),
        at: text("at")?,
    })
}
