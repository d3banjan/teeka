//! `teeka install --project|--user [--agents-md]`: write the agent skill
//! (`skill/SKILL.md`) where coding agents look for skills, so an agent in
//! a teeka workspace knows how to read, cite, propose and check.
//!
//! Two copies cover the agents that read skills: `.agents/skills/` is
//! read by Codex, Cursor, Copilot, Gemini CLI and OpenCode, and
//! `.claude/skills/` by Claude Code, which does not read `.agents/`.
//! They are plain copies, not a symlink, so they work on Windows too;
//! installing again brings both up to date.
//!
//! `install` may run in a repository someone else committed, so it never
//! writes through a symlink below the folder it installs into, and it
//! replaces each file by renaming a complete copy over it: AGENTS.md
//! holds the person's own instructions too.

use crate::error::Error;
use std::path::{Path, PathBuf};

/// The skill, as built into this teeka.
const SKILL: &str = include_str!("../skill/SKILL.md");

/// Where each copy goes, under the project or home folder, and which
/// agents read it there.
const SKILL_PATHS: [(&str, &str); 2] = [
    (
        ".agents/skills/teeka/SKILL.md",
        "Codex, Cursor, Copilot, Gemini CLI, OpenCode",
    ),
    (".claude/skills/teeka/SKILL.md", "Claude Code"),
];

const BEGIN: &str = "<!-- teeka:begin -->";
const END: &str = "<!-- teeka:end -->";

/// The block `--agents-md` keeps in AGENTS.md, with `eol` line endings.
fn agents_block(eol: &str) -> String {
    [
        BEGIN,
        "## Notes kept with teeka",
        "",
        "This folder keeps notes with teeka. Before you read, cite or change",
        "them, read `.agents/skills/teeka/SKILL.md`.",
        END,
        "",
    ]
    .join(eol)
}

/// What became of one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It was not there.
    Wrote,
    /// It was there with other text.
    Updated,
    /// It was there as it should be.
    Unchanged,
}

/// One file `teeka install` wrote or left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// Relative to the folder installed into.
    pub path: &'static str,
    /// Which agents read it.
    pub agents: &'static str,
    pub outcome: Outcome,
}

/// Write the skill under `base`, and with `agents_md` the block in
/// `base/AGENTS.md`. Every file is read and checked first (no symlink
/// on the way, no file where a folder goes, an AGENTS.md block teeka can
/// find), so a refusal writes nothing. A write that fails after that
/// leaves the files before it written, and none half written.
pub fn install(base: &Path, agents_md: bool) -> Result<Vec<Installed>, Error> {
    let mut plan: Vec<(&'static str, &'static str, String, Option<String>)> = Vec::new();
    for (rel, agents) in SKILL_PATHS {
        plan.push((rel, agents, SKILL.to_string(), current(base, rel)?));
    }
    if agents_md {
        let before = current(base, "AGENTS.md")?;
        let after = with_block(base, before.as_deref())?;
        plan.push(("AGENTS.md", "agents that read AGENTS.md", after, before));
    }
    let mut done = Vec::new();
    for (rel, agents, text, before) in plan {
        let outcome = match before.as_deref() {
            None => Outcome::Wrote,
            Some(t) if t == text => Outcome::Unchanged,
            Some(_) => Outcome::Updated,
        };
        if outcome != Outcome::Unchanged {
            replace(base, rel, &text)?;
        }
        done.push(Installed {
            path: rel,
            agents,
            outcome,
        });
    }
    Ok(done)
}

