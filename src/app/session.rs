use nyawit_core::store::SessionStore;

use crate::message::{AppMsg, Message};
use crate::services::http::TlsPin;
use crate::state::session::AppSession;

use super::AppState;

/// Hands the session to the storage thread, which serializes and writes it
/// off the UI thread. Called by the manual save (`AppMsg::SaveSession`)
/// and a few explicit transitions (a workspace switch) — the only path
/// that also writes the workspace/request files, which still reach disk
/// only when the user saves, like Bruno. The periodic autosave
/// ([`autosave_session`]) writes the session snapshot alone, so unsaved
/// tabs survive the process being killed. The dirty flags clear now and
/// are set again if the write fails (`AppMsg::StoreFailed`), so the next
/// manual save (or autosave tick) retries. Without a writable store
/// there is nothing to retry, and the status line already says why.
pub(crate) fn persist_session(state: &mut AppState) {
    state.session_dirty = false;
    state.session_autosave_pending = false;
    // The workspace folder's YAML files are the source of truth; a save
    // keeps them in step, writing only the files that changed.
    super::boot::persist_workspace_folders(state);
    write_session(state);
}

/// The session snapshot alone — open tabs and settings — without
/// writing any workspace/request files.
fn write_session(state: &AppState) {
    let Some(store) = state.store.as_ref().filter(|store| store.writable()) else {
        return;
    };
    let session = session_from_state(state);
    store.write_with(
        move |store| store.save_session(&session),
        |e| Message::App(AppMsg::StoreFailed(e)),
    );
}

/// The periodic autosave tick (`AppMsg::SessionAutosaveTick`, every
/// few seconds while [`AppState::session_autosave_pending`] holds):
/// writes the session snapshot alone — open tabs (unsaved and protocol
/// drafts included) and settings — so they survive the process being
/// killed, not just a clean close. It never writes workspace/request
/// files, and it deliberately leaves `session_dirty` set: a manual
/// save is still owed for those files, and clearing the flag here
/// would make Ctrl+Shift+S claim there is nothing to save while a
/// request file on disk is stale. Only the autosave flag clears, so
/// an idle-but-dirty session is not re-serialized on every tick; a
/// failed write re-arms both flags via `AppMsg::StoreFailed` and the
/// next tick retries.
pub(crate) fn autosave_session(state: &mut AppState) {
    if !state.session_autosave_pending {
        return;
    }
    state.session_autosave_pending = false;
    write_session(state);
}

/// For when the process is about to end (window close, restart into
/// an update): the session snapshot is written so open tabs restore
/// on the next launch, as in Bruno, then queued writes are flushed.
/// Request/workspace files are not written here — unsaved request
/// edits stay unsaved until the user saves them.
pub(crate) fn save_before_exit(state: &mut AppState) {
    super::update::finish_rename(state);
    write_session(state);
    if let Some(store) = &state.store
        && let Err(e) = store.flush()
    {
        log::error!("the last save didn't land: {e}");
    }
}

