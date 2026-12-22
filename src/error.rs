use std::fmt;
use std::io;

/// Why a file could not be read, written or restored.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Reading or writing failed.
    Io(io::Error),
    /// The input was not made by dejalog.
    NotDejalog,
    /// Made by a version with another file format.
    UnsupportedVersion(u8),
    /// The file is damaged or incomplete.
    Corrupt(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => e.fmt(f),
            Error::NotDejalog => f.write_str("not a dejalog file"),
            Error::UnsupportedVersion(v) => write!(f, "file format {v} is not supported by this version"),
            Error::Corrupt(what) => write!(f, "damaged file: {what}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Error::Corrupt("it ends too early")
        } else {
            Error::Io(e)
        }
    }
}
