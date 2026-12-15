//! The change log: one JSON object per line. Lines are only added, never
//! edited or removed; the CLI replaces the file whole on each change so a
//! crash leaves the old log or the new one.
//!
//! ```text
//! {"at":"2026-12-14T10:02:11+01:00","key":"dedupe.similarity_cutoff",
//!  "layer":"tuned","value":0.41,"was":0.34,"by":"teeka tune",
//!  "why":"refit on 212 labelled cases","evidence":"events-decisions.jsonl@blake3:ab12..."}
//! ```
//!
//! A layer's current value is its last line for the key; `"value":null`
//! clears it. The log is the audit trail, so it is never compacted.

use crate::key;
use serde::{Deserialize, Serialize};

/// Where a stored value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    /// Refit from logged cases by a tuning run. Scaffolding: only
    /// `teeka tune` (#13) will record it.
    Tuned,
    /// Set by a person, from the CLI or a GUI.
    User,
}

/// One line of the log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// When, as the writer's clock gave it (RFC 3339 with offset).
    pub at: String,
    pub key: String,
    pub layer: Layer,
    /// The new value; `None` clears the layer.
    pub value: Option<f64>,
    /// The layer's value before this change.
    pub was: Option<f64>,
    /// Who made the change: a command such as `teeka tune`, or a person.
    pub by: String,
    /// Why, in words. Never empty.
    pub why: String,
    /// What the change rests on, such as the case file a refit used,
    /// pinned by hash so it can be replayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

/// A change to record; see [`Log::record`].
#[derive(Clone, Debug)]
pub struct Change<'a> {
    pub key: &'a str,
    pub layer: Layer,
    /// The new value; `None` clears the layer.
    pub value: Option<f64>,
    pub by: &'a str,
    pub why: &'a str,
    pub evidence: Option<&'a str>,
}

/// The log as read, in order.
#[derive(Clone, Debug, Default)]
pub struct Log {
    entries: Vec<Entry>,
    /// Lines for a key or layer this build doesn't know, one note each.
    skipped: Vec<String>,
}

impl Log {
    /// Read the log's text. Each line is replayed against the lines
    /// before it and must be one that [`Log::record`] could have written
    /// then, its `was` included; the first that is not is named and
    /// refused, since a log edited by hand can't be trusted as an audit
    /// trail.
    ///
    /// A line for a key or layer this build doesn't know (one written by
    /// a newer teeka, or for a key since renamed or removed) is skipped
    /// rather than refused, and noted in [`Log::skipped`]; it stays in the
    /// file, since a change rewrites the file with every line it had.
    pub fn parse(text: &str) -> Result<Log, String> {
        let mut log = Log::default();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let at = |e: String| format!("settings log line {}: {e}", n + 1);
            let raw: serde_json::Value =
                serde_json::from_str(line).map_err(|e| at(e.to_string()))?;
            if let Some(why) = unknown(&raw) {
                log.skipped.push(at(format!("skipped, {why}")));
                continue;
            }
            let entry: Entry = serde_json::from_value(raw).map_err(|e| at(e.to_string()))?;
            log.push(entry).map_err(at)?;
        }
        Ok(log)
    }

    /// The lines [`Log::parse`] skipped because this build doesn't know
    /// their key or layer, each naming its line.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    /// The value `layer` holds for `key`, if any.
    pub fn current(&self, key: &str, layer: Layer) -> Option<f64> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.key == key && e.layer == layer)
            .and_then(|e| e.value)
    }

    /// Every change to `key`, oldest first.
    pub fn history<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Entry> + 'a {
        self.entries.iter().filter(move |e| e.key == key)
    }

    /// Check `change`, keep it, and return the line to append to the
    /// log file, newline included. `at` is when it was made (RFC 3339
    /// with offset); a caller that writes the file takes it once it holds
    /// the file, so the log's times follow its line order. Refused: an unknown key, a value out of
    /// range, an empty reason, clearing a layer that holds nothing, and
    /// setting the value it already holds.
    pub fn record(&mut self, change: Change, at: &str) -> Result<String, String> {
        let entry = Entry {
            at: at.to_string(),
            key: change.key.to_string(),
            layer: change.layer,
            value: change.value,
            was: self.current(change.key, change.layer),
            by: change.by.to_string(),
            why: change.why.trim().to_string(),
            evidence: change.evidence.map(str::to_string),
        };
        if let Some(v) = entry.value {
            key(&entry.key)
                .ok_or_else(|| format!("unknown setting {}", entry.key))?
                .check(v)?;
        }
        let mut line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        line.push('\n');
        self.push(entry)?;
        Ok(line)
    }

    /// Keep `entry` if it is a change the log could have recorded: the
    /// checks reading and recording share. The range is checked only when
    /// recording, since a value recorded under a wider range must still
    /// read back; [`crate::resolve`] ignores it and says so.
    fn push(&mut self, entry: Entry) -> Result<(), String> {
        valid(&entry)?;
        let now = self.current(&entry.key, entry.layer);
        if entry.was != now {
            return Err(format!(
                "{}: says it was {:?}, but the log before it holds {:?}",
                entry.key, entry.was, now
            ));
        }
        match (now, entry.value) {
            (None, None) => return Err(format!("{}: not set, nothing to unset", entry.key)),
            (Some(a), Some(b)) if a == b => return Err(format!("{}: already {b}", entry.key)),
            _ => {}
        }
        self.entries.push(entry);
        Ok(())
    }
}

/// Why a line read from the log is not for this build: a key it doesn't
/// know, or a layer it doesn't know. `None` for a line it should check,
/// so a layer that isn't even a string is refused, not skipped.
fn unknown(raw: &serde_json::Value) -> Option<String> {
    let name = raw.get("key")?.as_str()?;
    if key(name).is_none() {
        return Some(format!("unknown setting {name}"));
    }
    let layer = raw.get("layer").filter(|l| l.is_string())?;
    match serde_json::from_value::<Layer>(layer.clone()) {
        Ok(_) => None,
        Err(_) => Some(format!("{name}: unknown layer {layer}")),
    }
}

/// What every entry, read or recorded, must satisfy.
fn valid(e: &Entry) -> Result<(), String> {
    key(&e.key).ok_or_else(|| format!("unknown setting {}", e.key))?;
    if e.why.trim().is_empty() {
        return Err(format!("{}: a change needs a reason", e.key));
    }
    Ok(())
}
