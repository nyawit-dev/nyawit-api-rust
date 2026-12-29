use iced::Task;

use crate::app::AppState;
use crate::message::{McpPermission, Message, SettingsMsg, TlsOption};
use crate::services::http::TlsPin;

const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 2.0;

pub(super) fn handle(state: &mut AppState, msg: SettingsMsg) -> Task<Message> {
    match msg {
        SettingsMsg::PageSelected(page) => {
            state.settings_page = Some(page);
            state.keybinding_capture = None;
            state.chrome.open_menu = None;
            state.sidebar.context_menu = None;
            state.sidebar.extension_notice = None;
            state.version_panel_open = false;
            state.notifications_panel_open = false;
            state.git.branch_popup_open = false;
            state.palette_open = false;
            // Same reasoning as the palette: a variable hover card or
            // a global search left open sits in the modal chain above
            // Settings, so the gear looked dead while Settings was in
            // fact open underneath it.
            state.chrome.variable_hover = None;
            state.global_search = None;
        }
        SettingsMsg::Closed => {
            state.settings_page = None;
            state.keybinding_capture = None;
        }
        SettingsMsg::ThemeChanged(idx) => {
            state.theme_idx = idx;
            crate::ui::theme::Palette::set_theme_idx(idx);
            // Picking a built-in theme only clears the active theme variant;
            // theme extension packages stay enabled so all of their variants
            // remain selectable right here in Settings -> Appearance.
            state.extension_ui.active_theme = None;
            state.extension_ui.theme_prefers_builtin = true;
            crate::ui::theme::Palette::clear_extension_theme();
            for tab in &mut state.tabs.tabs {
                tab.sync_editor_themes();
            }
            if let Some(diff) = &mut state.git_diff {
                if let Some(editor) = &mut diff.before {
                    editor.sync_theme();
                }
                if let Some(editor) = &mut diff.after {
                    editor.sync_theme();
                }
            }
        }
        SettingsMsg::ExtensionThemeSelected { extension_id, path } => {
            if let Some((_, _, name, payload)) = state
                .extension_ui
                .available_themes
                .iter()
                .find(|(id, p, _, _)| id == &extension_id && p == &path)
                .cloned()
            {
                state.extension_ui.active_theme = Some((extension_id.clone(), path));
                state.extension_ui.theme_prefers_builtin = false;
                crate::ui::theme::Palette::set_extension_theme(&extension_id, &name, &payload);
                for tab in &mut state.tabs.tabs {
                    tab.sync_editor_themes();
                }
                if let Some(diff) = &mut state.git_diff {
                    if let Some(editor) = &mut diff.before {
                        editor.sync_theme();
                    }
                    if let Some(editor) = &mut diff.after {
                        editor.sync_theme();
                    }
                }
            }
        }
        SettingsMsg::ExtensionIconsSelected(selection) => match selection {
            Some((extension_id, path)) => {
                if let Some((_, _, _, pack)) = state
                    .extension_ui
                    .available_icons
                    .iter()
                    .find(|(id, p, _, _)| id == &extension_id && p == &path)
                    .cloned()
                {
                    state.extension_ui.active_icons = Some((extension_id.clone(), path));
                    state.extension_ui.icons_prefers_builtin = false;
                    crate::ui::icons::set_extension_icons(&extension_id, pack);
                }
            }
            None => {
                state.extension_ui.active_icons = None;
                state.extension_ui.icons_prefers_builtin = true;
                crate::ui::icons::clear_extension_icons();
            }
        },
        SettingsMsg::ExtensionComponentStyleSelected(selection) => match selection {
            Some((extension_id, path)) => {
                if let Some((_, _, _, payload)) = state
                    .extension_ui
                    .available_component_styles
                    .iter()
                    .find(|(id, p, _, _)| id == &extension_id && p == &path)
                    .cloned()
                {
                    state.extension_ui.active_component_style = Some((extension_id.clone(), path));
                    crate::ui::components::style_override::set_component_style(
                        &extension_id,
                        &payload,
                    );
                }
            }
            None => {
                state.extension_ui.active_component_style = None;
                crate::ui::components::style_override::clear_component_style();
            }
        },
        SettingsMsg::ExtensionSnippetPackToggled(extension_id) => {
            if !state
                .extension_ui
                .disabled_snippet_packs
                .remove(&extension_id)
            {
                state
                    .extension_ui
                    .disabled_snippet_packs
                    .insert(extension_id);
            }
        }
        SettingsMsg::ExtensionComponentSlotSelected { slot, extension_id } => {
            match extension_id {
                Some(id) => {
                    state.extension_ui.active_component_slots.insert(slot, id);
                }
                None => {
                    state.extension_ui.active_component_slots.remove(&slot);
                }
            }
            crate::app::update::sidebar::refresh_component_slots(state);
        }
        SettingsMsg::ExtensionDefaultAuthSelected(selection) => {
            state.extension_ui.default_auth_extension = selection;
        }
        SettingsMsg::LayoutDirectionToggled => {
            state.horizontal_layout = !state.horizontal_layout;
            // Switching orientation only re-arranges the panes
            // (Bruno/Postman): a pane folded by dragging its divider
            // to the edge in the old orientation must not stay
            // hidden and look like the toggle closed the tab.
            state.window_prefs.request_collapsed = false;
            state.window_prefs.response_collapsed = false;
        }
        SettingsMsg::ReducedMotionToggled => {
            state.reduced_motion = !state.reduced_motion;
            crate::ui::components::animated_icon::set_reduced_motion(state.reduced_motion);
        }
        SettingsMsg::AlwaysOpenNewTabToggled => {
            state.always_open_new_tab = !state.always_open_new_tab;
        }
        SettingsMsg::ZoomSelected(scale) => {
            state.ui_scale = scale.clamp(MIN_ZOOM, MAX_ZOOM);
            state.chrome.open_menu = None;
        }
        SettingsMsg::DefaultTimeoutChanged(v) => {
            state.default_timeout_ms = v.trim().parse().unwrap_or(0);
            state.default_timeout_text = v;
        }
        SettingsMsg::GitNameChanged(name) => state.git_user_name = name,
        SettingsMsg::GitEmailChanged(email) => state.git_user_email = email,
        SettingsMsg::GlobalPreRequestScriptEdited(action) => {
            state.global_pre_request_editor.perform(action);
        }
        SettingsMsg::GlobalTestScriptEdited(action) => state.global_test_editor.perform(action),
        SettingsMsg::TlsOptionToggled(option) => toggle_tls(state, option),
        SettingsMsg::TlsCaCertPathChanged(v) => {
            state.tls_options.ca_cert_path = path_from_input(&v);
            state.invalidate_http_client();
        }
        SettingsMsg::TlsClientCertPathChanged(v) => {
            state.tls_options.client_cert_path = path_from_input(&v);
            state.invalidate_http_client();
        }
        SettingsMsg::TlsClientKeyPathChanged(v) => {
            state.tls_options.client_key_path = path_from_input(&v);
            state.invalidate_http_client();
        }
        // The normal client is untouched: a PAC proxy client is built per
        // send from the decision for that request (see `services::pac`).
        SettingsMsg::PacUrlChanged(v) => {
            state.pac_url = crate::services::pac::normalize_pac_url(&v);
            state.pac_url_input = v;
        }
        SettingsMsg::KeybindingEdited(id, text) => edit_keybinding(state, &id, text),
        SettingsMsg::KeybindingCaptureStarted(id) => {
            use crate::ui::settings::shortcuts;
            if shortcuts::is_editable(&id) {
                state.keybinding_capture = if state.keybinding_capture.as_deref() == Some(&id) {
                    None
                } else {
                    Some(id)
                };
                state.keybinding_error = None;
            }
        }
        SettingsMsg::KeybindingCaptured(chord) => capture_keybinding(state, &chord),
        SettingsMsg::KeybindingDisabled(id) => {
            apply_binding_change(
                state,
                &id,
                crate::ui::settings::shortcuts::BindingChange::Disabled,
            );
        }
        SettingsMsg::KeybindingReset(id) => {
            apply_binding_change(
                state,
                &id,
                crate::ui::settings::shortcuts::BindingChange::Stock,
            );
        }
        SettingsMsg::KeybindingsReset => {
            state.keybindings.clear();
            state.keybinding_drafts.clear();
            state.keybinding_error = None;
            state.keybinding_capture = None;
        }
        #[cfg(feature = "self-update")]
        SettingsMsg::AutoCheckUpdatesToggled => {
            state.auto_check_updates = !state.auto_check_updates;
        }
        SettingsMsg::McpEnabledToggled => {
            // The switch is off by default; this flip is the
            // human's own choice, recorded so it sticks.
            mcp_update(state, |config| {
                config.enabled = !config.enabled;
                config.enabled_chosen = true;
            });
        }
        SettingsMsg::McpCollectionToggled(id) => mcp_toggle_collection(state, &id),
        SettingsMsg::McpPermissionToggled(handle, permission) => {
            mcp_update(state, |config| {
                if let Some(allowed) = config.collections.iter_mut().find(|c| c.handle == handle) {
                    let p = &mut allowed.permissions;
                    match permission {
                        McpPermission::Read => p.read = !p.read,
                        McpPermission::Write => p.write = !p.write,
                        McpPermission::Delete => p.delete = !p.delete,
                        McpPermission::Send => p.send = !p.send,
                        McpPermission::Ui => p.ui = !p.ui,
                        McpPermission::ReadOnly => p.read_only = !p.read_only,
                        McpPermission::GetOnly => p.send_get_only = !p.send_get_only,
                        McpPermission::LocalhostAnyPort => {
                            p.send_localhost_any_port = !p.send_localhost_any_port;
                        }
                        McpPermission::PrivateHosts => {
                            p.allow_private_hosts = !p.allow_private_hosts;
                        }
                    }
                }
            });
        }
        SettingsMsg::McpAllowedHostsChanged(handle, text) => {
            state.mcp_hosts_drafts.insert(handle.clone(), text.clone());
            mcp_update(state, |config| {
                if let Some(allowed) = config.collections.iter_mut().find(|c| c.handle == handle) {
                    allowed.permissions.allowed_hosts = text
                        .split(',')
                        .map(|host| host.trim().to_owned())
                        .filter(|host| !host.is_empty())
                        .collect();
                }
            });
        }
        SettingsMsg::McpCopyConfig => return mcp_copy_config(state, false),
        SettingsMsg::McpCopyStdioConfig => return mcp_copy_config(state, true),
        SettingsMsg::McpCopyAgentConfig(agent, stdio) => {
            return mcp_copy_agent_config(state, &agent, stdio);
        }
        SettingsMsg::McpFrontendPreset(handle) => {
            mcp_update(state, |config| {
                if let Some(allowed) = config.collections.iter_mut().find(|c| c.handle == handle) {
                    let hosts = allowed.permissions.allowed_hosts.clone();
                    allowed.permissions = nyawit_commands::frontend_preset();
                    allowed.permissions.allowed_hosts = hosts;
                }
            });
            state.status_message = Some(
                "Preset applied: AI may read, write and send to localhost for this collection (no delete, no UI)"
                    .to_owned(),
            );
        }
        SettingsMsg::McpTestConnection => mcp_test_connection(state),
        SettingsMsg::McpWhenClosedChanged(choice) => {
            mcp_update(state, |config| config.when_closed = choice);
        }
        SettingsMsg::McpRegenerateToken => {
            mcp_update(state, |config| {
                config.token = nyawit_commands::new_token();
                config.generation = config.generation.wrapping_add(1);
            });
            state.status_message =
                Some("New MCP token issued; copy the configuration again".to_owned());
        }
        SettingsMsg::McpDisconnectAll => {
            mcp_update(state, |config| {
                config.collections.clear();
                config.generation = config.generation.wrapping_add(1);
            });
            state.mcp_hosts_drafts.clear();
            state.status_message =
                Some("All AI access disconnected and every collection unchecked".to_owned());
        }
        SettingsMsg::CookieRemoved(index) => {
            let mut jar = state.cookie_jar.snapshot();
            if jar.remove_at(index) {
                state.cookie_jar.replace(jar);
            }
        }
        SettingsMsg::CookiesCleared => {
            state
                .cookie_jar
                .replace(nyawit_core::cookies::CookieJar::default());
            state.status_message = Some("Cookie jar cleared".to_owned());
        }
        SettingsMsg::CookieDraftChanged(field, value) => {
            use crate::message::CookieDraftField;
            let index = match field {
                CookieDraftField::Name => 0,
                CookieDraftField::Value => 1,
                CookieDraftField::Domain => 2,
                CookieDraftField::Path => 3,
            };
            state.cookie_draft[index] = value;
        }
        SettingsMsg::CookieAdded => {
            let [name, value, domain, path] = &state.cookie_draft;
            let domain = domain.trim().trim_start_matches('.').to_ascii_lowercase();
            if name.trim().is_empty() || domain.is_empty() {
                state.status_message =
                    Some("A cookie needs at least a name and a domain".to_owned());
            } else {
                let mut jar = state.cookie_jar.snapshot();
                jar.upsert(nyawit_core::cookies::Cookie {
                    name: name.trim().to_owned(),
                    value: value.clone(),
                    domain,
                    path: if path.trim().starts_with('/') {
                        path.trim().to_owned()
                    } else {
                        "/".to_owned()
                    },
                    secure: false,
                    http_only: false,
                    host_only: true,
                    expires_at: None,
                });
                state.cookie_jar.replace(jar);
                state.cookie_draft = Default::default();
                state.status_message = Some("Cookie added to the jar".to_owned());
            }
        }
        SettingsMsg::LocaleChanged(locale) => {
            // The live locale is `crate::i18n`'s global one (see the `locale`
            // field on `AppSession`); the next save/autosave persists it.
            crate::i18n::set_locale(&crate::state::session::normalize_locale(&locale));
        }
    }
    Task::none()
}

