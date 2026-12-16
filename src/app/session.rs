use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use nyawit_core::store::SessionStore;

use crate::message::{AppMsg, Message};
use crate::services::http::TlsPin;
use crate::state::session::AppSession;

use super::AppState;

thread_local! {
    /// Background commit-on-save threads not yet joined, so leaving the
    /// app (and tests) can wait for the commit they started instead of
    /// racing it.
    #[allow(clippy::missing_const_for_thread_local)]
    static COMMIT_JOBS: RefCell<Vec<std::thread::JoinHandle<()>>> =
        const { RefCell::new(Vec::new()) };
}

/// Hands the session to the storage thread, which serializes and writes it
/// off the UI thread. Called by the manual save (`AppMsg::SaveSession`),
/// the exit flush and a few explicit toggles — never by a timer. The dirty
/// flag clears now and is set again if the write fails
/// (`AppMsg::StoreFailed`), so the next manual save (or exit) retries.
/// Without a writable store there is nothing to retry, and the status
/// line already says why.
pub(crate) fn persist_session(state: &mut AppState) {
    state.session_dirty = false;
    // The workspace folder's YAML files are the source of truth; a save
    // keeps them in step, writing only the files that changed. With
    // commit-on-save on, snapshot those files first: only a save that
    // actually rewrote one earns a commit.
    let before = state.commit_on_save.then(|| {
        let folders: Vec<(PathBuf, Vec<(PathBuf, u64)>)> = state
            .folder_collections
            .values()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|root| {
                let snapshot = workspace_snapshot(&root);
                (root, snapshot)
            })
            .collect();
        (workspace_snapshot(&state.workspace_dir), folders)
    });
    super::boot::persist_file_workspace(state);
    if let Some((before, folder_before)) = before {
        let after = workspace_snapshot(&state.workspace_dir);
        let mut changed = if after != before {
            changed_collection_dirs(state, &before, &after)
        } else {
            Vec::new()
        };
        // Bruno-style folders are their own repositories: a save that
        // rewrote a folder's files commits that folder, by itself.
        for (root, was) in &folder_before {
            if workspace_snapshot(root) != *was && !changed.contains(root) {
                changed.push(root.clone());
            }
        }
        if !changed.is_empty() {
            schedule_commit_on_save(state, changed);
        }
    }
    let Some(store) = state.store.as_ref().filter(|store| store.writable()) else {
        return;
    };
    let session = session_from_state(state);
    store.write_with(
        move |store| store.save_session(&session),
        |e| Message::App(AppMsg::StoreFailed(e)),
    );
}

/// Saves the session if it changed, and waits until every queued write has
/// landed: for when the process is about to end, by closing the window or
/// restarting into an update. A rename still being typed is stored too: it
/// is on screen, and only Enter would otherwise store it.
pub(crate) fn save_before_exit(state: &mut AppState) {
    super::update::finish_rename(state);
    if state.session_dirty {
        persist_session(state);
    }
    if let Some(store) = &state.store
        && let Err(e) = store.flush()
    {
        log::error!("the last save didn't land: {e}");
    }
    // A commit-on-save started by that last save lands before the process
    // goes, instead of being cut off mid-commit.
    join_commit_on_save_jobs();
}

/// (path, content hash) of every workspace YAML file, `.git` excluded, so
/// a save can tell whether writing the workspace changed anything
/// committable. Only taken when commit-on-save is on.
fn workspace_snapshot(root: &Path) -> Vec<(PathBuf, u64)> {
    fn collect(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name().to_string_lossy() != ".git" {
                    collect(&path, out);
                }
            } else if path.to_string_lossy().ends_with(".yaml")
                || path.to_string_lossy().ends_with(".yml")
            {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                if let Ok(bytes) = std::fs::read(&path) {
                    bytes.hash(&mut hasher);
                }
                out.push((path, hasher.finish()));
            }
        }
    }
    let mut files = Vec::new();
    collect(root, &mut files);
    files.sort();
    files
}

