//! Tipe error tunggal untuk seluruh engine.
//!
//! Setiap error membawa pesan berbahasa Indonesia yang jelas dan, bila
//! diketahui, posisi baris/kolom (1-based) di sumber skrip.

use std::fmt;

/// Kategori error, agar pemanggil bisa membedakan kegagalan sintaks,
/// kegagalan runtime, pelanggaran batas sandbox, dan error dari host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Token tidak dikenal atau string/komentar tidak tertutup.
    Lex,
    /// Struktur program tidak sesuai tata bahasa.
    Parse,
    /// Kesalahan saat program berjalan (tipe salah, variabel tak ada, ...).
    Runtime,
    /// Salah satu batas di [`crate::Limits`] terlampaui.
    Limit,
    /// Error yang dikembalikan implementasi [`crate::Host`].
    Host,
}

impl ErrorKind {
    /// Nama kategori untuk ditampilkan ke pengguna.
    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::Lex => "leksikal",
            ErrorKind::Parse => "sintaks",
            ErrorKind::Runtime => "runtime",
            ErrorKind::Limit => "batas",
            ErrorKind::Host => "host",
        }
    }
}

/// Error engine. `line`/`column` bersifat 1-based dan `None` bila posisi
/// tidak diketahui (misalnya error yang dibuat host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    line: Option<usize>,
    column: Option<usize>,
}

impl Error {
    /// Buat error tanpa posisi.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
        }
    }

    /// Buat error dengan posisi baris/kolom 1-based.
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

    /// Error dari host; posisi panggilan diisi interpreter bila belum ada.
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

    /// Isi posisi bila error belum memilikinya (dipakai interpreter untuk
    /// memberi konteks pada error host/builtin).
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
                write!(f, "baris {line}, kolom {column}: {}", self.message)
            }
            _ => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for Error {}
