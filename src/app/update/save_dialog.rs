//! Saving a tab. A saved tab whose request still has its collection saves
//! in place; any other asks where to put it, and the answer goes to the
//! tab the dialog was opened for.

use iced::Task;

use crate::app::AppState;
use crate::app::request_ops::{Placement, current_placement, save_request};
use crate::message::{Message, SaveDialogMsg};
use crate::state::sidebar::{SaveDialog, new_collection_name_input_id};

use super::sidebar::{NEW_COLLECTION, new_collection};

/// Ctrl+S and the Save button. In the Git diff tab it saves the
/// After side to its file instead of a request.
pub(super) fn save(state: &mut AppState) -> Task<Message> {
    if state.tabs.active_tab().is_example() {
        return Task::none();
    }
    if state.tabs.active_tab().is_git_diff() {
        return super::git::save_diff(state, false, false);
    }
    let tab_id = state.tabs.active_tab().id.clone();
    save_tab(state, &tab_id, false)
}

/// The close prompt's Save, as in Bruno: save the asked tab, then close
/// it. A tab whose collection still exists saves in place and closes at
/// once; one without a placement opens the save dialog for it (bringing
/// it to the front first) and closes when the dialog confirms.
pub(super) fn save_and_close(state: &mut AppState, tab_id: &str) -> Task<Message> {
    if let Some(index) = state.tabs.tabs.iter().position(|t| t.id == tab_id) {
        state.tabs.switch_to(index);
    }
    // The diff tab saves its file on the git queue and closes when
    // that lands; a refusal keeps it open with the reason in it.
    if state
        .tabs
        .tabs
        .iter()
        .find(|t| t.id == tab_id)
        .is_some_and(crate::state::tabs::RequestTabState::is_git_diff)
    {
        return super::git::save_diff(state, false, true);
    }
    let task = save_tab(state, tab_id, true);
    if state.save_dialog.is_none()
        && state
            .tabs
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .is_some_and(|tab| !tab.modified)
    {
        state.tabs.close(tab_id);
    }
    task
}

fn save_tab(state: &mut AppState, tab_id: &str, close_after_save: bool) -> Task<Message> {
    // A tab that came from a collection file saves back to that file,
    // even when its link went stale (moved/renamed file, legacy
    // session): reattach before deciding it needs a location. The
    // Name + Location dialog is only for a genuine draft.
    if let Some(tab) = state.tabs.tabs.iter_mut().find(|t| t.id == tab_id) {
        crate::app::tree::relink_tab(&state.requests, tab);
    }
    if let Some((request_id, placement)) = current_placement(state, tab_id) {
        return save_request(state, tab_id, request_id, placement);
    }
    let tab = state.tabs.tabs.iter().find(|tab| tab.id == tab_id);
    let name = match tab {
        Some(tab) if !tab.url.is_empty() => tab.url.clone(),
        Some(tab) => tab.title.clone(),
        None => return Task::none(),
    };
    let new_collection = state.collections.is_empty().then(String::new);
    state.save_dialog = Some(SaveDialog {
        tab_id: tab_id.to_owned(),
        name,
        parent: None,
        new_collection: new_collection.clone(),
        close_after_save,
    });
    // With no collections the inline new-collection field is the
    // point of the dialog; otherwise the request name is.
    if new_collection.is_some() {
        iced::widget::operation::focus(new_collection_name_input_id())
    } else {
        iced::widget::operation::focus(iced::widget::Id::new("save-dialog-name"))
    }
}