/// Snapshot of everything that survives a restart: open tabs plus every user
/// setting. The settings half must mirror `restore_settings` field for field.
pub(crate) fn session_from_state(state: &AppState) -> AppSession {
    AppSession {
        tabs: state
            .tabs
            .tabs
            .iter()
            .map(std::convert::Into::into)
            .collect(),
        active_tab: state.tabs.active,
        active_env_id: state.active_env().map(|e| e.id.clone()),
        sidebar_panel: format!("{:?}", state.sidebar.panel),
        sidebar_width: state.sidebar_width,
        sidebar_collapsed: state.sidebar.collapsed,
        theme_idx: state.theme_idx,
        horizontal_layout: state.horizontal_layout,
        always_open_new_tab: state.always_open_new_tab,
        panel_split: state.panel_split,
        system_title_bar: state.window_prefs.system_title_bar,
        request_width: state.window_prefs.request_width,
        request_height: state.window_prefs.request_height,
        git_log_height: state.git.log_height,
        graphql_query_height: state.window_prefs.graphql_query_height,
        request_collapsed: state.window_prefs.request_collapsed,
        response_collapsed: state.window_prefs.response_collapsed,
        ui_scale: state.ui_scale,
        default_timeout_ms: state.default_timeout_ms,
        global_pre_request_script: state.global_pre_request_editor.text(),
        global_test_script: state.global_test_editor.text(),
        git_user_name: Some(state.git_user_name.clone()),
        git_user_email: Some(state.git_user_email.clone()),
        tls_accept_invalid_certs: state.tls_options.accept_invalid_certs,
        tls_http1_only: state.tls_options.http1_only,
        tls_force_tls12: state.tls_options.pin == TlsPin::Tls12,
        tls_force_tls13: state.tls_options.pin == TlsPin::Tls13,
        tls_ca_cert_path: state.tls_options.ca_cert_path.clone(),
        tls_client_cert_path: state.tls_options.client_cert_path.clone(),
        tls_client_key_path: state.tls_options.client_key_path.clone(),
        pac_url: state.pac_url.clone(),
        // Package-manager builds have no update check, so the persisted
        // preference is always false there.
        #[cfg(feature = "self-update")]
        auto_check_updates: state.auto_check_updates,
        #[cfg(not(feature = "self-update"))]
        auto_check_updates: false,
        keybindings: crate::ui::settings::shortcuts::normalize_keybindings(&state.keybindings),
        // No `AppState` field: the global `crate::i18n` locale is the live
        // value (see `AppSession::locale`).
        locale: crate::state::session::normalize_locale(crate::i18n::locale()),
        favorite_requests: sorted_keys(&state.productivity.favorites),
        pinned_requests: sorted_keys(&state.productivity.pinned),
        request_chain: state.productivity.chain.clone(),
        extension_enabled: state.extension_enabled.clone(),
        extension_grants: state.extension_grants.clone(),
        extension_ui: state.extension_ui.clone(),
        dismissed_notifications: sorted_keys(&state.dismissed_notifications),
        expanded_tree: sorted_keys(&state.sidebar.expanded),
        expanded_examples: sorted_keys(&state.sidebar.expanded_examples),
        ext_dock_sidebar_width: Some(state.ext_dock_sidebar_width),
        ext_dock_panel_height: Some(state.ext_dock_panel_height),
        ext_dock_sidebar_collapsed: state.ext_dock_sidebar_collapsed,
        ext_dock_panel_collapsed: state.ext_dock_panel_collapsed,
        flows_panel_width: Some(state.flows_panel_width),
        load_panel_width: Some(state.load_panel_width),
        load_panel_collapsed: state.load_panel_collapsed,
        reduced_motion: state.reduced_motion,
    }
}

/// Apply the saved user settings to a freshly booted state (tabs and the
/// active environment are restored by `boot`). Values are clamped to the
/// ranges their controls allow, so a hand-edited or corrupt session can't
/// boot into an unusable layout.
fn sorted_keys(keys: &std::collections::HashSet<String>) -> Vec<String> {
    let mut keys: Vec<String> = keys.iter().cloned().collect();
    keys.sort();
    keys
}

