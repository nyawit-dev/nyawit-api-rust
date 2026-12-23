//! `OAuth2` token sets, kept on this machine only.
//!
//! A token the browser or device flow obtains — above all the refresh
//! token, which outlives the access token and is traded for new ones —
//! must not live in the collection folder: that folder is shared,
//! exported and committed. This store is one JSON file under the
//! workspace's state root (app data, outside the workspace and
//! collection folders, like [`super::env_secrets`]), keyed by token
//! endpoint + client id, the identity a token set belongs to.
//!
//! Honest limit, the same as the environment-secret store: the values
//! are plain JSON protected by file permissions (0600, directory 0700
//! on Unix) and an atomic replace, not encryption. A key stored beside
//! the file would only be obfuscation, so this store does not pretend
//! otherwise. The access token also stays in the request's own field
//! (Bruno interoperability, and it is stripped from shared/exported
//! files); the refresh token and expiry live here so they survive a
//! save/reload without entering the project files.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const LOCAL_DIR: &str = ".nyawit";
const TOKENS_FILE: &str = "oauth-tokens.json";

/// One stored token set and the endpoint/client it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokenSet {
    pub token_url: String,
    pub client_id: String,
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// When the access token expires, seconds since the Unix epoch;
    /// `None` when the provider never said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
}