fn toggle_tls(state: &mut AppState, option: TlsOption) {
    let tls = &mut state.tls_options;
    match option {
        TlsOption::AcceptInvalidCerts => tls.accept_invalid_certs = !tls.accept_invalid_certs,
        TlsOption::Http1Only => tls.http1_only = !tls.http1_only,
        TlsOption::ForceTls12 => tls.pin = toggled_pin(tls.pin, TlsPin::Tls12),
        TlsOption::ForceTls13 => tls.pin = toggled_pin(tls.pin, TlsPin::Tls13),
    }
    // The client owns its TLS config and pool, so a change needs a new one.
    state.invalidate_http_client();
}

/// One chord field's text. The text itself is kept as the draft either way;
/// the binding only moves once it parses (or is cleared, disabling the
/// action), so a half-typed chord never fires half-way. A canonical chord
/// that merely restates the stock one drops the override instead.
fn edit_keybinding(state: &mut AppState, id: &str, text: String) {
    use crate::ui::settings::shortcuts;
    if !shortcuts::is_editable(id) {
        return;
    }
    state.keybinding_drafts.insert(id.to_owned(), text.clone());
    match shortcuts::parse_chord(&text) {
        Ok(None) => {
            apply_binding_change(state, id, shortcuts::BindingChange::Disabled);
        }
        Ok(Some(canonical)) => {
            if apply_binding_change(
                state,
                id,
                shortcuts::BindingChange::Chord(canonical.clone()),
            ) {
                let shown =
                    shortcuts::normalize_chord_for_action(id, &canonical).unwrap_or(canonical);
                state.keybinding_drafts.insert(id.to_owned(), shown);
            }
        }
        Err(error) => state.keybinding_error = Some(error),
    }
}

