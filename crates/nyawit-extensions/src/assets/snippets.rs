//! Snippet packs (kind `snippets`): data only, no permissions.
//! A pack ships `snippets.json` beside its `extension.toml`:
//!
//! ```json
//! {"snippets": [{"name": "Assert status 200", "prefix": "assert-200",
//!                "language": "nyawit", "body": "test(...)"}]}
//! ```
//!
//! The host only reads the pack when the extension is installed
//! and enabled; inserting a snippet is the user's click in the
//! script editor, never automatic.

use std::path::Path;

use serde::Deserialize;

use crate::error::{ExtensionError, Result};
use crate::manifest::{ExtensionKind, Manifest, valid_extension_id};

/// Largest `snippets.json` accepted. A snippet pack is text the
/// user inserts by hand; anything near this size is not one, and
/// the cap must bite before the file is loaded whole.
const MAX_SNIPPETS_BYTES: usize = 1024 * 1024;
/// Most snippets one pack may carry into the insert row.
const MAX_SNIPPETS: usize = 1024;

/// The default snippet pack from the registry. The id is a stable
/// registry/installed-folder key.
pub const SNIPPETS_BASIC_ID: &str = "dev.nyawit.snippets-basic";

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

impl Snippet {
    /// Whether this snippet belongs in the script editor's insert
    /// row: `language: "nyawit"` (the script language), plus the
    /// legacy `"javascript"` label older packs used for the same
    /// row, so an installed pack does not vanish on upgrade.
    pub fn is_script_snippet(&self) -> bool {
        self.language.eq_ignore_ascii_case("nyawit")
            || self.language.eq_ignore_ascii_case("javascript")
    }
}

#[derive(Debug, Deserialize)]
struct SnippetPack {
    snippets: Vec<Snippet>,
}

/// Parse a `snippets.json` payload. Entries without a name or a
/// body are dropped rather than failing the whole pack; a payload
/// that is not a pack at all is an error.
pub fn parse_snippets(bytes: &[u8]) -> Result<Vec<Snippet>> {
    if bytes.len() > MAX_SNIPPETS_BYTES {
        return Err(ExtensionError::InvalidCatalog(
            "snippets.json is too large".to_owned(),
        ));
    }
    let pack: SnippetPack = serde_json::from_slice(bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("snippets.json: {e}")))?;
    if pack.snippets.len() > MAX_SNIPPETS {
        return Err(ExtensionError::InvalidCatalog(
            "snippets.json carries too many snippets".to_owned(),
        ));
    }
    Ok(pack
        .snippets
        .into_iter()
        .filter(|snippet| !snippet.name.trim().is_empty() && !snippet.body.is_empty())
        .collect())
}

/// Load the snippets of the pack installed at
/// `extensions_dir/<id>/snippets.json`, after checking its
/// manifest really is that snippets extension (id and kind) —
/// a folder swapped under a record must not feed the insert
/// row, exactly as theme/icon packs are manifest-checked.
pub fn load_snippets(extensions_dir: &Path, id: &str) -> Result<Vec<Snippet>> {
    use std::io::Read as _;
    if !valid_extension_id(id) {
        return Err(ExtensionError::InvalidCatalog(format!(
            "invalid extension id {id:?}"
        )));
    }
    let manifest = Manifest::from_path(&extensions_dir.join(id).join("extension.toml"))?;
    if manifest.id != id || !manifest.has_capability(ExtensionKind::Snippets) {
        return Err(ExtensionError::InvalidCatalog(format!(
            "extension folder {id:?} holds {} ({}), not a snippets pack",
            manifest.id, manifest.kind
        )));
    }
    let files = manifest.snippets_paths();
    let files = if files.is_empty() {
        vec!["snippets.json"]
    } else {
        files
    };
    let mut all = Vec::new();
    for file in files {
        let path = extensions_dir.join(id).join(file);
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .and_then(|payload| {
                payload
                    .take(MAX_SNIPPETS_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| ExtensionError::InvalidCatalog(format!("{}: {e}", path.display())))?;
        all.extend(parse_snippets(&bytes)?);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_basic_pack_shape() {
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
        assert!(snippets[1].is_script_snippet());
        assert!(!snippets[0].is_script_snippet());
        let nyawit = parse_snippets(
            br#"{"snippets":[{"name":"Status","prefix":"s","language":"nyawit",
             "body":"test(\"ok\", response.status == 200);"}]}"#,
        )
        .expect("nyawit pack parses");
        assert!(nyawit[0].is_script_snippet());
    }

    #[test]
    fn rejects_a_non_pack_and_a_traversing_id() {
        assert!(parse_snippets(b"[]").is_err());
        assert!(parse_snippets(b"not json").is_err());
        assert!(load_snippets(Path::new("/tmp"), "../etc").is_err());
        // Oversized payloads are refused, not loaded whole.
        assert!(parse_snippets(&vec![b' '; MAX_SNIPPETS_BYTES + 1]).is_err());
    }

    #[test]
    fn load_requires_the_matching_snippets_manifest() {
        let dir = std::env::temp_dir().join(format!("nyawit-snippets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pack = dir.join("dev.example.snippet");
        std::fs::create_dir_all(&pack).expect("pack dir");
        std::fs::write(
            pack.join("snippets.json"),
            br#"{"snippets":[{"name":"One","body":"test()"}]}"#,
        )
        .expect("payload");
        // No manifest at all: the payload alone is not a pack.
        assert!(load_snippets(&dir, "dev.example.snippet").is_err());
        // A manifest for another kind/id does not vouch for it.
        std::fs::write(
            pack.join("extension.toml"),
            "id = \"dev.example.snippet\"\nname = \"Snippet\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Theme.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = []\n",
        )
        .expect("theme manifest");
        assert!(load_snippets(&dir, "dev.example.snippet").is_err());
        std::fs::write(
            pack.join("extension.toml"),
            "id = \"dev.example.snippet\"\nname = \"Snippet\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = []\n",
        )
        .expect("snippets manifest");
        assert_eq!(
            load_snippets(&dir, "dev.example.snippet")
                .expect("matching pack loads")
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
