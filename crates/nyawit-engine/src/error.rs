//! The single error type for the whole engine.
//!
//! Every error carries a clear English message and, when known, a
//! line/column position (1-based) in the script source.

use std::fmt;

/// Error category, so callers can tell syntax failures, runtime
/// failures, sandbox limit violations, and host errors apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Unknown token, or an unterminated string/comment.
    Lex,
    /// The program structure does not match the grammar.
    Parse,
    /// A failure while the program runs (wrong type, missing variable, ...).
    Runtime,
    /// One of the limits in [`crate::Limits`] was exceeded.
    Limit,
    /// An error returned by the [`crate::Host`] implementation.
    Host,
}

impl ErrorKind {
    /// Category name for display to the user.
    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::Lex => "lexical",
            ErrorKind::Parse => "syntax",
            ErrorKind::Runtime => "runtime",
            ErrorKind::Limit => "limit",
            ErrorKind::Host => "host",
        }
    }
}

/// Engine error. `line`/`column` are 1-based and `None` when the
/// position is unknown (for example, an error created by the host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    line: Option<usize>,
    column: Option<usize>,
}

impl Error {
    /// Create an error without a position.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
        }
    }

    /// Create an error with a 1-based line/column position.
    pub fn at(kind: ErrorKind, message: impl Into<String>, line: usize, column: usize) -> Self {
        Self {
            kind,
            message: message.into(),
            line: Some(line),
            column: Some(column),
        }
    }

    pub fn lex(message: impl Into<String>, line: usize, column: usize) -> Self {
        Self::at(ErrorKind::Lex, message, line, column)
    }

    pub fn parse(message: impl Into<String>, line: usize, column: usize) -> Self {
        Self::at(ErrorKind::Parse, message, line, column)
    }

    pub fn runtime(message: impl Into<String>, line: usize, column: usize) -> Self {
        Self::at(ErrorKind::Runtime, message, line, column)
    }

    pub fn limit(message: impl Into<String>, line: usize, column: usize) -> Self {
        Self::at(ErrorKind::Limit, message, line, column)
    }

    /// A host error; the interpreter fills in the call position if absent.
    pub fn host(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Host, message)
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn line(&self) -> Option<usize> {
        self.line
    }

    pub fn column(&self) -> Option<usize> {
        self.column
    }

    /// Fill in the position if the error does not have one yet (used by
    /// the interpreter to give host/builtin errors context).
    pub(crate) fn with_position_if_missing(mut self, line: usize, column: usize) -> Self {
        if self.line.is_none() {
            self.line = Some(line);
            self.column = Some(column);
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.column) {
            (Some(line), Some(column)) => {
                write!(f, "line {line}, column {column}: {}", self.message)
            }
            _ => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for Error {}
