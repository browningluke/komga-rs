/// Errors with a meaning for users. Ports `Exceptions.kt`; codes are listed in `ERRORCODES.md` upstream.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{message}")]
    MediaUnsupported { message: String, code: String },
    #[error("media not ready")]
    MediaNotReady,
    #[error("no thumbnail found")]
    NoThumbnailFound,
    #[error("{message}")]
    ImageConversion { message: String, code: String },
    #[error("{message}")]
    DirectoryNotFound { message: String, code: String },
    #[error("{message}")]
    DuplicateName { message: String, code: String },
    #[error("{message}")]
    PathContainedInPath { message: String, code: String },
    #[error("{message}")]
    UserEmailAlreadyExists { message: String, code: String },
    #[error("{message}")]
    ComicRackList { message: String, code: String },
    /// Ports `withCode`, for errors which are not one of the others.
    #[error("{message}")]
    Coded { message: String, code: String },
    #[error("{0}")]
    BookConversion(String),
    #[error("{0}")]
    EntryNotFound(String),
    #[error("{0}")]
    IndexOutOfBounds(String),
    #[error("{0}")]
    Configuration(String),
    #[error("{0}")]
    InvalidArgument(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The request is valid, but not at this moment.
    #[error("{0}")]
    IllegalState(String),
    /// Any other failure, which is not expected.
    #[error("{0}")]
    Internal(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// The `ERR_xxxx` code, or an empty string.
    pub fn code(&self) -> &str {
        match self {
            Error::MediaUnsupported { code, .. }
            | Error::ImageConversion { code, .. }
            | Error::DirectoryNotFound { code, .. }
            | Error::DuplicateName { code, .. }
            | Error::PathContainedInPath { code, .. }
            | Error::UserEmailAlreadyExists { code, .. }
            | Error::ComicRackList { code, .. }
            | Error::Coded { code, .. } => code,
            _ => "",
        }
    }

    pub fn internal(e: impl std::fmt::Display) -> Self {
        Error::Internal(e.to_string())
    }
}
