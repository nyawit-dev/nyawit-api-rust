use std::convert::Infallible;

use futures_util::SinkExt as _;
use iced::Task;

use crate::app::{AppState, InstallStage, UpdateState};
use crate::message::{Message, UpdateMsg};
use crate::services::update::{self, InstallEvent};

pub(super) fn handle(state: &mut AppState, msg: UpdateMsg) -> Task<Message> {
    if matches!(msg, UpdateMsg::Checked(Ok(_))) {
        state.chrome.update_check_error = None;
    }
    match msg {
        UpdateMsg::Check => {
            if matches!(
                state.update,
                UpdateState::Checking
                    | UpdateState::Installing(_)
                    | UpdateState::Ready(_)
                    | UpdateState::RolledBack
            ) {
                return Task::none();
            }
            state.update = UpdateState::Checking;
            return Task::perform(update::check(env!("CARGO_PKG_VERSION")), |res| {
                Message::Update(UpdateMsg::Checked(res))
            });
        }
        UpdateMsg::Checked(Ok(Some(info))) => state.update = UpdateState::Available(info),
        UpdateMsg::Checked(Ok(None)) => state.update = UpdateState::UpToDate,
        // A failed check never interrupts: log it, and let Settings show it.
        UpdateMsg::Checked(Err(e)) => {
            log::warn!("update check failed: {e}");
            state.update = UpdateState::Idle;
            state.chrome.update_check_error = Some(e);
        }

        UpdateMsg::Install => {
            // Installs the very release the user was offered, never whatever
            // is latest by the time they click.
            let UpdateState::Available(info) = &state.update else {
                return Task::none();
            };
            let info = info.clone();
            let total = info.size;
            state.update = UpdateState::Installing(InstallStage::Downloading {
                downloaded: 0,
                total,
            });
            return Task::run(
                iced::stream::channel(
                    64,
                    move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
                        let mut tx = output.clone();
                        let res = update::install_with_progress(
                            info,
                            env!("CARGO_PKG_VERSION"),
                            move |event| {
                                let _ = tx.try_send(Message::Update(UpdateMsg::Progress(event)));
                            },
                        )
                        .await;
                        let _ = output
                            .send(Message::Update(UpdateMsg::Installed(res)))
                            .await;
                    },
                ),
                |msg| msg,
            );
        }
        UpdateMsg::Progress(event) => match event {
            InstallEvent::Downloading { downloaded, total } => {
                state.update = UpdateState::Installing(InstallStage::Downloading {
                    downloaded,
                    total,
                });
            }
            InstallEvent::Verifying => {
                state.update = UpdateState::Installing(InstallStage::Verifying);
            }
            InstallEvent::Replacing => {
                state.update = UpdateState::Installing(InstallStage::Replacing);
            }
            InstallEvent::Finished(res) => {
                return handle(state, UpdateMsg::Installed(res));
            }
        },
        UpdateMsg::Installed(Ok(version)) => state.update = UpdateState::Ready(version),
        UpdateMsg::Installed(Err(e)) => state.update = UpdateState::Failed(e),
        UpdateMsg::Rollback => {
            if matches!(
                state.update,
                UpdateState::Checking | UpdateState::Installing(_)
            ) {
                return Task::none();
            }
            // Renames only, but keep file I/O off the UI thread anyway.
            return Task::perform(async { update::rollback() }, |res| {
                Message::Update(UpdateMsg::RolledBack(res))
            });
        }
        UpdateMsg::RolledBack(Ok(_)) => state.update = UpdateState::RolledBack,
        UpdateMsg::RolledBack(Err(e)) => state.update = UpdateState::Failed(e),
        UpdateMsg::Restart => restart(state, update::restart),
    }
    Task::none()
}

/// Writes what a manual save hasn't yet, then relaunches. A relaunch that works
/// replaces the process, so only a failure comes back.
fn restart(state: &mut AppState, relaunch: fn() -> Result<Infallible, String>) {
    // A relaunch replaces the process, so explicitly saving pending
    // edits first is part of the act — unlike closing the window,
    // which writes nothing.
    if state.session_dirty {
        crate::app::session::persist_session(state);
    }
    crate::app::session::save_before_exit(state);
    let Err(e) = relaunch();
    state.update = UpdateState::Failed(e);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;
    use crate::message::RequestMsg;
    use crate::services::storage;
    use crate::state::session::AppSession;

    static DATA_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

    /// Stands in for the relaunch: reports the tab URLs on disk at that moment.
    fn relaunch() -> Result<Infallible, String> {
        let dir = DATA_DIR.lock().unwrap().clone().unwrap();
        // The session lives in the active workspace's state dir.
        let workspaces =
            storage::WorkspaceRegistry::load_or_create(&dir).map_err(|e| e.to_string())?;
        let workspace_dir = workspaces.active_dir();
        let state_root = crate::app::boot::bruno_state_root(&dir, &workspace_dir);
        let data = storage::open_app_data_with_state(&workspace_dir, &state_root)?;
        let saved: Option<AppSession> = storage::load_session(&data.store)?;
        let urls: Vec<String> = saved
            .into_iter()
            .flat_map(|s| s.tabs)
            .map(|t| t.url)
            .collect();
        Err(urls.join(" "))
    }

    #[test]
    fn a_restart_saves_pending_edits_before_relaunching() {
        let dir = crate::test_support::TempDir::new("restart");
        *DATA_DIR.lock().unwrap() = Some(dir.path().to_path_buf());
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let _ = crate::app::update::update(
            &mut state,
            Message::Request(RequestMsg::UrlChanged("https://pending.example".into())),
        );
        assert!(state.session_dirty, "not saved yet");
        restart(&mut state, relaunch);
        let UpdateState::Failed(on_disk) = &state.update else {
            panic!("the stand-in relaunch fails")
        };
        assert!(
            on_disk.contains("https://pending.example"),
            "on disk at relaunch: {on_disk:?}"
        );
    }
}
