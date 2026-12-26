//! Guards every commit and remote operation passes: remote URLs
//! that would run a command are refused, and a commit whose index
//! holds secret files or literal credentials is refused with the
//! files named (never the values), instead of publishing them.

use std::path::Path;

use git2::Repository;

use super::error::GitError;

/// Validates a remote URL before it is stored or contacted.
/// `ext::` (and any `scheme::` transport) runs an arbitrary
/// command as the transport, so it is refused wherever the URL
/// came from — typed, imported, or already sitting in `.git/config`
/// of a cloned folder. Option-shaped and control-carrying values
/// are refused too. Plain local paths and scp-like `git@host:path`
/// stay allowed, as do the network schemes git itself supports.
pub fn validate_remote_url(url: &str) -> Result<&str, GitError> {
    let url = url.trim();
    let refuse = |why: &str| {
        Err(GitError::Command(format!(
            "refusing remote URL {url:?}: {why}"
        )))
    };
    if url.is_empty() {
        return Err(GitError::Command("Enter the remote's URL first".to_owned()));
    }
    if url.starts_with('-') {
        return refuse("it looks like a command-line option");
    }
    if url.chars().any(char::is_control) {
        return refuse("it contains control characters");
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("ext::") || lower.contains("::") && !lower.contains("://") {
        return refuse("the ext:: transport runs a command");
    }
    if let Some((scheme, _)) = lower.split_once("://")
        && !matches!(scheme, "https" | "http" | "ssh" | "git" | "file")
    {
        return refuse("that scheme is not a git transport this app uses");
    }
    Ok(url)
}

/// Whether `path` (working-tree relative, `/`-separated) must
/// never be committed from this app: environment files, local app
/// state and migration backups, private keys and credential
/// stores. Tracked or not, staging one here is refused — the
/// terminal remains available for a deliberate exception.
pub fn is_forbidden_commit_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name.starts_with(".env")
        || lower.split('/').any(|part| part == ".nyawit")
        || name.starts_with("bru-backup-")
        || matches!(
            name,
            "id_rsa" | "id_ed25519" | "id_ecdsa" | "credentials" | ".git-credentials" | ".netrc"
        )
        || [".pem", ".key", ".p12", ".pfx", ".keystore"]
            .iter()
            .any(|ext| name.ends_with(ext))
}

/// One secret finding in a file about to be committed: the file
/// and what shape matched. Values are never carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretFinding {
    pub path: String,
    pub what: String,
}

impl std::fmt::Display for SecretFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.path, self.what)
    }
}

/// Secret shapes in `text`: private-key blocks, well-known token
/// prefixes, and credential keys with literal (non-placeholder)
/// values. Deliberately conservative — a false refusal names the
/// file and the user can move the value to a secret variable.
pub fn secret_findings_in_text(path: &str, text: &str) -> Vec<SecretFinding> {
    const KEYS: [&str; 12] = [
        "token",
        "password",
        "passwd",
        "secret",
        "clientsecret",
        "client_secret",
        "apikey",
        "api_key",
        "api-key",
        "authorization",
        "privatekey",
        "access_token",
    ];
    let mut findings = Vec::new();
    let mut push = |what: &str| {
        let finding = SecretFinding {
            path: path.to_owned(),
            what: what.to_owned(),
        };
        if !findings.contains(&finding) {
            findings.push(finding);
        }
    };
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY-----") {
        push("private key block");
    }
    for (prefix, what) in [
        ("ghp_", "GitHub token"),
        ("github_pat_", "GitHub token"),
        ("AKIA", "AWS access key id"),
        ("xoxb-", "Slack token"),
        ("xoxp-", "Slack token"),
        ("sk-proj-", "API secret key"),
        ("AIza", "Google API key"),
    ] {
        if text.contains(prefix) {
            push(what);
        }
    }
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key
            .trim()
            .trim_start_matches('-')
            .trim()
            .trim_matches('"')
            .to_ascii_lowercase();
        if !KEYS.contains(&key.as_str()) {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if value.is_empty()
            || matches!(value, "inherit" | "none" | "null" | "~" | "true" | "false")
            || (value.starts_with("{{") && value.ends_with("}}"))
            || value.starts_with('{')
            || value.starts_with('[')
        {
            continue;
        }
        if nyawit_core::secrets::is_secret_value(value) {
            push("literal credential value");
            break;
        }
    }
    findings
}

