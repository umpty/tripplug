//! What can go wrong.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot watch the USB devices: {0}")]
    Watch(String),
    #[error("cannot read the list of USB devices: {0}")]
    List(String),
    #[error("the changes stopped coming: {0}")]
    Ended(String),
    #[error("{}: {message}", path.display())]
    Known { path: PathBuf, message: String },
    #[error("{0}")]
    Usage(String),
}
