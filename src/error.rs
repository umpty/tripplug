//! What can go wrong.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot watch the USB devices: {0}")]
    Watch(String),
    #[error("cannot read the list of USB devices: {0}")]
    List(String),
    #[error("{}: {message}", path.display())]
    Known { path: PathBuf, message: String },
    #[error("{}: {message}", path.display())]
    File { path: PathBuf, message: String },
    /// A start that is refused, with the reason.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Usage(String),
}