/// The text at `base/rel`, `None` if there is none. Refuses a symlink at
/// `rel` or on the way to it, and anything but a folder on the way.
fn current(base: &Path, rel: &str) -> Result<Option<String>, Error> {
    // A temp copy left by an interrupted run would stop the write after
    // other files were written: refused now instead.
    let tmp = base.join(temp_name(rel));
    if std::fs::symlink_metadata(&tmp).is_ok() {
        return Err(Error::refused(format!(
            "{} is in the way (perhaps left by an interrupted run): \
             remove it, then run again",
            tmp.display()
        )));
    }
    let mut at = base.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        let meta = match std::fs::symlink_metadata(&at) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::from(e.to_string()).at(at.display())),
        };
        let last = i + 1 == parts.len();
        if meta.file_type().is_symlink() {
            return Err(Error::refused(format!(
                "{} is a symlink; teeka install never writes through one: \
                 remove it, then run again",
                at.display()
            )));
        }
        if !last && !meta.is_dir() || last && !meta.is_file() {
            return Err(Error::refused(format!(
                "{} is in the way of {rel}: remove it, then run again",
                at.display()
            )));
        }
    }
    let bytes = std::fs::read(&at).map_err(|e| Error::from(e.to_string()).at(at.display()))?;
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        // AGENTS.md holds the person's text: rewriting it would change
        // bytes that are not ours.
        Err(_) if rel == "AGENTS.md" => Err(Error::refused(format!(
            "{} is not UTF-8 text; teeka install only adds its block to a \
             UTF-8 AGENTS.md",
            at.display()
        ))),
        // A skill copy that is not UTF-8 is stale: replaced whole.
        Err(e) => Ok(Some(String::from_utf8_lossy(e.as_bytes()).into_owned())),
    }
}

/// AGENTS.md with the block: in place of the one there, or added at the
/// end. A marker counts only as a whole line outside a code fence;
/// refused unless there is no marker, or exactly one of each with the
/// begin first. Keeps the file's line ending.
fn with_block(base: &Path, before: Option<&str>) -> Result<String, Error> {
    let text = before.unwrap_or("");
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let block = agents_block(eol);
    // Byte offsets of each line's start, its text without line ending,
    // and its end with the line ending.
    let mut begins = Vec::new();
    let mut ends = Vec::new();
    let mut fence: Option<&str> = None;
    let mut at = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        // A byte-order mark is not part of the first line's text.
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        let trimmed = line.trim_start();
        let opener = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(f));
        match (fence, opener) {
            (None, Some(f)) => fence = Some(f),
            (Some(open), Some(f)) if f == open => fence = None,
            (None, None) if line == BEGIN => begins.push(at),
            (None, None) if line == END => ends.push(at + raw.len()),
            _ => {}
        }
        at += raw.len();
    }
    // A fence left open would hide the block's markers from the next
    // run, which would then add a second one.
    if fence.is_some() {
        return Err(Error::refused(format!(
            "{}: a code fence is left open, so teeka cannot tell its own \
             block from code; close the fence, then run again",
            base.join("AGENTS.md").display()
        )));
    }
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) if text.is_empty() => Ok(block),
        ([], []) => {
            let gap = if text.ends_with(&format!("{eol}{eol}")) {
                String::new()
            } else if text.ends_with('\n') {
                eol.to_string()
            } else {
                format!("{eol}{eol}")
            };
            Ok(format!("{text}{gap}{block}"))
        }
        ([b], [e]) if b < e => Ok(format!("{}{block}{}", &text[..*b], &text[*e..])),
        _ => Err(Error::refused(format!(
            "{}: its teeka block is not one {BEGIN} line then one {END} line \
             ({} begin, {} end); fix it by hand, then run again",
            base.join("AGENTS.md").display(),
            begins.len(),
            ends.len()
        ))),
    }
}

/// Where `rel` is written before it is renamed into place: beside it.
fn temp_name(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/.teeka-new.{name}"),
        None => format!(".teeka-new.{rel}"),
    }
}

/// Make `base/rel` hold `text`: written to a temp file beside it, then
/// renamed over it, so it is never half written.
fn replace(base: &Path, rel: &str, text: &str) -> Result<(), Error> {
    let path = base.join(rel);
    let folder = path.parent().unwrap_or(base);
    std::fs::create_dir_all(folder).map_err(|e| Error::from(e.to_string()).at(folder.display()))?;
    let tmp: PathBuf = base.join(temp_name(rel));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        // Keep the mode of a file it replaces (AGENTS.md may be shared).
        if let Ok(meta) = std::fs::metadata(&path) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        let left = match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!(
                "{} is in the way (perhaps left by an interrupted run): \
                 remove it, then run again",
                tmp.display()
            ),
            _ => {
                let _ = std::fs::remove_file(&tmp);
                format!("{}: {e}", path.display())
            }
        };
        match e.kind() {
            std::io::ErrorKind::AlreadyExists => Error::refused(left),
            _ => Error::from(left),
        }
    })
}