pub(crate) fn restore_settings(state: &mut AppState, sess: &AppSession) {
    state.productivity.favorites = sess.favorite_requests.iter().cloned().collect();
    state.dismissed_notifications = sess.dismissed_notifications.iter().cloned().collect();
    state.productivity.pinned = sess.pinned_requests.iter().cloned().collect();
    state.productivity.chain.clone_from(&sess.request_chain);
    // The tree as it was left. This runs at boot (and on a workspace
    // switch, after the old expansion was cleared), before any rename
    // or move can remap ids — and `boot::remap_ids` rewrites these two
    // sets along with every other id reference, so a restored
    // expansion follows its folder through later renames. Ids naming
    // rows that no longer exist are harmless: the tree only ever looks
    // its own rows up in the sets.
    state.sidebar.expanded = sess.expanded_tree.iter().cloned().collect();
    state.sidebar.expanded_examples = sess.expanded_examples.iter().cloned().collect();
    // A restored-expanded folder in a folder collection may not have
    // its level in memory yet (boot reads shallow): load those levels
    // now, or the row would reopen expanded over an empty-folder
    // placeholder and only a collapse/re-expand click would fill it.
    // Loading one level can reveal a deeper restored-expanded folder,
    // so repeat until no expanded row is still unloaded. Each pass
    // loads at least one level or stops, and the boot placeholder
    // (no collections yet) is a no-op — the real load restores again.
    loop {
        let unloaded: Vec<String> = state
            .sidebar
            .expanded
            .iter()
            .filter(|id| state.lazy.unloaded_groups.contains(*id))
            .cloned()
            .collect();
        if unloaded.is_empty() {
            break;
        }
        for id in &unloaded {
            crate::app::lazy::load_group_level(state, id);
        }
        // A level that failed to read stays unloaded; don't spin on it.
        if unloaded
            .iter()
            .all(|id| state.lazy.unloaded_groups.contains(id))
        {
            break;
        }
    }
    // Only ids the catalog knows, under their current manifest ids: a
    // hand-edited session (or one from a build with other built-ins)
    // must not resurrect switches for extensions this build does not
    // list, and a legacy pre-catalog id keeps the user's choice under
    // its manifest id. A `false` override for a default extension is
    // also kept: it is the tombstone of a default the user
    // uninstalled, so restoring from disk never resurrects it.
    state.extension_enabled = sess
        .extension_enabled
        .iter()
        .filter_map(|(id, on)| {
            let current = crate::ui::sidebar::extensions::canonical_id(id)?;
            let actionable =
                crate::ui::sidebar::extensions::builtin(&current).is_some_and(|ext| ext.actionable);
            let tombstone =
                !*on && nyawit_extensions::DEFAULT_EXTENSION_IDS.contains(&current.as_str());
            (actionable || tombstone).then_some((current, *on))
        })
        .collect();
    // Grants restore under the same rules. A grant whose set no
    // longer matches the manifest is kept as recorded — `is_enabled`
    // reads the switch off and the card asks for re-approval —
    // rather than silently rewritten to today's set.
    state.extension_grants = sess
        .extension_grants
        .iter()
        .filter_map(|(id, granted)| {
            let current = crate::ui::sidebar::extensions::canonical_id(id)?;
            let ext = crate::ui::sidebar::extensions::builtin(&current)?;
            ext.actionable.then_some((current, granted.clone()))
        })
        .collect();
    // Stores and marketplace installs, repaired the same way the
    // switches above are: the official store always exists
    // unmodified and a custom store cannot forge being official,
    // but an installed record is never dropped just because the
    // current catalog no longer lists its extension or version.
    state.extension_ui = sess.extension_ui.clone().sanitized();
    // Safe mode is CLI-only (`--safe-mode`) — never sticky across normal launches.
    if crate::app::boot::cli_safe_mode() {
        state.extension_ui.installed.enter_safe_mode();
        log::info!("starting in extensions safe mode (--safe-mode)");
    } else {
        state.extension_ui.installed.exit_safe_mode();
    }
    if state.extension_ui.installed.safe_mode() {
        let auth_record = state
            .extension_ui
            .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
            .cloned();
        crate::ui::sidebar::extensions::sync_example_auth_maps(
            &mut state.extension_enabled,
            &mut state.extension_grants,
            auth_record.as_ref(),
            true,
            true,
        );
    }
    state.theme_idx = sess.theme_idx;
    crate::ui::theme::Palette::set_theme_idx(sess.theme_idx);
    state.sidebar.panel = parse_sidebar_panel(&sess.sidebar_panel);
    state.sidebar.collapsed = sess.sidebar_collapsed;
    if state.sidebar.panel == crate::message::SidebarPanel::Environments && !state.sidebar.collapsed
    {
        // The selection itself is not persisted: a restored
        // Environments panel opens the active environment's variables
        // in the main area, as entering the panel does.
        crate::app::update::ensure_editor_open(state);
    }
    state.sidebar_width = crate::state::session::clamp_sidebar_width(sess.sidebar_width);
    state.ext_dock_sidebar_width = sess
        .ext_dock_sidebar_width
        .map_or(320.0, crate::state::session::clamp_ext_dock_width);
    state.ext_dock_panel_height = sess
        .ext_dock_panel_height
        .map_or(240.0, crate::state::session::clamp_ext_dock_height);
    state.ext_dock_sidebar_collapsed = sess.ext_dock_sidebar_collapsed;
    state.ext_dock_panel_collapsed = sess.ext_dock_panel_collapsed;
    state.flows_panel_width = sess
        .flows_panel_width
        .map_or(384.0, |w| w.clamp(300.0, 640.0));
    state.load_panel_width = sess
        .load_panel_width
        .map_or(344.0, |w| w.clamp(264.0, 520.0));
    state.load_panel_collapsed = sess.load_panel_collapsed;
    // The env override wins over the saved choice for this run only.
    state.reduced_motion =
        sess.reduced_motion || std::env::var_os("NYAWIT_REDUCED_MOTION").is_some_and(|v| v != "0");
    crate::ui::components::animated_icon::set_reduced_motion(state.reduced_motion);
    state.horizontal_layout = sess.horizontal_layout;
    state.always_open_new_tab = sess.always_open_new_tab;
    state.git.log_height = sess
        .git_log_height
        .map(crate::state::git::clamp_git_log_height);
    state.window_prefs = window_prefs(sess);
    state.panel_split = if (1..=99).contains(&sess.panel_split) {
        sess.panel_split
    } else {
        crate::state::session::default_panel_split()
    };
    state.ui_scale = if sess.ui_scale.is_finite() {
        sess.ui_scale.clamp(0.5, 2.0)
    } else {
        crate::state::session::default_ui_scale()
    };
    state.default_timeout_ms = sess.default_timeout_ms;
    state.default_timeout_text = sess.default_timeout_ms.to_string();
    state.global_pre_request_editor =
        iced::widget::text_editor::Content::with_text(&sess.global_pre_request_script);
    state.global_test_editor =
        iced::widget::text_editor::Content::with_text(&sess.global_test_script);
    // `None` = a session from before the identity was saved here: keep what
    // boot read from the repository's git config.
    if let Some(name) = &sess.git_user_name {
        name.clone_into(&mut state.git_user_name);
    }
    if let Some(email) = &sess.git_user_email {
        email.clone_into(&mut state.git_user_email);
    }
    state.tls_options = crate::services::http::TlsOptions {
        accept_invalid_certs: sess.tls_accept_invalid_certs,
        http1_only: sess.tls_http1_only,
        // Both pins could never complete a handshake, so they pin none.
        pin: match (sess.tls_force_tls12, sess.tls_force_tls13) {
            (true, false) => TlsPin::Tls12,
            (false, true) => TlsPin::Tls13,
            _ => TlsPin::Any,
        },
        ca_cert_path: sess.tls_ca_cert_path.clone(),
        client_cert_path: sess.tls_client_cert_path.clone(),
        client_key_path: sess.tls_client_key_path.clone(),
    };
    #[cfg(feature = "self-update")]
    {
        state.auto_check_updates = sess.auto_check_updates;
    }
    state.pac_url.clone_from(&sess.pac_url);
    state.pac_url_input = sess.pac_url.clone().unwrap_or_default();
    state.keybindings = crate::ui::settings::shortcuts::normalize_keybindings(&sess.keybindings);
    state.keybinding_drafts.clear();
    state.keybinding_error = None;
    state.keybinding_capture = None;
    // Applied here, with the other settings, so the first frame is already
    // in the saved language; sessions from before the locale normalize
    // to English, as they were shown.
    crate::i18n::set_locale(&crate::state::session::normalize_locale(&sess.locale));
    // Reconcile health, signer grants, data packs (theme/icon/component/
    // snippet/chrome slots), and manifest metadata on restore.
    let _ = crate::app::update::reconcile(state, None);
}