/// The collections whose files differ between two snapshots, with the
/// folder that is each one's own repository.
fn changed_collection_dirs(
    state: &AppState,
    before: &[(PathBuf, u64)],
    after: &[(PathBuf, u64)],
) -> Vec<PathBuf> {
    state
        .collections
        .iter()
        .filter(|collection| !state.folder_collections.contains_key(&collection.id))
        .filter_map(|collection| {
            let dir = state.workspace_dir.join(
                nyawit_store::file_workspace::collection_rel_dir(
                    &collection.name,
                    &collection.id,
                ),
            );
            let was = before.iter().filter(|(p, _)| p.starts_with(&dir)).count();
            let now = after.iter().filter(|(p, _)| p.starts_with(&dir)).count();
            let part = |snap: &[(PathBuf, u64)]| {
                snap.iter()
                    .filter(|(p, _)| p.starts_with(&dir))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            (was != now || part(before) != part(after)).then_some(dir)
        })
        .collect()
}

/// Starts a background commit per collection a save rewrote. Runs on its
/// own threads (the `Task::perform` paths in the git handlers cannot be
/// reached from here without changing every `persist_session` caller),
/// serialized with any commit already running so two of them never race
/// on an index. A conflicted folder is never committed over, and a
/// collection folder that is not a git repository yet is left to the
/// manual Git init.
fn schedule_commit_on_save(state: &AppState, dirs: Vec<PathBuf>) {
    let identity = workspace_commit_identity(state);
    for dir in dirs {
        if crate::services::vcs::has_conflicts(&dir) {
            log::debug!("commit-on-save skipped: {} has merge conflicts", dir.display());
            continue;
        }
        if !matches!(
            crate::services::vcs::probe(&dir),
            crate::services::vcs::Folder::Repository
        ) {
            log::debug!("commit-on-save skipped: {} is not a git repository", dir.display());
            continue;
        }
        let identity = identity.clone();
        let message = format!("Save {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        let Ok(job) = std::thread::Builder::new()
            .name("commit-on-save".into())
            .spawn(move || commit_on_save_blocking(&dir, &identity, &message))
        else {
            log::warn!("commit-on-save couldn't start its background thread");
            continue;
        };
        COMMIT_JOBS.with(|jobs| jobs.borrow_mut().push(job));
    }
}

/// The blocking half of commit-on-save: one automatic commit of the
/// workspace folder as it stands, with the same identity fallback the
/// manual workspace commit uses. Re-checks for conflicts when it runs,
/// in case one landed after the save that scheduled it.
fn commit_on_save_blocking(
    dir: &Path,
    identity: &crate::services::vcs::GitIdentity,
    message: &str,
) {
    static COMMIT_LOCK: Mutex<()> = Mutex::new(());
    let _guard = COMMIT_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if crate::services::vcs::has_conflicts(dir) {
        log::debug!("commit-on-save skipped: the workspace has merge conflicts");
        return;
    }
    match crate::services::vcs::commit(dir, identity, message) {
        Ok(id) => log::info!("commit-on-save committed ({id:.8})"),
        Err(e) => log::warn!("commit-on-save failed: {e}"),
    }
}

/// Waits for every background commit-on-save started so far.
pub(crate) fn join_commit_on_save_jobs() {
    let jobs: Vec<_> = COMMIT_JOBS.with(|jobs| jobs.borrow_mut().drain(..).collect());
    for job in jobs {
        let _ = job.join();
    }
}

/// Who a workspace commit is made as: the Settings → Git identity, or the
/// same stand-ins the manual workspace commit falls back to.
fn workspace_commit_identity(state: &AppState) -> crate::services::vcs::GitIdentity {
    crate::services::vcs::GitIdentity {
        name: if state.git_user_name.trim().is_empty() {
            "Nyawit API".to_owned()
        } else {
            state.git_user_name.clone()
        },
        email: if state.git_user_email.trim().is_empty() {
            "nyawit@localhost".to_owned()
        } else {
            state.git_user_email.clone()
        },
    }
}

/// Snapshot of everything that survives a restart: open tabs plus every user
/// setting. The settings half must mirror `restore_settings` field for field.
pub(crate) fn session_from_state(state: &AppState) -> AppSession {
    AppSession {
        tabs: state.tabs.tabs.iter().map(std::convert::Into::into).collect(),
        active_tab: state.tabs.active,
        active_env_id: state.active_env().map(|e| e.id.clone()),
        sidebar_panel: format!("{:?}", state.sidebar.panel),
        sidebar_width: state.sidebar_width,
        sidebar_collapsed: state.sidebar.collapsed,
        theme_idx: state.theme_idx,
        horizontal_layout: state.horizontal_layout,
        panel_split: state.panel_split,
        system_title_bar: state.window_prefs.system_title_bar,
        request_width: state.window_prefs.request_width,
        request_height: state.window_prefs.request_height,
        ui_scale: state.ui_scale,
        default_timeout_ms: state.default_timeout_ms,
        global_pre_request_script: state.global_pre_request_editor.text(),
        global_test_script: state.global_test_editor.text(),
        git_user_name: Some(state.git_user_name.clone()),
        git_user_email: Some(state.git_user_email.clone()),
        commit_on_save: state.commit_on_save,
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
        // No `AppState` field: the global rust-i18n locale is the live
        // value (see `AppSession::locale`).
        locale: crate::state::session::normalize_locale(&rust_i18n::locale()),
    }
}

/// Apply the saved user settings to a freshly booted state (tabs and the
/// active environment are restored by `boot`). Values are clamped to the
/// ranges their controls allow, so a hand-edited or corrupt session can't
/// boot into an unusable layout.
pub(crate) fn restore_settings(state: &mut AppState, sess: &AppSession) {
    state.theme_idx = sess.theme_idx;
    crate::ui::theme::Palette::set_theme_idx(sess.theme_idx);
    state.sidebar.panel = parse_sidebar_panel(&sess.sidebar_panel);
    state.sidebar.collapsed = sess.sidebar_collapsed;
    state.sidebar_width = if sess.sidebar_width.is_finite() {
        sess.sidebar_width.clamp(160.0, 600.0)
    } else {
        crate::state::session::default_sidebar_width()
    };
    state.horizontal_layout = sess.horizontal_layout;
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
    state.commit_on_save = sess.commit_on_save;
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
    // Applied here, with the other settings, so the first frame is already
    // in the saved language; sessions from before the locale normalize
    // to English, as they were shown.
    rust_i18n::set_locale(&crate::state::session::normalize_locale(&sess.locale));
}

fn parse_sidebar_panel(s: &str) -> crate::message::SidebarPanel {
    use crate::message::SidebarPanel;
    match s {
        "History" => SidebarPanel::History,
        "Environments" => SidebarPanel::Environments,
        "Git" => SidebarPanel::Git,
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
        send(&mut state, Message::Settings(SettingsMsg::LayoutDirectionToggled));
        send(
            &mut state,
            Message::Settings(SettingsMsg::DefaultTimeoutChanged("4500".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::GitNameChanged("Ada Lovelace".into())),
        );
        send(&mut state, Message::Settings(SettingsMsg::CommitOnSaveToggled));
        send(
            &mut state,
            Message::Settings(SettingsMsg::KeybindingEdited("focus_url".into(), "Alt+L".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::KeybindingEdited("save_request".into(), String::new())),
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
            Message::Settings(SettingsMsg::TlsClientCertPathChanged("certs/client.pem".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::TlsClientKeyPathChanged("certs/client.key".into())),
        );
        send(
            &mut state,
            Message::Settings(SettingsMsg::PacUrlChanged("http://pac.corp/proxy.pac".into())),
        );
        #[cfg(feature = "self-update")]
        send(&mut state, Message::Settings(SettingsMsg::AutoCheckUpdatesToggled));
        send(
            &mut state,
            Message::Settings(SettingsMsg::LocaleChanged("id".into())),
        );
        state.global_pre_request_editor =
            iced::widget::text_editor::Content::with_text("set(\"a\", 1)");
        state.global_test_editor = iced::widget::text_editor::Content::with_text("assert(true)");
        send(&mut state, Message::Layout(LayoutMsg::ZoomIn));
        send(&mut state, Message::Layout(LayoutMsg::RequestPaneResized(600.0)));
        send(&mut state, Message::Layout(LayoutMsg::SidebarWidthChanged(321.0)));
        send(
            &mut state,
            Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::History)),
        );
        send(&mut state, Message::Sidebar(SidebarMsg::ToggleCollapsed));
        assert!(state.session_dirty, "settings changes must schedule a save");

        // What a manual save / window close does.
        persist_session(&mut state);
        let expected = session_from_state(&state);
        drop(state);

        let restored = crate::app::boot::load(dir.path().to_path_buf());
        crate::ui::theme::Palette::set_theme_idx(0);

        assert_eq!(restored.theme_idx, 2);
        let fresh_layout = crate::app::WINDOW_SIZE.width >= crate::ui::theme::SIDE_BY_SIDE_MIN_WIDTH;
        assert_eq!(restored.horizontal_layout, !fresh_layout, "layout direction, toggled once");
        assert_eq!(restored.default_timeout_ms, 4500);
        assert_eq!(restored.default_timeout_text, "4500");
        assert_eq!(restored.git_user_name, "Ada Lovelace");
        assert!(restored.commit_on_save, "commit-on-save survives a restart");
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
        assert_eq!(restored.global_pre_request_editor.text().trim_end(), "set(\"a\", 1)");
        assert_eq!(restored.global_test_editor.text().trim_end(), "assert(true)");
        assert!((restored.ui_scale - 1.1).abs() < 1e-9, "zoom {}", restored.ui_scale);
        let prefs = restored.window_prefs;
        let resized = if restored.horizontal_layout { prefs.request_width } else { prefs.request_height };
        assert_eq!(resized, Some(600.0), "the drag lands on the current orientation");
        assert_eq!(restored.sidebar_width, 321.0);
        assert_eq!(restored.sidebar.panel, SidebarPanel::History);
        assert!(restored.sidebar.collapsed);
        assert_eq!(
            &*rust_i18n::locale(),
            "id",
            "the saved locale is live again after the restart (restore_settings)"
        );
        assert_eq!(session_from_state(&restored).locale, "id");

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
        rust_i18n::set_locale("en");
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
        };
        let sess = AppSession {
            system_title_bar: saved.system_title_bar,
            request_width: saved.request_width,
            request_height: saved.request_height,
            ..AppSession::default()
        };
        let json = serde_json::to_string(&sess).unwrap();
        assert_eq!(restored(&serde_json::from_str(&json).unwrap()), saved);
    }

    #[test]
    fn default_window_prefs_add_nothing_to_the_saved_session() {
        let json = serde_json::to_value(AppSession::default()).unwrap();
        for key in ["system_title_bar", "request_width", "request_height"] {
            assert!(json.get(key).is_none(), "{key} must be skipped at its default");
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
        assert_eq!(custom.request_height, Some((reference.height * 0.3).round()));
        let both = restored(&AppSession {
            panel_split: 30,
            request_width: Some(700.0),
            ..AppSession::default()
        });
        assert_eq!(both.request_width, Some(700.0), "a saved size wins over the ratio");
    }

    /// A fresh install starts at the mockup geometry.
    #[test]
    fn a_fresh_install_uses_the_new_defaults() {
        let dir = TempDir::new("fresh");
        let state = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(state.sidebar_width, crate::state::session::default_sidebar_width());
        assert!(state.horizontal_layout, "side by side in the default 1280 px window");
        assert_eq!(state.window_prefs, crate::app::WindowPrefs::fresh());
        let saved = session_from_state(&state);
        assert_eq!(window_prefs(&saved), crate::app::WindowPrefs::fresh(), "and keeps it on the next launch");
    }

    /// A saved session missing the fields keeps what that user saw.
    #[test]
    fn a_saved_session_without_the_new_fields_keeps_the_old_geometry() {
        let sess: AppSession = serde_json::from_str(r#"{"panel_split": 50}"#).unwrap();
        assert_eq!(sess.sidebar_width, 200.0);
        assert!(!sess.horizontal_layout, "stacked, as before");
        let prefs = window_prefs(&sess);
        assert_eq!(prefs.request_width, Some((crate::ui::theme::REFERENCE_PANES.width * 0.5).round()));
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
        assert_eq!(super::parse_sidebar_panel("Settings"), SidebarPanel::Collections);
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
        storage::load_session(&state.db()).unwrap().map(|s| s.default_timeout_ms)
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
        assert_eq!(saved_timeout(&state), None, "nothing is saved without the manual save");
        assert!(state.session_dirty, "the edits are pending");

        set_timeout(&mut state, "3500");
        manual_save(&mut state);

        assert_eq!(saved_timeout(&state), Some(3500), "the last state, written by the press");
        assert!(!state.session_dirty);
        assert_eq!(state.status_message.as_deref(), Some("Session saved"));

        // A second press on a clean session writes nothing and says so.
        state.status_message = None;
        manual_save(&mut state);
        assert_eq!(saved_timeout(&state), Some(3500));
        assert!(!state.session_dirty);
        assert_eq!(state.status_message.as_deref(), Some("Nothing to save"));
    }

    #[test]
    fn commit_on_save_commits_the_changed_collection_after_a_save_write() {
        let dir = TempDir::new("commit-on-save");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::NewCollection),
        );
        state.store.as_ref().unwrap().flush().unwrap();
        let collection = state.collections[0].clone();
        let dir = state.workspace_dir.join(
            nyawit_store::file_workspace::collection_rel_dir(
                &collection.name,
                &collection.id,
            ),
        );
        crate::services::vcs::init(&dir).unwrap();
        state.commit_on_save = true;
        // Force the save to (re)write a file of this collection: its
        // collection file, recreated when it is missing.
        std::fs::remove_file(dir.join("collection.nyawit.yaml")).unwrap();

        persist_session(&mut state);
        join_commit_on_save_jobs();

        let log = crate::services::vcs::full_log(&dir, 1);
        assert_eq!(log.len(), 1, "the save's files were committed: {log:?}");
        assert!(log[0].message.starts_with("Save "), "{}", log[0].message);

        // A save that writes nothing new adds no commit.
        persist_session(&mut state);
        join_commit_on_save_jobs();
        assert_eq!(crate::services::vcs::full_log(&dir, 5).len(), 1);

    }

    #[test]
    fn closing_the_window_writes_a_pending_save_before_it_returns() {
        let dir = TempDir::new("manual-save-quit");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        set_timeout(&mut state, "4321");

        save_before_exit(&mut state);

        // A connection of its own, without waiting on the store thread.
        let conn = storage::open(dir.path()).unwrap();
        let saved = storage::load_session(&conn).unwrap().map(|s| s.default_timeout_ms);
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
        state.tabs.active_tab_mut().reset_body_editor(&"x".repeat(5_000_000));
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
