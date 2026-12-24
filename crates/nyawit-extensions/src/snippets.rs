//! Snippet packs (kind `snippets`): data only, no permissions.
//! A pack ships `snippets.json` beside its `extension.toml`:
//!
//! ```json
//! {"snippets": [{"name": "Assert status 200", "prefix": "assert-200",
//!                "language": "javascript", "body": "test(...)"}]}
//! ```
//!
//! The host only reads the pack when the extension is installed
//! and enabled; inserting a snippet is the user's click in the
//! script editor, never automatic.

use std::path::Path;

use serde::Deserialize;

use crate::error::{ExtensionError, Result};
use crate::manifest::valid_extension_id;

/// The default snippet pack from the registry.
pub const SNIPPETS_DASAR_ID: &str = "dev.nyawit.snippets-dasar";

/// One insertable snippet from a pack.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Snippet {
    pub name: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub language: String,
    pub body: String,
}

#[derive(Debug, Deserialize)]
struct SnippetPack {
    snippets: Vec<Snippet>,
}

/// Parse a `snippets.json` payload. Entries without a name or a
/// body are dropped rather than failing the whole pack; a payload
/// that is not a pack at all is an error.
pub fn parse_snippets(bytes: &[u8]) -> Result<Vec<Snippet>> {
    let pack: SnippetPack = serde_json::from_slice(bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("snippets.json: {e}")))?;
    Ok(pack
        .snippets
        .into_iter()
        .filter(|snippet| !snippet.name.trim().is_empty() && !snippet.body.is_empty())
        .collect())
}

/// Load the snippets of the pack installed at
/// `extensions_dir/<id>/snippets.json`.
pub fn load_snippets(extensions_dir: &Path, id: &str) -> Result<Vec<Snippet>> {
    if !valid_extension_id(id) {
        return Err(ExtensionError::InvalidCatalog(format!(
            "invalid extension id {id:?}"
        )));
    }
    let path = extensions_dir.join(id).join("snippets.json");
    let bytes = std::fs::read(&path)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("{}: {e}", path.display())))?;
    parse_snippets(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_dasar_pack_shape() {
        let json = br#"{"snippets":[
            {"name":"JSON body","prefix":"json-body","language":"json","body":"{}"},
            {"name":"Assert status 200","prefix":"assert-200","language":"javascript",
             "body":"test('status is 200', function () {});"},
            {"name":"","prefix":"x","language":"javascript","body":"dropped"},
            {"name":"Empty","prefix":"y","language":"javascript","body":""}
        ]}"#;
        let snippets = parse_snippets(json).expect("pack parses");
        assert_eq!(snippets.len(), 2);
        assert_eq!(snippets[1].prefix, "assert-200");
        assert_eq!(snippets[1].language, "javascript");
    }

    #[test]
    fn rejects_a_non_pack_and_a_traversing_id() {
        assert!(parse_snippets(b"[]").is_err());
        assert!(parse_snippets(b"not json").is_err());
        assert!(load_snippets(Path::new("/tmp"), "../etc").is_err());
    }
}