fn parse_sidebar_panel(s: &str) -> crate::message::SidebarPanel {
    use crate::message::SidebarPanel;
    match s {
        "History" => SidebarPanel::History,
        "Environments" => SidebarPanel::Environments,
        "Git" => SidebarPanel::Git,
        "Extensions" => SidebarPanel::Extensions,
        _ => SidebarPanel::Collections,
    }
}

/// The window preferences in `sess`. A session saved before the px fields
/// carries only `panel_split`, so its split ratio becomes a size against
/// the reference window and the user keeps the split they had. Sessions
/// saved since always carry both sizes (see `WindowPrefs::fresh`).
fn window_prefs(sess: &AppSession) -> crate::app::WindowPrefs {
    let migrated = |reference: f32| Some((reference * f32::from(sess.panel_split) / 100.0).round());
    crate::app::WindowPrefs {
        system_title_bar: sess.system_title_bar,
        request_width: sess
            .request_width
            .filter(|w| w.is_finite())
            .or_else(|| migrated(crate::ui::theme::REFERENCE_PANES.width)),
        request_height: sess
            .request_height
            .filter(|h| h.is_finite())
            .or_else(|| migrated(crate::ui::theme::REFERENCE_PANES.height)),
        graphql_query_height: sess.graphql_query_height.filter(|h| h.is_finite()),
        request_collapsed: sess.request_collapsed && !sess.response_collapsed,
        response_collapsed: sess.response_collapsed,
    }
}

#[cfg(test)]
mod round_trip_tests {
    use super::*;
    use crate::message::{LayoutMsg, Message, SettingsMsg, SidebarMsg, SidebarPanel, TlsOption};
    use crate::test_support::TempDir;

