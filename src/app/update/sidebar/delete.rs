//! Deleting from the sidebar. Collections and folders take their contents
//! with them, so they ask first; a single request or environment goes at
//! once and can be restored from the undo toast. Tabs showing a deleted
//! request become unsaved drafts, so a save can't recreate it unseen.

use std::collections::HashSet;
use std::time::Duration;

use iced::Task;
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::app::tree as workspace;
use crate::message::{Message, SidebarMsg};
use crate::state::sidebar::{DeleteTarget, Deleted, PendingDelete, Undo};

/// How long the undo toast offers to restore a deletion.
const UNDO_FOR: Duration = Duration::from_secs(8);

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    match msg {
        SidebarMsg::DeleteAsked(target) => {
            state.sidebar.context_menu = None;
            state.sidebar.confirm_delete = pending(state, target);
        }
        SidebarMsg::DeleteConfirmed => {
            match state.sidebar.confirm_delete.take().map(|p| p.target) {
                Some(DeleteTarget::Collection(id)) => delete_collection(state, &id),
                Some(DeleteTarget::Folder(id)) => delete_folder(state, &id),
                Some(DeleteTarget::File(id)) => delete_file(state, &id),
                None => {}
            }
        }
        SidebarMsg::DeleteCancelled => state.sidebar.confirm_delete = None,
        SidebarMsg::DeleteRequest { id, collection_id } => {
            return delete_request(state, &id, &collection_id);
        }
        SidebarMsg::EnvironmentDeleted(id) => return delete_environment(state, &id),
        SidebarMsg::UndoDelete => undo(state),
        SidebarMsg::UndoExpired(seq)
            if state.sidebar.undo.as_ref().is_some_and(|u| u.seq == seq) =>
        {
            state.sidebar.undo = None;
        }
        _ => {}
    }
    Task::none()
}

/// The confirmation for `target`, naming it and counting the requests it
/// takes along; `None` when it is already gone.
fn pending(state: &AppState, target: DeleteTarget) -> Option<PendingDelete> {
    let (name, requests) = match &target {
        DeleteTarget::Collection(id) => {
            let collection = state.collections.iter().find(|c| &c.id == id)?;
            let indexed = state
                .lazy
                .index
                .iter()
                .filter(|e| &e.collection_id == id)
                .count();
            (
                collection.name.clone(),
                indexed.max(state.requests.get(id).map_or(0, Vec::len)),
            )
        }
        DeleteTarget::File(id) => {
            let file = state
                .sidebar
                .collection_files
                .iter()
                .find(|f| &f.id == id)?;
            (file.name.clone(), 0)
        }
        DeleteTarget::Folder(id) => {
            let folder = state.groups.iter().find(|g| &g.id == id)?;
            let folders = subtree(state, id);
            let inside = state
                .requests
                .values()
                .flatten()
                .filter(|r| r.group_id.as_ref().is_some_and(|g| folders.contains(g)));
            (folder.name.clone(), inside.count())
        }
    };
    Some(PendingDelete {
        target,
        name,
        requests,
    })
}

fn delete_collection(state: &mut AppState, id: &str) {
    let group_ids = workspace::groups_under(state, id);
    let request_ids: HashSet<String> = state
        .requests
        .get(id)
        .into_iter()
        .flatten()
        .map(|r| r.id.clone())
        .collect();
    detach_tabs(state, &request_ids);
    {
        let request_id_list: Vec<String> = request_ids.iter().cloned().collect();
        state
            .lazy
            .forget_collection(id, &group_ids, &request_id_list);
    }
    state.groups.retain(|g| !group_ids.contains(&g.id));
    state.collections.retain(|c| c.id != id);
    state.requests.remove(id);
    crate::app::update::git::forget_collection(state, id);
    // A folder collection lives on disk, not just in the store: the
    // store change below removes nothing there, so without this the
    // folder (and its manifest entry) would bring the collection back
    // on the next load.
    let notes = remove_collection_folder(state, id);
    close_menu_if(state, |menu| {
        menu == id || group_ids.iter().any(|g| g == menu)
    });
    state.write(vec![Change::DeleteCollection { id: id.to_owned() }]);
    if !notes.is_empty() {
        state.status_message = Some(notes.join("; "));
    }
}

