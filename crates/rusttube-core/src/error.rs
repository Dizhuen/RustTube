use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Network(String),
    HttpStatus { status: u16, body: String },
    JsonParse(String),
    Api(String),
    Auth(String),
    Media(String),
    Platform(String),
    Io(String),
    NotFound(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Network(msg) => write!(f, "Network error: {}", msg),
            Error::HttpStatus { status, body } => {
                let preview: String = body.chars().take(200).collect();
                write!(f, "HTTP {}: {}", status, preview)
            }
            Error::JsonParse(msg) => write!(f, "JSON parse error: {}", msg),
            Error::Api(msg) => write!(f, "API error: {}", msg),
            Error::Auth(msg) => write!(f, "Authentication error: {}", msg),
            Error::Media(msg) => write!(f, "Media pipeline error: {}", msg),
            Error::Platform(msg) => write!(f, "Platform error: {}", msg),
            Error::Io(msg) => write!(f, "I/O error: {}", msg),
            Error::NotFound(msg) => write!(f, "Not found: {}", msg),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}