impl OAuthTokenSet {
    /// Whether the access token is missing or its known expiry has
    /// passed at `now_epoch_seconds` (the refresh-due rule).
    pub fn refresh_due(&self, now_epoch_seconds: u64) -> bool {
        nyawit_core::oauth::refresh_due(
            self.access_token.trim().is_empty(),
            self.expires_at,
            now_epoch_seconds,
        )
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TokensFile {
    #[serde(default = "version_one")]
    version: u32,
    #[serde(default)]
    tokens: Vec<OAuthTokenSet>,
}

fn version_one() -> u32 {
    1
}

fn tokens_path(state_root: &Path) -> PathBuf {
    state_root.join(LOCAL_DIR).join(TOKENS_FILE)
}

/// Every stored token set. A missing file is an empty store; a file
/// that cannot be parsed is an error, so a save never silently
/// overwrites token sets it could not read.
pub fn load(state_root: &Path) -> Result<Vec<OAuthTokenSet>, String> {
    let path = tokens_path(state_root);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let file: TokensFile =
        serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    Ok(file.tokens)
}

/// The token set for (`token_url`, `client_id`), if one is stored.
pub fn get(
    state_root: &Path,
    token_url: &str,
    client_id: &str,
) -> Result<Option<OAuthTokenSet>, String> {
    Ok(load(state_root)?
        .into_iter()
        .find(|set| set.token_url == token_url && set.client_id == client_id))
}

/// Stores `set`, replacing any set for the same endpoint + client. A
/// refresh response that carries no new refresh token keeps the stored
/// one (providers may or may not rotate it), so the caller can pass
/// the response through as-is.
pub fn put(state_root: &Path, mut set: OAuthTokenSet) -> Result<(), String> {
    let mut tokens = load(state_root)?;
    if set.refresh_token.as_deref().is_none_or(str::is_empty)
        && let Some(previous) = tokens
            .iter()
            .find(|old| old.token_url == set.token_url && old.client_id == set.client_id)
    {
        set.refresh_token.clone_from(&previous.refresh_token);
    }
    tokens.retain(|old| old.token_url != set.token_url || old.client_id != set.client_id);
    tokens.push(set);
    tokens.sort_by(|a, b| (&a.token_url, &a.client_id).cmp(&(&b.token_url, &b.client_id)));
    save(state_root, &tokens)
}

/// Drops the token set for (`token_url`, `client_id`) — after a
/// revocation, or when the provider says the refresh token is dead
/// (`invalid_grant`). Returns whether one was stored.
pub fn remove(state_root: &Path, token_url: &str, client_id: &str) -> Result<bool, String> {
    let mut tokens = load(state_root)?;
    let before = tokens.len();
    tokens.retain(|old| old.token_url != token_url || old.client_id != client_id);
    if tokens.len() == before {
        return Ok(false);
    }
    save(state_root, &tokens)?;
    Ok(true)
}

fn save(state_root: &Path, tokens: &[OAuthTokenSet]) -> Result<(), String> {
    let path = tokens_path(state_root);
    let dir = path.parent().expect("tokens path has a parent");
    crate::data_dir::create_private_dir(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let _ = crate::data_dir::restrict(dir, 0o700);
    let file = TokensFile {
        version: 1,
        tokens: tokens.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    // Belt and braces for the default workspace, whose folder is the
    // app-data directory itself: a repository rooted above this
    // directory must never stage the tokens file.
    let _ = std::fs::write(dir.join(".gitignore"), "*\n");
    write_private(&path, &text)
}

/// Atomic write with owner-only permissions from the moment the temp
/// file exists, so the tokens are never briefly world-readable.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(&tmp)
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(token_url: &str, client_id: &str, access: &str, refresh: Option<&str>) -> OAuthTokenSet {
        OAuthTokenSet {
            token_url: token_url.to_owned(),
            client_id: client_id.to_owned(),
            access_token: access.to_owned(),
            refresh_token: refresh.map(str::to_owned),
            expires_at: Some(1_700_003_600),
            scope: Some("read".to_owned()),
            token_type: Some("Bearer".to_owned()),
        }
    }

    #[test]
    fn put_get_replace_and_remove_round_trip() {
        let dir = nyawit_testkit::TempDir::new("oauth-tokens");
        let root = dir.path();
        assert_eq!(get(root, "https://idp/token", "cid").unwrap(), None);

        put(root, set("https://idp/token", "cid", "a1", Some("r1"))).unwrap();
        put(root, set("https://idp/token", "other", "a2", None)).unwrap();
        let got = get(root, "https://idp/token", "cid").unwrap().unwrap();
        assert_eq!(got.access_token, "a1");
        assert_eq!(got.refresh_token.as_deref(), Some("r1"));
        assert!(!got.refresh_due(1_700_000_000));
        assert!(got.refresh_due(1_700_003_600));

        // A refresh that returns no new refresh token keeps the old one.
        put(root, set("https://idp/token", "cid", "a3", None)).unwrap();
        let got = get(root, "https://idp/token", "cid").unwrap().unwrap();
        assert_eq!(got.access_token, "a3");
        assert_eq!(got.refresh_token.as_deref(), Some("r1"));

        // A rotated refresh token replaces it.
        put(root, set("https://idp/token", "cid", "a4", Some("r2"))).unwrap();
        let got = get(root, "https://idp/token", "cid").unwrap().unwrap();
        assert_eq!(got.refresh_token.as_deref(), Some("r2"));
        assert_eq!(load(root).unwrap().len(), 2);

        assert!(remove(root, "https://idp/token", "cid").unwrap());
        assert!(!remove(root, "https://idp/token", "cid").unwrap());
        assert_eq!(get(root, "https://idp/token", "cid").unwrap(), None);
        assert_eq!(load(root).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_tokens_file_and_directory_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = nyawit_testkit::TempDir::new("oauth-tokens-perms");
        put(
            dir.path(),
            set("https://idp/token", "cid", "a1", Some("r1")),
        )
        .unwrap();
        let path = tokens_path(dir.path());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "tokens file mode {mode:o}");
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "tokens dir mode {dir_mode:o}");
        assert_eq!(
            std::fs::read_to_string(path.parent().unwrap().join(".gitignore")).unwrap(),
            "*\n"
        );
    }

    #[test]
    fn a_corrupt_file_is_an_error_not_an_overwrite() {
        let dir = nyawit_testkit::TempDir::new("oauth-tokens-corrupt");
        let path = tokens_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not json").unwrap();
        assert!(load(dir.path()).is_err());
        assert!(put(dir.path(), set("https://idp/token", "cid", "a", None)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
    }
}
