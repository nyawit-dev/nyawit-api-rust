//! Extension runtime reconciliation and execution: centralized [`reconcile`],
//! health checks, metadata caching, and v0.4 `run-action` command dispatch.

use super::{AppState, Message, SidebarMsg, apply_data_extensions, display_name, ext_ui};

/// Outcome of a centralized [`reconcile`] pass.
#[derive(Debug, Default)]
#[allow(dead_code)]
pub(crate) struct ReconcileReport {
    pub(super) newly_corrupt: Vec<(String, String, String)>,
    pub(super) data_problem: Option<String>,
}

/// Centralized extension reconciliation: the single place that synchronizes
/// disk health, example-auth signer maps, enabled data extensions (themes,
/// icons, component styles, chrome slots), and cached manifest metadata
/// (`[[settings]]`, `[[views]]`, `README.md`).
pub(crate) fn reconcile(state: &mut AppState, prefer: Option<&str>) -> ReconcileReport {
    let newly_corrupt = refresh_health(state);
    let auth_record = state
        .extension_ui
        .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
        .cloned();
    let auth_healthy = auth_record.as_ref().is_none_or(|_| {
        !state
            .extension_ui
            .corrupt
            .contains_key(nyawit_extensions::EXAMPLE_AUTH_ID)
    });
    ext_ui::sync_example_auth_maps(
        &mut state.extension_enabled,
        &mut state.extension_grants,
        auth_record.as_ref(),
        state.extension_ui.installed.safe_mode(),
        auth_healthy,
    );
    let data_problem = apply_data_extensions(state, prefer);
    let ids: Vec<String> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .map(|r| r.id.clone())
        .collect();
    for id in ids {
        cache_extension_metadata(state, &id);
    }
    ReconcileReport {
        newly_corrupt,
        data_problem,
    }
}

/// Re-check every installed payload against its record and refresh the panel's
/// corrupt map. Returns extensions newly reading corrupt `(id, name, reason)`.
pub(super) fn refresh_health(state: &mut AppState) -> Vec<(String, String, String)> {
    let dir = state.data_dir.join("extensions");
    let mut corrupt = std::collections::BTreeMap::new();
    for record in state.extension_ui.installed.extensions() {
        if let Some(reason) =
            nyawit_extensions::check_installed_payload(&dir, record).corrupt_reason()
        {
            corrupt.insert(record.id.clone(), reason.to_owned());
        }
    }
    let newly: Vec<(String, String, String)> = corrupt
        .iter()
        .filter(|(id, _)| !state.extension_ui.corrupt.contains_key(*id))
        .map(|(id, reason)| (id.clone(), display_name(state, id), reason.clone()))
        .collect();
    state.extension_ui.corrupt = corrupt;
    newly
}

pub(super) fn corrupt_reason(state: &AppState, dir: &std::path::Path, id: &str) -> Option<String> {
    let record = state.extension_ui.installed(id)?;
    nyawit_extensions::check_installed_payload(dir, record)
        .corrupt_reason()
        .map(str::to_owned)
}

/// Enabled records of `kind`, ordered with `prefer` first, then defaults, then id.
pub(super) fn active_candidates(
    state: &AppState,
    kind: nyawit_extensions::ExtensionKind,
    prefer: Option<&str>,
) -> Vec<String> {
    let dir = state.data_dir.join("extensions");
    let mut ids: Vec<String> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| {
            state.extension_ui.installed.effective_enabled(&record.id)
                && !nyawit_extensions::is_extension_quarantined(&record.id)
                && (record.kind == kind
                    || nyawit_extensions::Manifest::from_path(
                        &dir.join(&record.id).join("extension.toml"),
                    )
                    .is_ok_and(|manifest| manifest.has_capability(kind)))
        })
        .map(|record| record.id.clone())
        .collect();
    ids.sort_by_key(|id| candidate_rank(id, prefer));
    ids
}

