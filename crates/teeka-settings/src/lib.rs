//! Teeka's settings, shared by the CLI and, later, a GUI or webapp.
//!
//! A setting is one of the typed [`KEYS`]. Its value comes from, lowest
//! first: the key's default, a value tuned from logged cases, a user
//! override, and a flag on one command run. Tuned values and overrides are
//! kept in a change log in the workspace that only ever gains lines,
//! where every line says who changed what and why.
//!
//! This crate does no I/O: callers read the log's text and append the
//! lines it returns, through whatever file access they trust.

mod log;

pub use log::{Change, Entry, Layer, Log};

/// A setting's name, meaning, default and allowed range.
///
/// Every key so far is a number in a closed range. Other kinds come with
/// the first key that needs one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// Dotted name, `<area>.<setting>`.
    pub name: &'static str,
    /// One line on what the value controls, for `teeka settings show`
    /// and a GUI form.
    pub help: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
}

/// Every setting teeka knows. A name not listed here is refused.
///
/// Scaffolding: no command reads `dedupe.similarity_cutoff` yet. The
/// first command that resolves a setting, with its one-run flag, and
/// `teeka tune`, which records the tuned layer, come with #13.
pub const KEYS: &[Key] = &[Key {
    name: "dedupe.similarity_cutoff",
    help: "how similar two entries must be (0 to 1) to count as duplicates",
    default: 0.34,
    min: 0.0,
    max: 1.0,
}];

/// The key called `name`, if teeka knows one.
pub fn key(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.name == name)
}

impl Key {
    /// Whether `value` is allowed: finite and within `min..=max`.
    pub fn check(&self, value: f64) -> Result<(), String> {
        if value.is_finite() && (self.min..=self.max).contains(&value) {
            Ok(())
        } else {
            Err(format!(
                "{}: {value} is outside {}..={}",
                self.name, self.min, self.max
            ))
        }
    }
}

/// Which layer an effective value came from, lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    Tuned,
    User,
    /// A flag on this one command run; never stored. Scaffolding: no
    /// command takes one until #13.
    Flag,
}

/// A setting's effective value, with every layer that holds one, so a
/// caller can show what it overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub key: &'static Key,
    pub value: f64,
    pub source: Source,
    pub tuned: Option<f64>,
    pub user: Option<f64>,
    /// Stored values left out because they are outside the key's range
    /// today (recorded when it was wider), one note each.
    pub ignored: Vec<String>,
}

/// The value of setting `name`: the highest of the key's default, the
/// tuned value, the user override and `flag`. A stored value outside the
/// key's range is skipped and named in [`Resolved::ignored`].
pub fn resolve(log: &Log, name: &str, flag: Option<f64>) -> Result<Resolved, String> {
    let key = key(name).ok_or_else(|| format!("unknown setting {name}"))?;
    if let Some(f) = flag {
        key.check(f)?;
    }
    let mut ignored = Vec::new();
    let mut usable = |layer: Layer, label: &str| {
        let v = log.current(name, layer)?;
        match key.check(v) {
            Ok(()) => Some(v),
            Err(e) => {
                ignored.push(format!("{label} value ignored, {e}"));
                None
            }
        }
    };
    let tuned = usable(Layer::Tuned, "tuned");
    let user = usable(Layer::User, "user");
    let (value, source) = [
        (flag, Source::Flag),
        (user, Source::User),
        (tuned, Source::Tuned),
    ]
    .into_iter()
    .find_map(|(v, s)| v.map(|v| (v, s)))
    .unwrap_or((key.default, Source::Default));
    Ok(Resolved {
        key,
        value,
        source,
        tuned,
        user,
        ignored,
    })
}

/// The change log's path inside a workspace, beside the store's own files.
pub const LOG_PATH: &str = ".teeka/settings.jsonl";
