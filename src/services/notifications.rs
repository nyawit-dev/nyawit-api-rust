//! GitHub-backed notifications & announcements feed (Bruno-style).
//!
//! Fetches published releases from the project's GitHub repository so the
//! notifications bell only surfaces real updates/announcements from GitHub
//! rather than local transient app toasts.

use std::path::Path;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use serde::Deserialize;

use crate::app::{Notification, NotificationKind};

const NOTIFICATIONS_FEED_URL: &str =
    "https://raw.githubusercontent.com/nyawit-dev/nyawit-api-rust/master/notifications.json";
const RELEASES_API: &str =
    "https://api.github.com/repos/nyawit-dev/nyawit-api-rust/releases?per_page=15";
const TOKEN_VAR: &str = "NYAWIT_GITHUB_TOKEN";
const CACHE_FILE: &str = "notifications-cache.json";
const BODY_EXCERPT_CHARS: usize = 180;

#[derive(Deserialize)]
struct GhRelease {
    id: u64,
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

#[derive(Deserialize)]
struct FeedEntry {
    id: String,
    #[serde(default, alias = "type")]
    kind: Option<String>,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    url: Option<String>,
}

/// Load cached notifications from disk for offline startup.
pub fn load_cache(data_dir: &Path) -> Vec<Notification> {
    let path = data_dir.join(CACHE_FILE);
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    serde_json::from_slice::<Vec<Notification>>(&bytes).unwrap_or_default()
}

/// Persist the last fetched notifications list for offline use.
pub fn save_cache(data_dir: &Path, items: &[Notification]) {
    let path = data_dir.join(CACHE_FILE);
    if let Ok(json) = serde_json::to_vec_pretty(items) {
        let _ = std::fs::write(path, json);
    }
}

/// Fetch announcements from the static `notifications.json` feed on GitHub
/// (`master` branch, no API rate limit). Falls back to recent non-draft
/// GitHub Releases if the feed file is unavailable or returns no entries.
pub async fn fetch_github_notifications(current: &'static str) -> Result<Vec<Notification>, String> {
    let raw_client = reqwest::Client::builder()
        .user_agent(format!("nyawit/{current}"))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| e.to_string())?;
    if let Ok(resp) = raw_client.get(NOTIFICATIONS_FEED_URL).send().await
        && resp.status().is_success()
        && let Ok(text) = resp.text().await
        && let Ok(items) = parse_notifications_feed(&text)
        && !items.is_empty()
    {
        return Ok(items);
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    if let Ok(token) = std::env::var(TOKEN_VAR)
        && let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}"))
    {
        headers.insert(AUTHORIZATION, value);
    }
    let client = reqwest::Client::builder()
        .user_agent(format!("nyawit/{current}"))
        .default_headers(headers)
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(RELEASES_API)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let text = resp.text().await.map_err(|e| e.to_string())?;
    parse_github_releases(&text)
}

/// Parse the static `notifications.json` feed (array of entries).
pub fn parse_notifications_feed(json: &str) -> Result<Vec<Notification>, String> {
    let entries: Vec<FeedEntry> =
        serde_json::from_str(json).map_err(|e| format!("Invalid notifications.json: {e}"))?;
    Ok(entries
        .into_iter()
        .filter(|e| !e.id.trim().is_empty() && !e.title.trim().is_empty())
        .map(|e| Notification {
            id: e.id.trim().to_owned(),
            kind: e
                .kind
                .as_deref()
                .map(NotificationKind::parse_loose)
                .unwrap_or(NotificationKind::Info),
            title: e.title.trim().to_owned(),
            body: e.body.trim().to_owned(),
            published_at: e
                .published_at
                .trim()
                .get(..10)
                .unwrap_or(e.published_at.trim())
                .to_owned(),
            url: e
                .url
                .filter(|u| u.starts_with("https://") || u.starts_with("http://")),
            read: false,
        })
        .collect())
}

