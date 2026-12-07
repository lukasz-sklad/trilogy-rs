//! Readers for the data files of the 1996 PC (DOS) release. Most of them share their formats with the
//! PlayStation release: IFF-style containers of texture pages, sprite and model banks and levels.
//!
//! Everything here is a pure function over bytes: no file system, no threads, so it builds for the browser
//! (wasm32) as well. Finding the files is `trilogy-vfs`'s job.

pub mod bank;
pub mod classify;
pub mod iff;
pub mod level;
pub mod palette;
pub mod psxt;
pub mod save;
pub mod sound;
pub mod sprite;
pub mod tables;
pub mod text;

use std::fmt;

/// A file that does not have the shape its reader expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub message: String,
}

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn bytes<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    at.checked_add(N)
        .and_then(|end| data.get(at..end))
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| {
            Error::new(format!(
                "{N} bytes wanted at offset {at}, the data ends at {}",
                data.len()
            ))
        })
}

pub(crate) fn u16le(data: &[u8], at: usize) -> Result<u16> {
    bytes::<2>(data, at).map(u16::from_le_bytes)
}

pub(crate) fn u32le(data: &[u8], at: usize) -> Result<u32> {
    bytes::<4>(data, at).map(u32::from_le_bytes)
}

pub(crate) fn u32be(data: &[u8], at: usize) -> Result<u32> {
    bytes::<4>(data, at).map(u32::from_be_bytes)
}