/// Physically removes a deleted folder collection: its folder on disk,
/// its entry in the Bruno workspace manifest (when it has one), its
/// entry in the opened-folders registry, and the environments that
/// lived in it. Returns notes for anything that could not be removed;
/// the collection is already gone from the UI either way, so a failure
/// here must surface rather than silently leave a folder that a later
/// reload would resurrect.
fn remove_collection_folder(state: &mut AppState, id: &str) -> Vec<String> {
    let Some(root) = state.folder_collections.remove(id) else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    let folder_envs: Vec<String> = state
        .folder_environments
        .iter()
        .filter(|(_, owner)| *owner == &root)
        .map(|(env, _)| env.clone())
        .collect();
    for env in &folder_envs {
        state.folder_environments.remove(env);
    }
    state.environments.retain(|e| !folder_envs.contains(&e.id));
    let registered = state
        .collection_folders
        .recent()
        .iter()
        .any(|folder| folder.path == root);
    if registered && let Err(e) = state.collection_folders.remove(&root) {
        notes.push(format!(
            "Couldn't forget the opened collection folder {}: {e}",
            root.display()
        ));
    }
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir)
        && let Err(e) =
            nyawit_store::bruno_workspace::remove_collection(&state.workspace_dir, &root)
    {
        notes.push(format!(
            "Couldn't remove the collection from {}: {e}",
            state
                .workspace_dir
                .join(nyawit_store::bruno_workspace::WORKSPACE_YML)
                .display()
        ));
    }
    if root == state.workspace_dir {
        notes.push(format!(
            "Refusing to delete the workspace folder itself ({}); the collection folder inside it was left in place.",
            root.display()
        ));
    } else if !is_inside_workspace(&root, &state.workspace_dir) {
        notes.push(format!(
            "Removed external collection from this workspace (files at {} were kept).",
            root.display()
        ));
    } else if root.exists() && !nyawit_store::collection_folder::is_collection_folder(&root) {
        notes.push(format!(
            "{} is no longer a collection folder, so it was left in place.",
            root.display()
        ));
    } else if root.exists()
        && let Err(e) = std::fs::remove_dir_all(&root)
    {
        notes.push(format!(
            "Couldn't delete the collection folder {}: {e}",
            root.display()
        ));
    }
    notes
}

fn is_inside_workspace(root: &std::path::Path, workspace_dir: &std::path::Path) -> bool {
    if let (Ok(r), Ok(w)) = (
        std::fs::canonicalize(root),
        std::fs::canonicalize(workspace_dir),
    ) {
        return r.starts_with(&w);
    }
    root.starts_with(workspace_dir)
}

fn delete_file(state: &mut AppState, id: &str) {
    let Some(file) = state
        .sidebar
        .collection_files
        .iter()
        .find(|f| f.id == id)
        .cloned()
    else {
        return;
    };
    if crate::app::boot::bru_file_op_blocked(state, &file.collection_id) {
        return;
    }
    if let Some(root) = state.folder_collections.get(&file.collection_id).cloned() {
        let path = root.join(&file.relative);
        if let Err(e) = std::fs::remove_file(&path) {
            state.status_message = Some(format!("Couldn't delete {}: {e}", path.display()));
            return;
        }
        // Our own deletion is not an external edit: re-baseline
        // so the next save does not report a false conflict.
        nyawit_store::collection_folder::refresh_baseline(&root);
    }
    if state
        .sidebar
        .file_editor
        .as_ref()
        .is_some_and(|editor| editor.file_id == id)
    {
        state.sidebar.file_editor = None;
    }
    super::collection_menu::refresh_collection_files(state);
    state.status_message = Some(format!("Deleted '{}'", file.name));
}

fn delete_folder(state: &mut AppState, id: &str) {
    if let Some(collection_id) = workspace::root_collection_of(&state.groups, id)
        && crate::app::boot::bru_file_op_blocked(state, &collection_id)
    {
        return;
    }
    // Deleting a folder never opened loads its subtree first, or the
    // scoped save would leave its files behind to resurrect it.
    crate::app::lazy::ensure_subtree(state, id);
    let group_ids = subtree(state, id);
    if let Some(collection_id) = workspace::root_collection_of(&state.groups, id) {
        crate::app::boot::mark_group_dirs_managed(state, &collection_id, &group_ids);
    }
    let inside = |group: &Option<String>| group.as_ref().is_some_and(|g| group_ids.contains(g));
    let request_ids: HashSet<String> = state
        .requests
        .values()
        .flatten()
        .filter(|r| inside(&r.group_id))
        .map(|r| r.id.clone())
        .collect();
    detach_tabs(state, &request_ids);
    for requests in state.requests.values_mut() {
        requests.retain(|r| !inside(&r.group_id));
    }
    state.groups.retain(|g| !group_ids.contains(&g.id));
    close_menu_if(state, |menu| group_ids.iter().any(|g| g == menu));
    state.write(vec![Change::DeleteGroup { id: id.to_owned() }]);
    // The folder files are the collection: the deletion lands there now.
    crate::app::boot::persist_workspace_folders(state);
}

fn delete_request(state: &mut AppState, id: &str, collection_id: &str) -> Task<Message> {
    if crate::app::boot::bru_file_op_blocked(state, collection_id) {
        return Task::none();
    }
    // Undo restores the deleted request: it must be whole, not a stub.
    crate::app::lazy::load_request(state, id);
    let Some(requests) = state.requests.get_mut(collection_id) else {
        return Task::none();
    };
    let Some(index) = requests.iter().position(|r| r.id == id) else {
        return Task::none();
    };
    let request = requests.remove(index);
    let tabs = detach_tabs(state, &HashSet::from([id.to_owned()]));
    close_menu_if(state, |menu| menu == id);
    state.write(vec![Change::DeleteRequest { id: id.to_owned() }]);
    crate::app::boot::persist_workspace_folders(state);
    offer_undo(
        state,
        Deleted::Request {
            request: Box::new(request),
            index,
            tabs,
        },
    )
}