/// A real key press while capturing. Escape cancels capture, except when
/// capturing Close dialog itself, where Escape is the chord being set
/// (the Capture button cancels instead). Invalid or conflicting chords
/// keep capture alive so another press can replace them.
fn capture_keybinding(state: &mut AppState, chord: &str) {
    use crate::ui::settings::shortcuts;
    let Some(id) = state.keybinding_capture.clone() else {
        return;
    };
    if chord == "escape" && id != "close_dialog" {
        state.keybinding_capture = None;
        state.keybinding_error = None;
        return;
    }
    match shortcuts::parse_chord(chord) {
        Ok(Some(canonical)) => {
            if apply_binding_change(state, &id, shortcuts::BindingChange::Chord(canonical)) {
                state.keybinding_capture = None;
            }
        }
        Ok(None) => {}
        Err(error) => state.keybinding_error = Some(error),
    }
}

/// Applies a validated binding change; returns whether it landed.
fn apply_binding_change(
    state: &mut AppState,
    id: &str,
    change: crate::ui::settings::shortcuts::BindingChange,
) -> bool {
    use crate::ui::settings::shortcuts;
    match shortcuts::validate_binding(&state.keybindings, id, change) {
        Ok(bindings) => {
            state.keybindings = bindings;
            state.keybinding_drafts.remove(id);
            if id == "next_tab" {
                state.keybinding_drafts.remove("previous_tab");
            }
            state.keybinding_error = None;
            state.session_dirty = true;
            state.session_autosave_pending = true;
            true
        }
        Err(error) => {
            state.keybinding_error = Some(error);
            false
        }
    }
}