pub(super) fn candidate_rank(id: &str, prefer: Option<&str>) -> (usize, String) {
    let rank = if prefer == Some(id) {
        0
    } else if id == nyawit_extensions::THEME_FOREST_ID {
        1
    } else if id == nyawit_extensions::THEME_DAYLIGHT_ID {
        2
    } else if id == nyawit_extensions::ICONS_BASIC_ID {
        1
    } else {
        3
    };
    (rank, id.to_owned())
}

/// Cache `[[settings]]`, `[[views]]`, and `README.md` once so `view()` never
/// reads disk per frame.
pub(super) fn cache_extension_metadata(state: &mut AppState, id: &str) {
    let ext_dir = state.data_dir.join("extensions").join(id);
    let manifest_path = ext_dir.join("extension.toml");
    if let Ok(manifest) = nyawit_extensions::Manifest::from_path(&manifest_path) {
        if manifest.settings.is_empty() {
            state.sidebar.extension_settings_schema.remove(id);
        } else {
            state
                .sidebar
                .extension_settings_schema
                .insert(id.to_owned(), manifest.settings);
        }
        if manifest.views.is_empty() {
            state.sidebar.extension_views_schema.remove(id);
        } else {
            state
                .sidebar
                .extension_views_schema
                .insert(id.to_owned(), manifest.views);
        }
        if manifest.settings_pages.is_empty() {
            state.sidebar.extension_settings_pages_schema.remove(id);
        } else {
            state
                .sidebar
                .extension_settings_pages_schema
                .insert(id.to_owned(), manifest.settings_pages);
        }
        if manifest.activation.events.is_empty() {
            state.sidebar.extension_activation_events.remove(id);
        } else {
            state
                .sidebar
                .extension_activation_events
                .insert(id.to_owned(), manifest.activation.events);
        }
    }
    let readme_path = ext_dir.join("README.md");
    if let Ok(meta) = std::fs::metadata(&readme_path)
        && meta.len() <= 64 * 1024
        && let Ok(text) = std::fs::read_to_string(&readme_path)
    {
        let blocks = ext_ui::markdown_blocks(&text);
        if blocks.is_empty() {
            state.sidebar.extension_readmes.remove(id);
        } else {
            state
                .sidebar
                .extension_readmes
                .insert(id.to_owned(), blocks);
        }
    } else {
        state.sidebar.extension_readmes.remove(id);
    }
}

/// Build a safe, non-secret [`nyawit_extensions::V04HostContext`] snapshot
/// for `run-action`, `render-surface`, or `handle-ui-event`.
pub(super) fn build_v04_context(
    state: &AppState,
    extension_id: &str,
    surface: &str,
    granted: Vec<nyawit_extensions::Permission>,
) -> nyawit_extensions::V04HostContext {
    let mut vars = nyawit_extensions::Variables::new();
    crate::app::request_ops::inject_extension_settings(
        &mut vars,
        state.extension_ui.settings_values.get(extension_id),
    );
    let allowlist = nyawit_extensions::HttpAllowlist::new(
        state
            .extension_ui
            .http_allowlist
            .get(extension_id)
            .cloned()
            .unwrap_or_default(),
    );
    let allowed_cols = state
        .extension_ui
        .allowed_collections
        .get(extension_id)
        .cloned()
        .unwrap_or_default();
    let mut snapshot = std::collections::BTreeMap::new();
    for col in &state.collections {
        if allowed_cols.iter().any(|id| id == &col.id)
            && let Ok(json) = serde_json::to_string(col)
        {
            snapshot.insert(col.id.clone(), json);
        }
    }
    let mut ctx = nyawit_extensions::V04HostContext::new(extension_id.to_owned(), granted);
    ctx.variables = vars;
    ctx.storage_root = Some(state.data_dir.join("extension-storage"));
    ctx.http_allowlist = allowlist;
    ctx.allowed_collections = allowed_cols;
    ctx.collections = std::sync::Arc::new(std::sync::Mutex::new(snapshot));
    ctx.surface_context = nyawit_extensions::V04SurfaceContext {
        surface: surface.to_owned(),
        active_workspace: Some(state.workspace_dir.to_string_lossy().into_owned()),
        active_request_id: state
            .tabs
            .active_tab()
            .saved_as
            .as_ref()
            .map(|(_, req_id)| req_id.clone()),
        safe_mode: state.extension_ui.installed.safe_mode(),
    };
    ctx
}

