//! What went wrong, sorted so a coding agent can act on the exit code
//! alone: each class is one exit code and one next move.
//!
//! | exit | class       | next move                                    |
//! |------|-------------|----------------------------------------------|
//! | 0    |             | carry on                                     |
//! | 1    |             | `teeka check` found a broken citation        |
//! | 2    | `usage`     | fix the call                                 |
//! | 3    | `not_found` | look it up (`teeka status` lists proposals)  |
//! | 4    | `refused`   | run the command in `next`, or fix the state  |
//! | 5    | `failed`    | stop and report: I/O, a damaged store, or a  |
//! |      |             | source `teeka check` could not read          |
//!
//! These numbers are part of the interface: never renumber one.

use std::fmt;
use teeka_store::Error as StoreError;

/// The kind of error, and with it the exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Bad arguments: the call has to change.
    Usage,
    /// A proposal, file or path that is not there.
    NotFound,
    /// The workspace's state blocks it; something else has to happen
    /// first, often the command in [`Error::next`].
    Refused,
    /// Anything else: I/O, or a store teeka cannot read.
    Failed,
}

impl Class {
    /// The process exit code for this class.
    pub fn exit_code(self) -> u8 {
        match self {
            Class::Usage => 2,
            Class::NotFound => 3,
            Class::Refused => 4,
            Class::Failed => 5,
        }
    }

    /// Its name in `--json` output.
    pub fn name(self) -> &'static str {
        match self {
            Class::Usage => "usage",
            Class::NotFound => "not_found",
            Class::Refused => "refused",
            Class::Failed => "failed",
        }
    }
}

/// An error a teeka command reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub class: Class,
    /// For the reader; may span lines.
    pub message: String,
    /// The command to run next, when there is one to name.
    pub next: Option<String>,
}

impl Error {
    fn new(class: Class, message: impl Into<String>) -> Error {
        Error {
            class,
            message: message.into(),
            next: None,
        }
    }

    pub fn usage(message: impl Into<String>) -> Error {
        Error::new(Class::Usage, message)
    }

    pub fn not_found(message: impl Into<String>) -> Error {
        Error::new(Class::NotFound, message)
    }

    pub fn refused(message: impl Into<String>) -> Error {
        Error::new(Class::Refused, message)
    }

    /// The same error, naming `command` as the one to run next.
    pub fn next(mut self, command: impl Into<String>) -> Error {
        self.next = Some(command.into());
        self
    }

    /// The same error, its message led by `what` (a path, say).
    pub fn at(mut self, what: impl fmt::Display) -> Error {
        self.message = format!("{what}: {}", self.message);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Text alone says nothing about its class: it is a failure unless the
/// code that wrote it says otherwise.
impl From<String> for Error {
    fn from(message: String) -> Error {
        Error::new(Class::Failed, message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Error {
        Error::new(Class::Failed, message)
    }
}

/// The store's errors are typed, so each gets its class by kind.
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Error {
        let message = e.to_string();
        match e {
            StoreError::NoProposal(_) => Error::not_found(message).next("teeka status"),
            StoreError::NotTracked(_) => Error::not_found(message),
            StoreError::BadPath(_) | StoreError::NoIntent => Error::usage(message),
            StoreError::AlreadyTracked(_)
            | StoreError::AddedOnAnotherProposal(_)
            | StoreError::UnderAFile(_)
            | StoreError::AFolder(_)
            | StoreError::Symlink(_)
            | StoreError::Conflicted { .. } => Error::refused(message),
            StoreError::NotBaked(_) => Error::refused(message).next("teeka status"),
            StoreError::Approved(..) => Error::refused(message).next("teeka write"),
            StoreError::NeedsMerge(p) => Error::refused(message).next(format!("teeka deny {p}")),
            StoreError::NewerFormat { .. } => Error::refused(message),
            StoreError::Io(_)
            | StoreError::Pristine(_)
            | StoreError::MissingChange(_)
            | StoreError::BadSidecar(_)
            | StoreError::BadBlock(_)
            | StoreError::MoveMismatch { .. }
            | StoreError::BadMetadata(_)
            | StoreError::BadProposal(_)
            | StoreError::BadCounter(_)
            | StoreError::BadLog(_)
            | StoreError::BadFormat(_) => Error::new(Class::Failed, message),
        }
    }
}