/// A typed PEM path, or `None` when the field is blank: an empty field
/// means "no custom file", not a file named "". Whitespace around a pasted
/// path is never part of it.
fn path_from_input(v: &str) -> Option<std::path::PathBuf> {
    let trimmed = v.trim();
    (!trimmed.is_empty()).then(|| std::path::PathBuf::from(trimmed))
}

/// Selecting the active pin clears it; selecting another replaces it.
fn toggled_pin(current: TlsPin, selected: TlsPin) -> TlsPin {
    if current == selected {
        TlsPin::Any
    } else {
        selected
    }
}

/// Where the MCP choices live: the same app-data dir the MCP server
/// reads, honoring the same override the server honors.
pub(crate) fn mcp_dir(state: &AppState) -> std::path::PathBuf {
    std::env::var(nyawit_commands::STATE_DIR_ENV)
        .ok()
        .filter(|dir| !dir.trim().is_empty())
        .map_or_else(|| state.data_dir.clone(), std::path::PathBuf::from)
}

/// Loads, mutates and saves the MCP config, ensuring a token exists so
/// the copied configuration always works. The server re-reads this
/// file on every tool call, so every change here applies immediately,
/// mid-session included.
fn mcp_update(state: &mut AppState, change: impl FnOnce(&mut nyawit_commands::McpConfig)) {
    let dir = mcp_dir(state);
    let mut config = match nyawit_commands::load_config(&dir) {
        Ok(config) => config,
        Err(e) => {
            state.status_message = Some(e);
            return;
        }
    };
    if config.token.is_empty() {
        config.token = nyawit_commands::new_token();
    }
    change(&mut config);
    if let Err(e) = nyawit_commands::save_config(&dir, &config) {
        state.status_message = Some(e);
    }
}

