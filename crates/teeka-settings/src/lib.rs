//! Teeka's settings, shared by the CLI and, later, a GUI or webapp.
//!
//! A setting is one of the typed [`KEYS`]. Its value comes from, lowest
//! first: the key's default, a value tuned from logged cases, a user
//! override, and a flag on one command run. Tuned values and overrides are
//! kept in an append-only change log in the workspace, where every line
//! says who changed what and why.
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