/// Every secret finding in the index as it stands: forbidden
/// paths staged, and literal credentials in staged blobs that
/// differ from HEAD (a secret already committed long ago does not
/// block every later commit; a newly staged one does).
pub(super) fn scan_index(repo: &Repository) -> Result<Vec<SecretFinding>, GitError> {
    let index = repo.index()?;
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut findings = Vec::new();
    for entry in index.iter() {
        let path = String::from_utf8_lossy(&entry.path).replace('\\', "/");
        if is_forbidden_commit_path(&path) {
            findings.push(SecretFinding {
                path: path.clone(),
                what: "secret/local-state file must not be committed".to_owned(),
            });
            continue;
        }
        let unchanged = head_tree
            .as_ref()
            .and_then(|tree| tree.get_path(Path::new(&path)).ok())
            .is_some_and(|head_entry| head_entry.id() == entry.id);
        if unchanged {
            continue;
        }
        if let Ok(blob) = repo.find_blob(entry.id)
            && blob.size() <= 2 * 1024 * 1024
        {
            let text = String::from_utf8_lossy(blob.content());
            findings.extend(secret_findings_in_text(&path, &text));
        }
    }
    findings.sort_by(|a, b| a.path.cmp(&b.path));
    findings.dedup();
    Ok(findings)
}

/// Refuses a commit whose index [`scan_index`] flags.
pub(super) fn refuse_secret_commit(repo: &Repository) -> Result<(), GitError> {
    let findings = scan_index(repo)?;
    if findings.is_empty() {
        return Ok(());
    }
    let named: Vec<String> = findings.iter().map(ToString::to_string).collect();
    Err(GitError::Command(format!(
        "refusing to commit secrets: {}. Move the values to secret environment variables ({{{{variables}}}} in the files), unstage the files, and commit again",
        named.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext_transport_and_option_urls_are_refused() {
        for url in [
            "ext::sh -c touch /tmp/pwned",
            "EXT::sh -c id",
            "fd::17",
            "--upload-pack=touch /tmp/pwned",
            "https://example.com/repo.git\n--upload-pack=x",
            "ftp://example.com/repo.git",
        ] {
            assert!(validate_remote_url(url).is_err(), "{url}");
        }
        for url in [
            "https://github.com/team/api.git",
            "git@github.com:team/api.git",
            "ssh://git@example.com/api.git",
            "/home/user/repos/api",
            "../api",
            "file:///home/user/repos/api",
        ] {
            assert!(validate_remote_url(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn forbidden_paths_and_secret_shapes() {
        for path in [
            ".env",
            ".env.production",
            "collections/api/.env.local",
            ".nyawit/bru-backup-20261227/ping.bru",
            "certs/server.pem",
            "id_ed25519",
        ] {
            assert!(is_forbidden_commit_path(path), "{path}");
        }
        for path in ["ping.yml", "environments/dev.yml", "docs/env.md"] {
            assert!(!is_forbidden_commit_path(path), "{path}");
        }
        assert_eq!(
            secret_findings_in_text("ping.yml", "auth:\n  token: literal-secret\n").len(),
            1
        );
        assert!(secret_findings_in_text("ping.yml", "auth:\n  token: \"{{token}}\"\n").is_empty());
        assert!(secret_findings_in_text("ping.yml", "auth: inherit\n").is_empty());
        assert_eq!(
            secret_findings_in_text("k.txt", "-----BEGIN PRIVATE KEY-----\nabc\n").len(),
            1
        );
    }

    #[test]
    fn commit_refuses_env_and_literal_secrets_but_commits_clean_files() {
        let dir = nyawit_testkit::TempDir::new("git-secret-guard");
        let root = dir.path();
        super::super::init(root).unwrap();
        let identity = super::super::GitIdentity {
            name: "Test".to_owned(),
            email: "test@example.com".to_owned(),
        };
        std::fs::write(root.join("ping.yml"), "info:\n  name: Ping\n").unwrap();
        std::fs::write(root.join(".env"), "TOKEN=literal\n").unwrap();
        let preview = super::super::commit_preview(root).unwrap();
        assert!(
            preview.secret_findings.iter().any(|f| f.path == ".env"),
            "{preview:?}"
        );
        // .env is never staged by the add-everything commit, so
        // the clean file commits and .env stays untracked.
        super::super::commit(root, &identity, "clean").unwrap();
        let status = super::super::status(root).unwrap();
        assert!(status.changes.iter().any(|c| c.path == ".env"));
        // A literal auth secret in a tracked-shape file refuses.
        std::fs::write(
            root.join("ping.yml"),
            "http:\n  auth:\n    token: literal-secret-value\n",
        )
        .unwrap();
        let err = super::super::commit(root, &identity, "secret")
            .expect_err("literal secret must refuse the commit");
        assert!(err.to_string().contains("ping.yml"), "{err}");
        assert!(!err.to_string().contains("literal-secret-value"), "{err}");
        // Placeholder commits fine.
        std::fs::write(
            root.join("ping.yml"),
            "http:\n  auth:\n    token: \"{{token}}\"\n",
        )
        .unwrap();
        super::super::commit(root, &identity, "placeholder").unwrap();
        // A subfolder is tracked by the parent, not "not a repo".
        let sub = root.join("collections/api");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(matches!(
            super::super::repo_context(&sub),
            super::super::RepoContext::TrackedByParent { .. }
        ));
    }
}