fn mcp_toggle_collection(state: &mut AppState, id: &str) {
    let Some(root) = state.folder_collections.get(id).cloned() else {
        state.status_message = Some(
            "Only folder collections can be controlled by AI; this one has no folder".to_owned(),
        );
        return;
    };
    let name = state
        .collections
        .iter()
        .find(|c| c.id == id)
        .map_or_else(|| "Collection".to_owned(), |c| c.name.clone());
    let handle = nyawit_commands::handle_for(&root);
    mcp_update(state, |config| {
        if let Some(index) = config.collections.iter().position(|c| c.handle == handle) {
            // Unchecking is immediate revocation for that collection.
            config.collections.remove(index);
        } else {
            config.collections.push(nyawit_commands::AllowedCollection {
                handle,
                name,
                path: root,
                permissions: nyawit_commands::Permissions::default(),
            });
        }
    });
}

fn mcp_copy_config(state: &mut AppState, stdio: bool) -> Task<Message> {
    mcp_update(state, |_| {});
    let config = match nyawit_commands::load_config(&mcp_dir(state)) {
        Ok(config) => config,
        Err(e) => {
            state.status_message = Some(e);
            return Task::none();
        }
    };
    let text = if stdio {
        // PhotoCraft-style: the bridge reads agent-connection.json
        // before every tool call, so the configuration holds no
        // port or token and survives app restarts.
        let exe = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.parent().map(|dir| {
                    dir.join(if cfg!(windows) {
                        "nyawit-cli.exe"
                    } else {
                        "nyawit-cli"
                    })
                })
            })
            .map_or_else(
                || "nyawit-cli".to_owned(),
                |path| path.to_string_lossy().into_owned(),
            );
        serde_json::json!({
            "mcpServers": {
                "nyawit-api": { "command": exe, "args": ["mcp"] }
            }
        })
    } else {
        // This app itself is the MCP server while it is open.
        let url = state
            .mcp_server_url
            .clone()
            .unwrap_or_else(|| format!("http://127.0.0.1:{}/mcp", config.control_port));
        serde_json::json!({
            "mcpServers": {
                "nyawit-api": {
                    "type": "http",
                    "url": url,
                    "headers": { "Authorization": format!("Bearer {}", config.token) },
                }
            }
        })
    };
    state.status_message =
        Some("MCP configuration copied; paste it into your AI agent's MCP settings".to_owned());
    iced::clipboard::write::<Message>(serde_json::to_string_pretty(&text).unwrap_or_default())
}

/// The stdio bridge executable path, beside this app.
fn mcp_stdio_exe() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.parent().map(|dir| {
                dir.join(if cfg!(windows) {
                    "nyawit-cli.exe"
                } else {
                    "nyawit-cli"
                })
            })
        })
        .map_or_else(
            || "nyawit-cli".to_owned(),
            |path| path.to_string_lossy().into_owned(),
        )
}