    /// Every setting a user can change, changed through the same messages
    /// the UI sends, must come back after a restart (issue #68: the layout
    /// option, zoom and split used to reset; the git identity only survived
    /// when both halves were set).
    #[test]
    #[allow(clippy::too_many_lines)]
    fn every_user_setting_survives_a_restart() {
        let dir = TempDir::new("settings");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let send = |state: &mut AppState, msg: Message| {
            let _ = crate::app::update::update(state, msg);
        };

        send(&mut state, Message::Settings(SettingsMsg::ThemeChanged(2)));
        send(
            &mut state,
            Message::Settings(SettingsMsg::LayoutDirectionToggled),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::DefaultTimeoutChanged("4500".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::GitNameChanged("Ada Lovelace".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::KeybindingEdited(
                "focus_url".into(),
                "Alt+L".into(),
            )),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::KeybindingEdited(
                "save_request".into(),
                String::new(),
            )),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsOptionToggled(TlsOption::AcceptInvalidCerts)),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsOptionToggled(TlsOption::Http1Only)),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsOptionToggled(TlsOption::ForceTls13)),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsCaCertPathChanged("certs/ca.pem".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsClientCertPathChanged(
                "certs/client.pem".into(),
            )),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsClientKeyPathChanged(
                "certs/client.key".into(),
            )),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::PacUrlChanged(
                "http://pac.corp/proxy.pac".into(),
            )),
        );
        #[cfg(feature = "self-update")]
        send(
            &mut state,
            Message::Settings(SettingsMsg::AutoCheckUpdatesToggled),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::LocaleChanged("id".into())),
        );
        // As a session saved by the pre-catalog build left them: the
        // sample on (with its approved permission set) and an icon
        // pack off, under the legacy ids. Restore must carry both
        // choices (and the sample's grant) to their manifest ids.
        state.extension_enabled.insert("example-auth".into(), true);
        state.extension_grants.insert(
            "example-auth".into(),
            vec!["auth.sign".into(), "variables.read".into()],
        );
        state
            .extension_enabled
            .insert("nyawit-icons".into(), false);
        state.global_pre_request_editor =
            iced::widget::text_editor::Content::with_text("set(\"a\", 1)");
        state.global_test_editor = iced::widget::text_editor::Content::with_text("assert(true)");
        send(&mut state, Message::Layout(LayoutMsg::ZoomIn));
        send(
            &mut state,
            Message::Layout(LayoutMsg::RequestPaneResized(600.0)),
        );
        send(
            &mut state,
            Message::Layout(LayoutMsg::SidebarWidthChanged(321.0)),
        );
        send(&mut state, Message::Layout(LayoutMsg::GitLogResized(420.0)));
        send(
            &mut state,
            Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::History)),
        );
        send(&mut state, Message::Sidebar(SidebarMsg::ToggleCollapsed));
        assert!(state.session_dirty, "settings changes must schedule a save");

        // What a manual save / window close does.
        persist_session(&mut state);
        let mut expected = session_from_state(&state);
        // Restore canonicalises the legacy extension ids (asserted
        // below), so the saved-again settings carry the manifest
        // id and no data-pack choice — that, not the legacy
        // spelling, is what must not drift.
        expected.extension_enabled.clear();
        expected
            .extension_enabled
            .insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), true);
        expected
            .extension_enabled
            .insert("dev.nyawit.icons-basic".to_owned(), false);
        expected.extension_grants.clear();
        expected.extension_grants.insert(
            nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(),
            vec!["auth.sign".to_owned(), "variables.read".to_owned()],
        );
        drop(state);

        let restored = crate::app::boot::load(dir.path().to_path_buf());
        crate::ui::theme::Palette::set_theme_idx(0);

        assert_eq!(restored.theme_idx, 2);
        let fresh_layout =
            crate::app::WINDOW_SIZE.width >= crate::ui::theme::SIDE_BY_SIDE_MIN_WIDTH;
        assert_eq!(
            restored.horizontal_layout, !fresh_layout,
            "layout direction, toggled once"
        );
        assert_eq!(restored.default_timeout_ms, 4500);
        assert_eq!(restored.default_timeout_text, "4500");
        assert_eq!(restored.git_user_name, "Ada Lovelace");
        assert_eq!(
            restored.keybindings.get("focus_url").map(String::as_str),
            Some("alt+l"),
            "a rebound shortcut survives a restart, canonicalized"
        );
        assert_eq!(
            restored.keybindings.get("save_request").map(String::as_str),
            Some(""),
            "a disabled shortcut survives a restart"
        );
        assert!(restored.tls_options.accept_invalid_certs);
        assert!(restored.tls_options.http1_only);
        assert_eq!(restored.tls_options.pin, TlsPin::Tls13);
        assert_eq!(
            restored.tls_options.ca_cert_path,
            Some(std::path::PathBuf::from("certs/ca.pem"))
        );
        assert_eq!(
            restored.tls_options.client_cert_path,
            Some(std::path::PathBuf::from("certs/client.pem"))
        );
        assert_eq!(
            restored.tls_options.client_key_path,
            Some(std::path::PathBuf::from("certs/client.key"))
        );
        assert_eq!(
            restored.pac_url.as_deref(),
            Some("http://pac.corp/proxy.pac"),
            "the PAC URL survives a restart"
        );
        #[cfg(feature = "self-update")]
        assert!(restored.auto_check_updates);
        assert_eq!(
            restored.global_pre_request_editor.text().trim_end(),
            "set(\"a\", 1)"
        );
        assert_eq!(
            restored.global_test_editor.text().trim_end(),
            "assert(true)"
        );
        assert!(
            (restored.ui_scale - 1.1).abs() < 1e-9,
            "zoom {}",
            restored.ui_scale
        );
        let prefs = restored.window_prefs;
        let resized = if restored.horizontal_layout {
            prefs.request_width
        } else {
            prefs.request_height
        };
        assert_eq!(
            resized,
            Some(600.0),
            "the drag lands on the current orientation"
        );
        assert_eq!(restored.sidebar_width, 321.0);
        assert_eq!(restored.git.log_height, Some(420.0), "git window height");
        assert_eq!(restored.sidebar.panel, SidebarPanel::History);
        assert!(restored.sidebar.collapsed);
        assert_eq!(
            crate::i18n::locale(),
            "id",
            "the saved locale is live again after the restart (restore_settings)"
        );
        assert_eq!(session_from_state(&restored).locale, "id");
        assert_eq!(
            restored
                .extension_enabled
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&true),
            "the sample auth extension, switched on under its legacy id, \
             survives a restart under its manifest id"
        );
        assert_eq!(
            restored
                .extension_grants
                .get(nyawit_extensions::EXAMPLE_AUTH_ID),
            Some(&vec!["auth.sign".to_owned(), "variables.read".to_owned()]),
            "and its approved permission set survives with it"
        );
        assert_eq!(
            restored.extension_enabled.get("dev.nyawit.icons-basic"),
            Some(&false),
            "a default's off choice survives as its uninstall tombstone"
        );

        // And nothing else drifts: a restored state saves the same settings.
        let again = session_from_state(&restored);
        let settings = |s: &AppSession| {
            let mut v = serde_json::to_value(s).unwrap();
            v.as_object_mut().unwrap().remove("tabs");
            v
        };
        assert_eq!(settings(&again), settings(&expected));
        // The locale is process-global: leave it as the tests found it, so
        // a view rendered by a later test still shows English.
        crate::i18n::set_locale("en");
    }

    #[test]
    fn expanded_tree_and_examples_survive_a_restart() {
        let dir = TempDir::new("expanded-tree");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.sidebar.expanded.insert("folder-b".into());
        state.sidebar.expanded.insert("col-a".into());
        state.sidebar.expanded_examples.insert("req-c".into());

        let sess = session_from_state(&state);
        assert_eq!(sess.expanded_tree, ["col-a", "folder-b"], "saved sorted");
        assert_eq!(sess.expanded_examples, ["req-c"]);
        drop(state);

        // What boot does with the saved session.
        let dir = TempDir::new("expanded-tree-restored");
        let mut restored = crate::app::boot::load(dir.path().to_path_buf());
        restore_settings(&mut restored, &sess);
        assert_eq!(
            restored.sidebar.expanded,
            ["col-a".to_owned(), "folder-b".to_owned()]
                .into_iter()
                .collect()
        );
        assert_eq!(
            restored.sidebar.expanded_examples,
            ["req-c".to_owned()].into_iter().collect()
        );

        // A later rename/move remaps the restored expansion with
        // every other id reference.
        let map = std::collections::HashMap::from([
            ("folder-b".to_owned(), "folder-renamed".to_owned()),
            ("req-c".to_owned(), "req-renamed".to_owned()),
        ]);
        crate::app::boot::remap_ids(&mut restored, &map);
        assert!(restored.sidebar.expanded.contains("folder-renamed"));
        assert!(!restored.sidebar.expanded.contains("folder-b"));
        assert!(restored.sidebar.expanded_examples.contains("req-renamed"));
    }

    fn restored(sess: &AppSession) -> crate::app::WindowPrefs {
        window_prefs(sess)
    }

    #[test]
    fn window_prefs_round_trip() {
        let saved = crate::app::WindowPrefs {
            system_title_bar: true,
            request_width: Some(640.0),
            request_height: Some(280.0),
            graphql_query_height: Some(210.0),
            request_collapsed: true,
            response_collapsed: false,
        };
        let sess = AppSession {
            system_title_bar: saved.system_title_bar,
            request_width: saved.request_width,
            request_height: saved.request_height,
            graphql_query_height: saved.graphql_query_height,
            request_collapsed: saved.request_collapsed,
            response_collapsed: saved.response_collapsed,
            ..AppSession::default()
        };
        let json = serde_json::to_string(&sess).unwrap();
        assert_eq!(restored(&serde_json::from_str(&json).unwrap()), saved);
    }

    #[test]
    fn default_window_prefs_add_nothing_to_the_saved_session() {
        let json = serde_json::to_value(AppSession::default()).unwrap();
        for key in [
            "system_title_bar",
            "request_width",
            "request_height",
            "graphql_query_height",
        ] {
            assert!(
                json.get(key).is_none(),
                "{key} must be skipped at its default"
            );
        }
    }

    #[test]
    fn a_saved_ratio_becomes_pixels_so_existing_users_keep_their_split() {
        let custom = restored(&AppSession {
            panel_split: 30,
            ..AppSession::default()
        });
        let reference = crate::ui::theme::REFERENCE_PANES;
        assert_eq!(custom.request_width, Some((reference.width * 0.3).round()));
        assert_eq!(
            custom.request_height,
            Some((reference.height * 0.3).round())
        );
        let both = restored(&AppSession {
            panel_split: 30,
            request_width: Some(700.0),
            ..AppSession::default()
        });
        assert_eq!(
            both.request_width,
            Some(700.0),
            "a saved size wins over the ratio"
        );
    }

    /// A fresh install starts at the mockup geometry.
    #[test]
    fn a_fresh_install_uses_the_new_defaults() {
        let dir = TempDir::new("fresh");
        let state = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(
            state.sidebar_width,
            crate::state::session::default_sidebar_width()
        );
        assert!(
            state.horizontal_layout,
            "side by side in the default 1280 px window"
        );
        assert_eq!(state.window_prefs, crate::app::WindowPrefs::fresh());
        let saved = session_from_state(&state);
        assert_eq!(
            window_prefs(&saved),
            crate::app::WindowPrefs::fresh(),
            "and keeps it on the next launch"
        );
    }

    /// A saved session missing the fields keeps what that user saw.
    #[test]
    fn a_saved_session_without_the_new_fields_keeps_the_old_geometry() {
        let sess: AppSession = serde_json::from_str(r#"{"panel_split": 50}"#).unwrap();
        assert_eq!(sess.sidebar_width, 200.0);
        assert!(!sess.horizontal_layout, "stacked, as before");
        let prefs = window_prefs(&sess);
        assert_eq!(
            prefs.request_width,
            Some((crate::ui::theme::REFERENCE_PANES.width * 0.5).round())
        );
        assert!(!prefs.system_title_bar);
    }

    #[test]
    fn out_of_range_values_are_clamped_on_restore() {
        let dir = TempDir::new("clamp");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let sess = AppSession {
            sidebar_width: 5000.0,
            panel_split: 0,
            ui_scale: f64::NAN,
            ..session_from_state(&state)
        };
        restore_settings(&mut state, &sess);
        assert_eq!(state.sidebar_width, 600.0);
        assert_eq!(state.panel_split, 50);
        assert_eq!(state.ui_scale, 1.0);
    }

    #[test]
    fn a_session_on_the_old_settings_panel_restores_to_collections() {
        assert_eq!(
            super::parse_sidebar_panel("Settings"),
            SidebarPanel::Collections
        );
        assert_eq!(super::parse_sidebar_panel("Git"), SidebarPanel::Git);
    }
}