/// Parse GitHub Releases JSON into concise notification entries.
pub fn parse_github_releases(json: &str) -> Result<Vec<Notification>, String> {
    let releases: Vec<GhRelease> =
        serde_json::from_str(json).map_err(|e| format!("Invalid GitHub response: {e}"))?;
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft)
        .map(|r| {
            let base_title = r
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&r.tag_name);
            let title = if r.prerelease && !base_title.to_ascii_lowercase().contains("pre") {
                format!("{base_title} (pre-release)")
            } else {
                base_title.to_owned()
            };
            let published_at = r
                .published_at
                .as_deref()
                .and_then(|s| s.get(..10))
                .unwrap_or("")
                .to_owned();
            let body = compact_markdown(r.body.as_deref().unwrap_or(""));
            let url = r
                .html_url
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"));
            Notification {
                id: format!("gh-release-{}", r.id),
                kind: NotificationKind::Info,
                title,
                body,
                published_at,
                url,
                read: false,
            }
        })
        .collect())
}

fn compact_markdown(raw: &str) -> String {
    let cleaned: Vec<&str> = raw
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            trimmed
                .trim_start_matches('#')
                .trim_start_matches(['-', '*', '•'])
                .trim()
        })
        .filter(|line| !line.is_empty() && !line.starts_with("!["))
        .collect();
    let joined = cleaned.join(" · ");
    if joined.chars().count() <= BODY_EXCERPT_CHARS {
        joined
    } else {
        let mut cut: String = joined.chars().take(BODY_EXCERPT_CHARS).collect();
        cut.push('…');
        cut
    }
}

#[cfg(test)]
mod tests {
    use super::parse_github_releases;

    #[test]
    fn parses_releases_skips_drafts_and_formats_dates() {
        let json = r###"[
            {"id": 1, "tag_name": "v0.9.1", "name": "Nyawit API 0.9.1", "body": "## Changes\n- Fixed DPI\n- Faster git", "published_at": "2026-12-24T12:00:00Z", "html_url": "https://github.com/nyawit-dev/nyawit-api-rust/releases/tag/v0.9.1", "draft": false, "prerelease": false},
            {"id": 2, "tag_name": "v0.9.2", "draft": true},
            {"id": 3, "tag_name": "v0.9.3-rc1", "body": "", "published_at": "2026-12-25T00:00:00Z", "html_url": "javascript:alert(1)", "draft": false, "prerelease": true}
        ]"###;
        let items = parse_github_releases(json).expect("valid JSON");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "gh-release-1");
        assert_eq!(items[0].title, "Nyawit API 0.9.1");
        assert_eq!(items[0].published_at, "2026-12-24");
        assert_eq!(items[0].body, "Changes · Fixed DPI · Faster git");
        assert!(items[0].url.is_some());
        assert_eq!(items[1].title, "v0.9.3-rc1 (pre-release)");
        assert!(items[1].url.is_none(), "non-http URL must be dropped");
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_github_releases("not json").is_err());
    }

    #[test]
    fn parses_static_notifications_feed_json() {
        let json = r#"[
            {"id": "n-1", "kind": "security", "title": "Patch", "body": "Upgrade now", "published_at": "2026-12-24", "url": "https://github.com/nyawit-dev/nyawit-api-rust"},
            {"id": "", "title": "Ignored"},
            {"id": "n-2", "type": "warning", "title": "Unsafe link", "url": "javascript:alert(1)"},
            {"id": "n-3", "kind": "future-kind", "title": "Fallback info"}
        ]"#;
        let items = super::parse_notifications_feed(json).expect("valid feed");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "n-1");
        assert_eq!(items[0].kind, super::NotificationKind::Security);
        assert!(items[0].url.is_some());
        assert_eq!(items[1].kind, super::NotificationKind::Warning);
        assert!(items[1].url.is_none());
        assert_eq!(items[2].kind, super::NotificationKind::Info);
    }

    #[test]
    fn feed_url_points_to_master_and_cache_roundtrips() {
        assert!(super::NOTIFICATIONS_FEED_URL.contains("/master/notifications.json"));
        let dir = crate::test_support::TempDir::new("notif-cache");
        let items = vec![super::Notification {
            id: "c-1".into(),
            kind: super::NotificationKind::Warning,
            title: "Cached notice".into(),
            body: "Offline body".into(),
            published_at: "2026-12-25".into(),
            url: Some("https://github.com/nyawit-dev/nyawit-api-rust".into()),
            read: true,
        }];
        super::save_cache(dir.path(), &items);
        let loaded = super::load_cache(dir.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "c-1");
        assert_eq!(loaded[0].kind, super::NotificationKind::Warning);
        assert!(loaded[0].read);
    }
}