fn mcp_copy_agent_config(state: &mut AppState, agent: &str, stdio: bool) -> Task<Message> {
    mcp_update(state, |_| {});
    let config = match nyawit_commands::load_config(&mcp_dir(state)) {
        Ok(config) => config,
        Err(e) => {
            state.status_message = Some(e);
            return Task::none();
        }
    };
    let url = state
        .mcp_server_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/mcp", config.control_port));
    let exe = mcp_stdio_exe();
    let text =
        nyawit_commands::agent_config(agent, &url, &config.token, stdio.then_some(exe.as_str()));
    state.status_message = Some(format!(
        "MCP configuration for {agent} copied; paste it into its MCP settings"
    ));
    iced::clipboard::write::<Message>(text)
}

/// An honest readiness check: it verifies this side (switch,
/// checked collections, token, server address, last agent call).
/// It cannot dial the agent; the agent connects to us.
fn mcp_test_connection(state: &mut AppState) {
    let dir = mcp_dir(state);
    let config = match nyawit_commands::load_config(&dir) {
        Ok(config) => config,
        Err(e) => {
            state.status_message = Some(format!("MCP check failed: {e}"));
            return;
        }
    };
    if !config.enabled {
        state.status_message =
            Some("MCP check: AI access is off — turn it on above first".to_owned());
        return;
    }
    if config.collections.is_empty() {
        state.status_message = Some(
            "MCP check: on, but no collection is checked — an agent would see nothing".to_owned(),
        );
        return;
    }
    let server = state
        .mcp_server_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/mcp", config.control_port));
    let audit = nyawit_commands::audit_tail(&dir, 1);
    let last = audit.last().map_or_else(
        || "no agent has called yet".to_owned(),
        |entry| {
            format!(
                "last agent call: {} ({})",
                entry["tool"].as_str().unwrap_or("?"),
                if entry["ok"] == serde_json::json!(true) {
                    "ok"
                } else {
                    "refused"
                }
            )
        },
    );
    let agent = state.mcp_agent.as_ref().map_or_else(
        || "no agent connected yet".to_owned(),
        |(name, tool)| format!("{name} connected (last tool: {tool})"),
    );
    state.status_message = Some(format!(
        "MCP ready: {} collection(s) allowed at {server}; {agent}; {last}",
        config.collections.len()
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::settings::Page;

    fn app() -> (AppState, crate::test_support::TempDir) {
        let dir = crate::test_support::TempDir::new("settings");
        (crate::app::boot::load(dir.path().to_path_buf()), dir)
    }

    fn send(state: &mut AppState, msg: SettingsMsg) -> Task<Message> {
        crate::app::update::update(state, Message::Settings(msg))
    }

    #[test]
    fn settings_open_on_a_page_and_close() {
        let (mut state, _dir) = app();
        let _ = send(&mut state, SettingsMsg::PageSelected(Page::General));
        assert_eq!(state.settings_page, Some(Page::General));
        assert!(
            state.any_visible_code_editor_focused(),
            "app undo stands down for the script editors"
        );
        let _ = send(&mut state, SettingsMsg::PageSelected(Page::Appearance));
        assert!(!state.any_visible_code_editor_focused());
        let _ = send(&mut state, SettingsMsg::Closed);
        assert_eq!(state.settings_page, None);
    }

    #[test]
    fn zoom_choices_are_clamped_like_the_shortcuts() {
        let (mut state, _dir) = app();
        let _ = send(&mut state, SettingsMsg::ZoomSelected(1.25));
        assert!((state.ui_scale - 1.25).abs() < f64::EPSILON);
        let _ = send(&mut state, SettingsMsg::ZoomSelected(9.0));
        assert!((state.ui_scale - MAX_ZOOM).abs() < f64::EPSILON);
    }

    #[test]
    fn the_identity_is_kept_in_settings_and_never_written_to_git_config() {
        let (mut state, _dir) = app();
        assert_eq!(
            send(&mut state, SettingsMsg::GitNameChanged("Ada".into())).units(),
            0
        );
        assert_eq!(
            send(
                &mut state,
                SettingsMsg::GitEmailChanged("ada@example.invalid".into())
            )
            .units(),
            0
        );
        assert_eq!(
            (state.git_user_name.as_str(), state.git_user_email.as_str()),
            ("Ada", "ada@example.invalid")
        );
    }

    #[test]
    fn the_tls_pem_paths_are_kept_and_a_blank_field_clears_them() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::TlsCaCertPathChanged(" certs/ca.pem ".into()),
        );
        assert_eq!(
            state.tls_options.ca_cert_path,
            Some(std::path::PathBuf::from("certs/ca.pem"))
        );
        let _ = send(
            &mut state,
            SettingsMsg::TlsClientCertPathChanged("certs/client.pem".into()),
        );
        let _ = send(
            &mut state,
            SettingsMsg::TlsClientKeyPathChanged("certs/client.key".into()),
        );
        assert_eq!(
            state.tls_options.client_cert_path,
            Some(std::path::PathBuf::from("certs/client.pem"))
        );
        assert_eq!(
            state.tls_options.client_key_path,
            Some(std::path::PathBuf::from("certs/client.key"))
        );
        let _ = send(&mut state, SettingsMsg::TlsCaCertPathChanged("  ".into()));
        assert_eq!(
            state.tls_options.ca_cert_path, None,
            "a blank field is no custom CA"
        );
    }

    #[test]
    fn a_typed_chord_applies_canonicalized_and_resets_to_stock() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("focus_url".into(), "Shift+Alt+L".into()),
        );
        assert_eq!(
            state.keybindings.get("focus_url").map(String::as_str),
            Some("alt+shift+l")
        );
        assert_eq!(
            state.keybinding_drafts.get("focus_url").map(String::as_str),
            Some("alt+shift+l")
        );
        assert!(state.keybinding_error.is_none());
        assert!(
            crate::app::session::session_from_state(&state)
                .keybindings
                .contains_key("focus_url")
        );

        // Typing back to the stock chord drops the override again.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("focus_url".into(), "ctrl+l".into()),
        );
        assert!(!state.keybindings.contains_key("focus_url"));

        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("focus_url".into(), "alt+l".into()),
        );
        let _ = send(&mut state, SettingsMsg::KeybindingReset("focus_url".into()));
        assert!(state.keybindings.is_empty() && state.keybinding_drafts.is_empty());
    }

    #[test]
    fn a_half_typed_chord_keeps_the_old_binding_and_reports_why() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("save_request".into(), "alt+s".into()),
        );
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("save_request".into(), "ctrl+".into()),
        );
        assert_eq!(
            state
                .keybinding_drafts
                .get("save_request")
                .map(String::as_str),
            Some("ctrl+")
        );
        assert_eq!(
            state.keybindings.get("save_request").map(String::as_str),
            Some("alt+s"),
            "the binding in force is untouched until the text parses"
        );
        assert!(
            state
                .keybinding_error
                .as_deref()
                .is_some_and(|e| !e.is_empty())
        );

        // Empty disables; reset-all brings the stock chord back.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("save_request".into(), String::new()),
        );
        assert_eq!(
            state.keybindings.get("save_request").map(String::as_str),
            Some("")
        );
        assert!(state.keybinding_error.is_none());
        let _ = send(&mut state, SettingsMsg::KeybindingsReset);
        assert!(state.keybindings.is_empty() && state.keybinding_drafts.is_empty());
    }

    #[test]
    fn unknown_actions_cannot_be_rebound_from_a_stray_message() {
        let (mut state, _dir) = app();
        // Every action Settings shows is editable, send_request included.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("send_request".into(), "alt+enter".into()),
        );
        assert_eq!(
            state.keybindings.get("send_request").map(String::as_str),
            Some("alt+enter")
        );
        // An id no action has is ignored entirely: no binding, no draft.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("nope".into(), "alt+n".into()),
        );
        assert!(!state.keybindings.contains_key("nope"));
        assert!(!state.keybinding_drafts.contains_key("nope"));
    }

    #[test]
    fn the_pac_url_is_kept_trimmed_and_a_blank_field_turns_it_off() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::PacUrlChanged(" http://pac.corp/proxy.pac ".into()),
        );
        assert_eq!(state.pac_url.as_deref(), Some("http://pac.corp/proxy.pac"));
        assert_eq!(
            crate::app::session::session_from_state(&state)
                .pac_url
                .as_deref(),
            Some("http://pac.corp/proxy.pac"),
            "and it is what the session saves"
        );
        let _ = send(&mut state, SettingsMsg::PacUrlChanged("  ".into()));
        assert_eq!(state.pac_url, None, "a blank field is no PAC");
        assert_eq!(
            crate::app::session::session_from_state(&state).pac_url,
            None
        );
    }

    #[test]
    fn the_locale_switches_live_and_is_what_the_session_saves() {
        let (mut state, _dir) = app();
        let _ = send(&mut state, SettingsMsg::LocaleChanged("id".into()));
        assert_eq!(crate::i18n::locale(), "id");
        assert_eq!(crate::app::session::session_from_state(&state).locale, "id");

        // An unknown locale falls back to English rather than stranding
        // the UI in a language it has no strings for.
        let _ = send(&mut state, SettingsMsg::LocaleChanged("fr".into()));
        assert_eq!(crate::i18n::locale(), "en");
        assert_eq!(crate::app::session::session_from_state(&state).locale, "en");

        let _ = send(&mut state, SettingsMsg::LocaleChanged("en".into()));
        assert_eq!(crate::i18n::locale(), "en", "left as the tests found it");
    }

    #[test]
    fn extension_switches_record_only_a_choice_that_differs_from_the_default() {
        let (mut state, _dir) = app();
        assert!(state.extension_enabled.is_empty());

        // The sample is off by default; switching it on first
        // asks — the click alone records no choice and no grant —
        // and confirming the approval is the choice.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionToggled(
                nyawit_extensions::EXAMPLE_AUTH_ID.into(),
            )),
        );
        assert!(state.extension_enabled.is_empty());
        assert!(state.extension_grants.is_empty());
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionConfirmConfirmed),
        );
        assert_eq!(
            state
                .extension_enabled
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&true)
        );
        assert_eq!(
            crate::app::session::session_from_state(&state)
                .extension_enabled
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&true),
            "and it is what the session saves"
        );
        // Switching on also records the grant, bound to the exact
        // permission set approved, and the session saves that too.
        let approved = vec!["auth.sign".to_owned(), "variables.read".to_owned()];
        assert_eq!(
            state
                .extension_grants
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&approved)
        );
        assert_eq!(
            crate::app::session::session_from_state(&state)
                .extension_grants
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&approved)
        );

        // Back to the default drops the override and revokes the grant.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionToggled(
                nyawit_extensions::EXAMPLE_AUTH_ID.into(),
            )),
        );
        assert!(state.extension_enabled.is_empty());
        assert!(state.extension_grants.is_empty());

        // A grant recorded for a different permission set reads off;
        // toggling asks and confirming is the re-approval,
        // recording today's set.
        state
            .extension_enabled
            .insert(nyawit_extensions::EXAMPLE_AUTH_ID.into(), true);
        state.extension_grants.insert(
            nyawit_extensions::EXAMPLE_AUTH_ID.into(),
            vec!["auth.sign".into()],
        );
        let sample = crate::ui::sidebar::extensions::builtin(nyawit_extensions::EXAMPLE_AUTH_ID)
            .expect("sample in catalog");
        assert!(!crate::ui::sidebar::extensions::is_enabled(
            &state.extension_enabled,
            &state.extension_grants,
            sample
        ));
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionToggled(
                nyawit_extensions::EXAMPLE_AUTH_ID.into(),
            )),
        );
        assert_ne!(
            state
                .extension_grants
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&approved),
            "the click alone does not re-grant"
        );
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionConfirmConfirmed),
        );
        assert_eq!(
            state
                .extension_grants
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&approved),
            "re-approval binds the grant to the current set"
        );
        assert!(crate::ui::sidebar::extensions::is_enabled(
            &state.extension_enabled,
            &state.extension_grants,
            sample
        ));
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionToggled(
                nyawit_extensions::EXAMPLE_AUTH_ID.into(),
            )),
        );
        assert!(state.extension_enabled.is_empty());
        assert!(state.extension_grants.is_empty());

        // An id the catalog does not list switches nothing.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionToggled("nope".into())),
        );
        assert!(state.extension_enabled.is_empty());
        assert!(state.extension_grants.is_empty());

        // A listed but not-yet-connected data pack switches nothing
        // either: its switch is disabled, not decorative.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ExtensionToggled(
                "dev.nyawit.theme-forest".into(),
            )),
        );
        assert!(state.extension_enabled.is_empty());
    }

    #[test]
    fn the_tls_version_pins_exclude_each_other() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::TlsOptionToggled(TlsOption::ForceTls12),
        );
        let _ = send(
            &mut state,
            SettingsMsg::TlsOptionToggled(TlsOption::ForceTls13),
        );
        assert_eq!(state.tls_options.pin, TlsPin::Tls13);
    }
}
