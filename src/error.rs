//! What can go wrong, said in words a person can act on.

use std::fmt;

/// The one error type of the library.
#[derive(Debug, Clone, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum Error {
    /// The request itself cannot be carried out as given.
    #[error("{0}")]
    Usage(String),
    /// A service could not be reached, or gave up in the middle.
    #[error("{service} did not answer: {why}")]
    Unreachable { service: String, why: String },
    /// A service answered with a refusal.
    #[error("{service} refused the request (HTTP {status})")]
    Refused { service: String, status: u16 },
    /// A service asked for fewer requests. `wait` is in seconds, when it said how long.
    #[error("{service} asks for fewer requests{}", wait.map(|s| format!(" and a pause of {s} s")).unwrap_or_default())]
    Limited { service: String, wait: Option<u64> },
    /// Every source that was asked failed. The text says how each one failed.
    #[error("None of the sources answered. {0}")]
    NoAnswer(String),
    /// An answer arrived that does not have the expected shape.
    #[error("{service} sent an answer that could not be read: {why}")]
    Unreadable { service: String, why: String },
    /// An answer was larger than the library is willing to hold in memory.
    #[error("{service} sent more than {limit} bytes, which is more than this program accepts")]
    TooLarge { service: String, limit: usize },
    /// The library on disk could not be read or written.
    #[error("The library could not be {what}: {why}")]
    Store { what: String, why: String },
    /// A file could not be read or written.
    #[error("{0}")]
    File(String),
}

/// Short for a result with [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// A problem with the library on disk. `what` completes "The library could not be …".
    pub fn store(what: &str, why: impl fmt::Display) -> Self {
        Self::Store {
            what: what.to_owned(),
            why: why.to_string(),
        }
    }

    /// Whether trying again later may help.
    #[must_use]
    pub fn is_passing(&self) -> bool {
        match self {
            Self::Unreachable { .. } | Self::Limited { .. } | Self::NoAnswer(_) => true,
            Self::Refused { status, .. } => *status >= 500,
            _ => false,
        }
    }
}