#[cfg(test)]
mod manual_save_tests {
    use super::*;
    use crate::message::SettingsMsg;
    use crate::services::storage;
    use crate::test_support::TempDir;

    fn set_timeout(state: &mut AppState, ms: &str) {
        let _ = crate::app::update::update(
            state,
            Message::Settings(SettingsMsg::DefaultTimeoutChanged(ms.to_owned())),
        );
    }

    fn saved_timeout(state: &AppState) -> Option<u64> {
        storage::load_session(&state.db())
            .unwrap()
            .map(|s| s.default_timeout_ms)
    }

    fn manual_save(state: &mut AppState) {
        let task = crate::app::update::update(state, Message::App(AppMsg::SaveSession));
        crate::app::settle(state, task);
    }

    #[test]
    fn edits_are_written_only_by_an_explicit_save() {
        let dir = TempDir::new("manual-save");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());

        set_timeout(&mut state, "1500");
        set_timeout(&mut state, "2500");
        assert_eq!(
            saved_timeout(&state),
            None,
            "nothing is saved without the manual save"
        );
        assert!(state.session_dirty, "the edits are pending");

        set_timeout(&mut state, "3500");
        manual_save(&mut state);

        assert_eq!(
            saved_timeout(&state),
            Some(3500),
            "the last state, written by the press"
        );
        assert!(!state.session_dirty);
        assert!(
            state.status_message.as_deref().is_some_and(|status| {
                crate::i18n::translate_in("en", "Session saved") == status
                    || crate::i18n::translate_in("id", "Session saved") == status
            }),
            "status: {:?}",
            state.status_message
        );

