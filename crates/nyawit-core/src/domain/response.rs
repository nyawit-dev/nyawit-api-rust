use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// What came back for a sent request, or why nothing did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: HashMap<String, String>,
    pub body: String,
    /// Decoded bytes read.
    pub body_size: usize,
    /// Body bytes read off the wire, before `Content-Encoding` was decoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire_size: Option<u64>,
    /// The body was too large to keep whole; `body` holds only a prefix.
    pub body_stored: bool,
    #[serde(default)]
    pub is_binary: bool,
    /// Raw bytes of a binary body, for the live response's preview only.
    /// Never persisted, so history and collections don't fill with blobs.
    #[serde(skip)]
    pub binary_data: Option<Vec<u8>>,
    pub duration_ms: u64,
    /// Measured phase split, when the transport could measure it:
    /// wait (send → response headers) and download (headers → body
    /// complete). DNS/TCP/TLS are inside wait — reqwest does not
    /// expose them separately, and inventing them would be a lie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<ResponseTiming>,
    pub error: Option<String>,
    /// The redirects followed to get here, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<Redirect>,
    /// Attempts made, counting retries (`1` = no retry happened).
    #[serde(default = "one_attempt", skip_serializing_if = "is_one_attempt")]
    pub attempts: u32,
    /// Where a large response was streamed to disk, with its size and
    /// SHA-256. Runtime only: the path is this machine's, so it is not
    /// persisted into history or collections.
    #[serde(skip)]
    pub file_path: Option<String>,
    #[serde(skip)]
    pub file_sha256: Option<String>,
}

/// The two phases of an exchange that are honestly measurable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseTiming {
    /// Send start until response headers arrived (connect, TLS and
    /// server think time included).
    pub wait_ms: u64,
    /// Headers arrived until the body finished downloading.
    pub download_ms: u64,
}

fn one_attempt() -> u32 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_one_attempt(attempts: &u32) -> bool {
    *attempts <= 1
}

/// A redirect that was followed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redirect {
    pub status: u16,
    /// Where it led.
    pub to: String,
}

/// The rich preview a binary response's content type calls for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryPreviewKind {
    Spreadsheet,
    /// A binary type with no richer preview than "Binary response".
    Other,
}

impl HttpResponse {
    /// Which preview `binary_data` should be rendered with, from Content-Type.
    pub fn binary_preview_kind(&self) -> BinaryPreviewKind {
        let content_type = self
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or_else(String::new, |(_, value)| value.to_ascii_lowercase());

        if content_type.contains("spreadsheet")
            || content_type.contains("ms-excel")
            || content_type.contains("opendocument.spreadsheet")
        {
            BinaryPreviewKind::Spreadsheet
        } else {
            BinaryPreviewKind::Other
        }
    }

    /// Whether the Content-Type is HTML.
    pub fn is_html(&self) -> bool {
        self.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("content-type")
                && value.to_ascii_lowercase().contains("text/html")
        })
    }
}