fn delete_environment(state: &mut AppState, id: &str) -> Task<Message> {
    if let Some(owner) = state.folder_environments.get(id).cloned()
        && let Some(collection_id) = state
            .folder_collections
            .iter()
            .find(|(_, root)| **root == owner)
            .map(|(cid, _)| cid.clone())
        && crate::app::boot::bru_file_op_blocked(state, &collection_id)
    {
        return Task::none();
    }
    let Some(index) = state.environments.iter().position(|e| e.id == id) else {
        return Task::none();
    };
    let env = state.environments.remove(index);
    if state.sidebar.env_editing.as_deref() == Some(id) {
        // The main area was managing this one: fall back to the active
        // (else first) remaining environment instead of dropping back
        // to the request view mid-panel; with none left, the main area
        // shows the create prompt.
        state.sidebar.env_editing = None;
        state.sidebar.env_edit_rows.clear();
        super::environments::ensure_editor_open(state);
    }
    close_menu_if(state, |menu| menu == id);
    crate::app::boot::forget_env_secrets(state, &env);
    state.write(vec![Change::DeleteEnvironment { id: id.to_owned() }]);
    crate::app::boot::persist_workspace_folders(state);
    offer_undo(state, Deleted::Environment { env, index })
}

fn offer_undo(state: &mut AppState, item: Deleted) -> Task<Message> {
    state.sidebar.deletions += 1;
    let seq = state.sidebar.deletions;
    state.sidebar.undo = Some(Undo { seq, item });
    Task::perform(async { tokio::time::sleep(UNDO_FOR).await }, move |()| {
        Message::Sidebar(SidebarMsg::UndoExpired(seq))
    })
}

/// Puts the deleted item back as it was: same id, same place, and the tabs
/// that showed a request saved as it again, modified if edited since.
fn undo(state: &mut AppState) {
    let Some(Undo { item, .. }) = state.sidebar.undo.take() else {
        return;
    };
    match item {
        Deleted::Request {
            request,
            index,
            tabs,
        } => {
            let parent_exists = state
                .collections
                .iter()
                .any(|c| c.id == request.collection_id)
                && request
                    .group_id
                    .as_ref()
                    .is_none_or(|g| state.groups.iter().any(|x| &x.id == g));
            if !parent_exists {
                state.status_message = Some(format!(
                    "Can't restore '{}': its folder is gone",
                    request.name
                ));
                return;
            }
            state.write(vec![Change::PutRequest(request.clone())]);
            for tab_id in tabs {
                if let Some(tab) = state
                    .tabs
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.saved_as.is_none())
                {
                    tab.saved_as = Some((request.collection_id.clone(), request.id.clone()));
                    tab.modified = !tab.matches_saved(Some(&request));
                }
            }
            let siblings = state
                .requests
                .entry(request.collection_id.clone())
                .or_default();
            siblings.insert(index.min(siblings.len()), *request);
            crate::app::boot::persist_workspace_folders(state);
        }
        Deleted::Environment { mut env, index } => {
            env.is_active &= !state.environments.iter().any(|e| e.is_active);
            state.write(vec![Change::PutEnvironment(env.clone())]);
            state
                .environments
                .insert(index.min(state.environments.len()), env);
            crate::app::boot::persist_workspace_folders(state);
        }
    }
}

/// Unbinds the tabs showing any of `request_ids` from their deleted
/// request; they keep their content as modified drafts. Returns their ids.
fn detach_tabs(state: &mut AppState, request_ids: &HashSet<String>) -> Vec<String> {
    let mut detached = Vec::new();
    // Example tabs of a deleted request close with it: the example
    // they show no longer exists anywhere to edit or try.
    let example_tabs: Vec<String> = state
        .tabs
        .tabs
        .iter()
        .filter(|tab| {
            tab.example
                .as_ref()
                .is_some_and(|e| request_ids.contains(&e.request_id))
        })
        .map(|tab| tab.id.clone())
        .collect();
    for id in example_tabs {
        state.tabs.close(&id);
    }
    for tab in &mut state.tabs.tabs {
        if tab
            .saved_as
            .as_ref()
            .is_some_and(|(_, id)| request_ids.contains(id))
        {
            detached.push(tab.id.clone());
            tab.saved_as = None;
            tab.modified = true;
        }
    }
    detached
}

fn close_menu_if(state: &mut AppState, deleted: impl Fn(&str) -> bool) {
    if state.sidebar.context_menu.as_deref().is_some_and(deleted) {
        state.sidebar.context_menu = None;
    }
}

/// Folder `id` and every folder nested under it.
fn subtree(state: &AppState, id: &str) -> Vec<String> {
    let mut out = vec![id.to_owned()];
    let mut next = 0;
    while let Some(current) = out.get(next).cloned() {
        next += 1;
        out.extend(
            state
                .groups
                .iter()
                .filter(|g| {
                    !g.parent_is_collection && g.parent_id == current && !out.contains(&g.id)
                })
                .map(|g| g.id.clone())
                .collect::<Vec<_>>(),
        );
    }
    out
}

#[cfg(test)]
mod tests;