pub(super) fn handle(state: &mut AppState, msg: SaveDialogMsg) -> Task<Message> {
    if let SaveDialogMsg::Confirm = msg {
        return confirm(state);
    }
    let Some(dialog) = state.save_dialog.as_mut() else {
        return Task::none();
    };
    match msg {
        SaveDialogMsg::Close => {
            let was_close_after_save = dialog.close_after_save;
            state.save_dialog = None;
            if was_close_after_save {
                // The user backed out of saving this queued tab; it
                // stays open and the batch prompt moves on.
                super::request::advance_close_queue(state);
            }
        }
        SaveDialogMsg::NameChanged(name) => dialog.name = name,
        SaveDialogMsg::ParentSelected(id) => {
            dialog.parent = Some(id);
            dialog.new_collection = None;
        }
        SaveDialogMsg::ToggleNewCollection => {
            dialog.new_collection = dialog.new_collection.is_none().then(String::new);
            if dialog.new_collection.is_some() {
                dialog.parent = None;
                return iced::widget::operation::focus(new_collection_name_input_id());
            }
        }
        SaveDialogMsg::NewCollectionNameChanged(name) => {
            if let Some(typed) = dialog.new_collection.as_mut() {
                *typed = name;
            }
        }
        SaveDialogMsg::Confirm => {}
    }
    Task::none()
}

/// Saves where the dialog points, first creating the collection typed into
/// it. Without a location the dialog stays open.
fn confirm(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = state.save_dialog.take() else {
        return Task::none();
    };
    if !state.tabs.tabs.iter().any(|t| t.id == dialog.tab_id) {
        state.status_message =
            Some(crate::i18n::tr("Nothing saved: the tab was closed").to_owned());
        return Task::none();
    }
    let Some((collection_id, group_id)) = destination(state, &dialog) else {
        state.save_dialog = Some(dialog);
        return Task::none();
    };
    let name = dialog.name.trim();
    if let Some(tab) = state.tabs.get_mut(&dialog.tab_id)
        && !name.is_empty()
    {
        name.clone_into(&mut tab.title);
    }
    let placement = Placement::last_in(state, collection_id, group_id);
    // Identity is the file's place when the destination is a folder.
    let title = state
        .tabs
        .tabs
        .iter()
        .find(|t| t.id == dialog.tab_id)
        .map_or_default(|t| t.title.clone());
    // A tab that already lives in the destination collection keeps its
    // request id: the dialog only opened because its old place stopped
    // resolving (its folder is gone), so minting a fresh id would write
    // a second copy beside the original instead of saving over it. A
    // tab saved into a different collection (or not saved anywhere yet)
    // is filed under that collection's own id.
    let own_id = state
        .tabs
        .tabs
        .iter()
        .find(|t| t.id == dialog.tab_id)
        .and_then(|t| t.saved_as.as_ref())
        .filter(|(collection, _)| collection == &placement.collection_id)
        .map(|(_, id)| id.clone());
    let request_id = own_id.unwrap_or_else(|| {
        crate::app::boot::folder_request_id(
            state,
            &placement.collection_id,
            placement.group_id.as_deref(),
            &title,
            placement.sort_order,
            None,
        )
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    });
    let task = save_request(state, &dialog.tab_id, request_id, placement);
    // Opened from the close prompt's Save: the tab closes now that it is
    // saved — when the save actually landed (a read-only window leaves
    // it modified, and the tab stays open with its edits).
    if dialog.close_after_save
        && state
            .tabs
            .tabs
            .iter()
            .find(|tab| tab.id == dialog.tab_id)
            .is_some_and(|tab| !tab.modified)
    {
        state.tabs.close(&dialog.tab_id.clone());
        // A quit was in progress (Save all): if dirty tabs remain, the
        // quit prompt comes back for them instead of quitting halfway.
        if state.quit_pending {
            state.quit_pending = false;
            super::app_msg::refresh_modified_flags(state);
            if state.tabs.tabs.iter().any(|tab| tab.modified) {
                state.quit_confirm = true;
            }
        }
        super::request::advance_close_queue(state);
    }
    task
}

fn destination(state: &mut AppState, dialog: &SaveDialog) -> Option<(String, Option<String>)> {
    if let Some(typed) = &dialog.new_collection {
        let name = if typed.trim().is_empty() {
            NEW_COLLECTION
        } else {
            typed.trim()
        };
        return Some((new_collection(state, name), None));
    }
    let parent = dialog.parent.as_ref()?;
    if state.collections.iter().any(|c| &c.id == parent) {
        return Some((parent.clone(), None));
    }
    let collection = crate::app::tree::root_collection_of(&state.groups, parent)?;
    Some((collection, Some(parent.clone())))
}

#[cfg(test)]
mod tests;
