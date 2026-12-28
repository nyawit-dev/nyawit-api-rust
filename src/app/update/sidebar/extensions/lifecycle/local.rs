//! Local dev-extension handlers (path input, folder picker trigger, and
//! live polling reload).

use super::{AppState, ask_local_install, notice, reconcile, toast};

pub(super) fn local_path_changed(state: &mut AppState, path: String) {
    state.sidebar.extension_local_path = path;
}

pub(super) fn local_folder_picked(state: &mut AppState, folder: Option<std::path::PathBuf>) {
    if let Some(folder) = folder {
        state.sidebar.extension_local_path = folder.display().to_string();
        ask_local_install(state, folder);
    }
}

pub(super) fn local_install_asked(state: &mut AppState) {
    let path = state.sidebar.extension_local_path.trim().to_owned();
    if path.is_empty() {
        notice(
            state,
            "Choose a local extension folder first (it must contain extension.toml).".to_owned(),
        );
    } else {
        ask_local_install(state, std::path::PathBuf::from(path));
    }
}

pub(super) fn local_poll_tick(state: &mut AppState) {
    let changed: Vec<(String, std::path::PathBuf)> = state
        .sidebar
        .extension_dev_watchers
        .iter_mut()
        .filter_map(|(ext_id, watcher)| {
            watcher
                .poll_changed()
                .then(|| (ext_id.clone(), watcher.dir().to_path_buf()))
        })
        .collect();
    if changed.is_empty() {
        return;
    }
    let extensions_dir = state.data_dir.join("extensions");
    let mut reloaded: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    for (ext_id, source_dir) in changed {
        match nyawit_extensions::install_local_extension(&source_dir, &extensions_dir) {
            Ok(manifest) => {
                if manifest.id != ext_id {
                    failed.push(format!(
                        "{ext_id}: {} now declares id {:?}",
                        source_dir.display(),
                        manifest.id
                    ));
                    continue;
                }
                nyawit_extensions::record_extension_success(&ext_id);
                reloaded.push(ext_id);
            }
            Err(err) => {
                nyawit_extensions::record_extension_failure(&ext_id, &err.to_string());
                failed.push(format!("{ext_id}: {err}"));
            }
        }
    }
    if !reloaded.is_empty() {
        let _ = reconcile(state, None);
        toast(
            state,
            format!(
                "Dev extension(s) reloaded after disk change: {}.",
                reloaded.join(", ")
            ),
        );
    }
    if !failed.is_empty() {
        notice(
            state,
            format!("Dev extension reload failed: {}", failed.join(" · ")),
        );
    }
}