        // A second press on a clean session writes nothing and says so.
        state.status_message = None;
        manual_save(&mut state);
        assert_eq!(saved_timeout(&state), Some(3500));
        assert!(!state.session_dirty);
        assert!(
            state.status_message.as_deref().is_some_and(|status| {
                crate::i18n::translate_in("en", "Nothing to save") == status
                    || crate::i18n::translate_in("id", "Nothing to save") == status
            }),
            "status: {:?}",
            state.status_message
        );
    }

    #[test]
    fn the_autosave_tick_writes_the_session_but_no_workspace_files() {
        fn workspace_files(
            dir: &std::path::Path,
        ) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
            fn walk(
                dir: &std::path::Path,
                out: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
            ) {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        walk(&path, out);
                    } else if path.file_name().is_none_or(|name| name != "session.json") {
                        out.insert(path.clone(), std::fs::read(&path).unwrap_or_default());
                    }
                }
            }
            let mut out = std::collections::BTreeMap::new();
            walk(dir, &mut out);
            out
        }

        let dir = TempDir::new("session-autosave");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let task = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::NewCollection),
        );
        crate::app::settle(&mut state, task);
        assert_eq!(state.collections.len(), 1);
        // An edit only a manual save may write to the collection file,
        // plus an unsaved tab and a setting for the snapshot.
        state.collections[0].name = "Renamed In Memory".into();
        state
            .tabs
            .active_tab_mut()
            .set_url("ws://unsaved.test/socket".into());
        set_timeout(&mut state, "2468");
        assert!(state.session_dirty && state.session_autosave_pending);
        let before = workspace_files(&state.workspace_dir);
        assert!(!before.is_empty(), "the collection folder is on disk");

        let task =
            crate::app::update::update(&mut state, Message::App(AppMsg::SessionAutosaveTick));
        crate::app::settle(&mut state, task);

        // The snapshot landed — setting and unsaved tab alike — so a
        // killed process would restore them.
        assert_eq!(saved_timeout(&state), Some(2468));
        let saved = storage::load_session(&state.db()).unwrap().unwrap();
        assert_eq!(saved.tabs[0].url, "ws://unsaved.test/socket");
        // But no workspace/request file was written, and the manual
        // save is still owed for them.
        assert_eq!(workspace_files(&state.workspace_dir), before);
        assert!(state.session_dirty, "a manual save is still owed");
        assert!(!state.session_autosave_pending, "the tick spent its batch");

        // A tick with nothing pending writes nothing, even though a
        // manual save is still owed.
        state.default_timeout_ms = 9999;
        let task =
            crate::app::update::update(&mut state, Message::App(AppMsg::SessionAutosaveTick));
        crate::app::settle(&mut state, task);
        assert_eq!(saved_timeout(&state), Some(2468), "no rewrite per tick");

        // The manual save then writes the workspace files and clears
        // the debt.
        state.default_timeout_ms = 2468;
        manual_save(&mut state);
        assert!(!state.session_dirty && !state.session_autosave_pending);
        assert!(
            workspace_files(&state.workspace_dir)
                .values()
                .any(|bytes| String::from_utf8_lossy(bytes).contains("Renamed In Memory")),
            "the manual save wrote the collection file"
        );
    }

    #[test]
    fn closing_the_window_saves_the_session_for_tab_restore() {
        let dir = TempDir::new("manual-save-quit");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        set_timeout(&mut state, "4321");
        assert!(state.session_dirty, "the edit is pending");

        save_before_exit(&mut state);

        // The session snapshot reached disk so tabs restore next launch;
        // it lives in the active workspace's state dir.
        let workspaces = storage::WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let workspace_dir = workspaces.active_dir();
        let state_root = crate::app::boot::bruno_state_root(dir.path(), &workspace_dir);
        let data = storage::open_app_data_with_state(&workspace_dir, &state_root).unwrap();
        let saved = storage::load_session(&data.store)
            .unwrap()
            .map(|s| s.default_timeout_ms);
        assert_eq!(saved, Some(4321));
    }
}