/// Dispatch a command through `V04Extension::run_action` when the target
/// extension is an active, healthy `api-version = "0.4.x"` component.
pub(super) fn try_run_v04_command(
    state: &mut AppState,
    extension_id: &str,
    command_id: &str,
    title: &str,
) -> Option<iced::Task<Message>> {
    let record = state.extension_ui.installed(extension_id)?;
    if !state.extension_ui.installed.effective_enabled(extension_id)
        || nyawit_extensions::is_extension_quarantined(extension_id)
    {
        return None;
    }
    let ext_dir = state.data_dir.join("extensions").join(extension_id);
    let manifest = nyawit_extensions::Manifest::from_path(&ext_dir.join("extension.toml")).ok()?;
    if !record.manifest_within_grant(&manifest)
        || !nyawit_extensions::check_installed_payload(&state.data_dir.join("extensions"), record)
            .is_healthy()
    {
        return None;
    }
    if !manifest.api_version.starts_with("0.4.") {
        return None;
    }
    let entry = manifest.entry?;
    let wasm = std::fs::read(ext_dir.join(entry)).ok()?;
    let mut vars = nyawit_extensions::Variables::new();
    crate::app::request_ops::inject_extension_settings(
        &mut vars,
        state.extension_ui.settings_values.get(extension_id),
    );
    let allowlist = nyawit_extensions::HttpAllowlist::new(
        state
            .extension_ui
            .http_allowlist
            .get(extension_id)
            .cloned()
            .unwrap_or_default(),
    );
    let allowed_cols = state
        .extension_ui
        .allowed_collections
        .get(extension_id)
        .cloned()
        .unwrap_or_default();
    let mut snapshot = std::collections::BTreeMap::new();
    for col in &state.collections {
        if allowed_cols.iter().any(|id| id == &col.id)
            && let Ok(json) = serde_json::to_string(col)
        {
            snapshot.insert(col.id.clone(), json);
        }
    }
    let mut ctx = nyawit_extensions::V04HostContext::new(
        extension_id.to_owned(),
        record.granted_permissions.clone(),
    );
    ctx.variables = vars;
    ctx.storage_root = Some(state.data_dir.join("extension-storage"));
    ctx.http_allowlist = allowlist;
    ctx.allowed_collections = allowed_cols;
    ctx.collections = std::sync::Arc::new(std::sync::Mutex::new(snapshot));
    ctx.surface_context = nyawit_extensions::V04SurfaceContext {
        surface: "command".to_owned(),
        active_workspace: Some(state.workspace_dir.to_string_lossy().into_owned()),
        active_request_id: state
            .tabs
            .active_tab()
            .saved_as
            .as_ref()
            .map(|(_, req_id)| req_id.clone()),
        safe_mode: state.extension_ui.installed.safe_mode(),
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok();
    let rt_handle = tokio::runtime::Handle::try_current().ok();
    let handler_allowlist = ctx.http_allowlist.clone();
    ctx.http_handler = client.zip(rt_handle).map(|(client, handle)| {
        std::sync::Arc::new(
            move |method: &str, url: &str, headers: &[(String, String)], body: Option<&str>| {
                let parsed = reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|e| format!("invalid method {method:?}: {e}"))?;
                let allowlist = handler_allowlist.clone();
                let mut current_url = url.to_owned();
                let mut current_method = parsed;
                let mut current_body = body.map(str::to_owned);
                let mut strip_credentials = false;
                let mut previous_host = allowlist
                    .validate_url(&current_url)
                    .map_err(|e| e.to_string())?;
                let headers = headers.to_vec();
                let client = client.clone();
                let handle = handle.clone();
                handle.block_on(async move {
                    for hop in 0..=nyawit_extensions::MAX_HTTP_REDIRECTS {
                        let hop_headers = nyawit_extensions::sanitize_outbound_headers(
                            &headers,
                            strip_credentials,
                        )
                        .map_err(|e| e.to_string())?;
                        let mut req = client.request(current_method.clone(), &current_url);
                        for (k, v) in &hop_headers {
                            req = req.header(k, v);
                        }
                        if let Some(body) = &current_body {
                            req = req.body(body.clone());
                        }
                        let mut resp = req.send().await.map_err(|e| e.to_string())?;
                        let status = resp.status();
                        if status.is_redirection() {
                            let Some(location) = resp
                                .headers()
                                .get(reqwest::header::LOCATION)
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned)
                            else {
                                return Err(format!("redirect {status} without a Location header"));
                            };
                            if hop == nyawit_extensions::MAX_HTTP_REDIRECTS {
                                return Err(format!(
                                    "too many redirects (over {})",
                                    nyawit_extensions::MAX_HTTP_REDIRECTS
                                ));
                            }
                            let base = reqwest::Url::parse(&current_url)
                                .map_err(|e| format!("invalid URL {current_url:?}: {e}"))?;
                            let next = base
                                .join(&location)
                                .map_err(|e| format!("invalid redirect Location: {e}"))?;
                            let next_host = allowlist
                                .validate_url(next.as_str())
                                .map_err(|e| format!("redirect to {next} refused: {e}"))?;
                            if next_host != previous_host {
                                strip_credentials = true;
                            }
                            previous_host = next_host;
                            current_url = next.to_string();
                            if status.as_u16() == 303
                                || ((status.as_u16() == 301 || status.as_u16() == 302)
                                    && current_method != reqwest::Method::GET
                                    && current_method != reqwest::Method::HEAD)
                            {
                                current_method = reqwest::Method::GET;
                                current_body = None;
                            }
                            continue;
                        }
                        let resp_headers: Vec<(String, String)> = resp
                            .headers()
                            .iter()
                            .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_owned())))
                            .collect();
                        let mut bytes: Vec<u8> = Vec::new();
                        while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                            if bytes.len() + chunk.len()
                                > nyawit_extensions::MAX_HTTP_RESPONSE_BODY_BYTES
                            {
                                return Err(format!(
                                    "response body over the {} byte limit",
                                    nyawit_extensions::MAX_HTTP_RESPONSE_BODY_BYTES
                                ));
                            }
                            bytes.extend_from_slice(&chunk);
                        }
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        return Ok((status.as_u16(), resp_headers, text));
                    }
                    Err("too many redirects".to_owned())
                })
            },
        ) as nyawit_extensions::OutboundHttpHandler
    });

    let ext_id = extension_id.to_owned();
    let cmd = command_id.to_owned();
    let label = title.to_owned();
    Some(iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                let ext = nyawit_extensions::V04Extension::from_component_bytes(&wasm)?;
                let actions = ext.run_action(&cmd, "", ctx)?;
                Ok::<_, nyawit_extensions::ExtensionError>(actions)
            })
            .await
            .map_err(|e| format!("v0.4 task failed: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()))
        },
        move |res| match res {
            Ok(actions) => {
                nyawit_extensions::record_extension_success(&ext_id);
                Message::Sidebar(SidebarMsg::ExtensionUiActionsReady {
                    extension_id: ext_id,
                    title: label,
                    actions,
                })
            }
            Err(err) => {
                nyawit_extensions::record_extension_failure(&ext_id, &err);
                Message::Sidebar(SidebarMsg::ExtensionNoticeSet(format!(
                    "{label} failed: {err}"
                )))
            }
        },
    ))
}