#[cfg(test)]
mod save_bench {
    use std::time::Instant;

    use super::*;
    use crate::test_support::TempDir;

    /// What a manual save costs the UI thread with one 5 MB tab open, and how
    /// long until it is written.
    #[test]
    #[ignore = "bench: save cost with a 5 MB tab"]
    fn bench_save_with_a_5_mb_tab() {
        let dir = TempDir::new("save-bench");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .reset_body_editor(&"x".repeat(5_000_000));
        state.tabs.new_tab();

        let (mut ui, mut written) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        for _ in 0..5 {
            state.session_dirty = true;
            let start = Instant::now();
            persist_session(&mut state);
            ui = ui.max(start.elapsed());
            state.store.as_ref().unwrap().flush().unwrap();
            written = written.max(start.elapsed());
        }
        eprintln!("save, worst of 5: UI thread {ui:?}, until written {written:?}");

        let start = Instant::now();
        let _ = crate::app::update::update(
            &mut state,
            Message::Request(crate::message::RequestMsg::SwitchTab(0)),
        );
        eprintln!("tab switch, UI thread: {:?}", start.elapsed());
        state.store.as_ref().unwrap().flush().unwrap();

        state.session_dirty = false;
        let start = Instant::now();
        save_before_exit(&mut state);
        eprintln!("close with nothing to save: {:?}", start.elapsed());

        state.session_dirty = true;
        let start = Instant::now();
        save_before_exit(&mut state);
        eprintln!("close with a change to save: {:?}", start.elapsed());
    }
}
