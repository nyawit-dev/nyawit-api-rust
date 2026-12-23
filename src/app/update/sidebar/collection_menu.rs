//! Bruno's Create/Clone Collection dialog and the collection, folder,
//! request, app and JS-file row menus: every item Bruno lists (mock
//! server aside, by the owner's correction), wired to a working action.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use iced::Task;
use nyawit_store::collection_folder::{CollectionFileFormat, CollectionFileKind};

use crate::app::AppState;
use crate::app::tree as workspace;
use crate::message::{AppMsg, Message, SidebarMsg};
use crate::state::sidebar::{
    CollectionFile, CollectionSettings, CreateCollectionDialog, FileEditor, InfoDialog,
    MoveWorkspace, NewFileDialog, NewFileKind, OpenApiDialog, RemoveCollection, SettingsRowKind,
    SettingsTab, ShareDialog, ShareFormat, ShareTab,
};

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    match msg {
        SidebarMsg::CreateCollectionOpened => open_create(state, None),
        SidebarMsg::CloneCollectionOpened(id) => open_create(state, Some(id)),
        SidebarMsg::CreateCollectionNameChanged(name) => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.name = name;
                dialog.name_error = false;
                if !dialog.folder_edited {
                    dialog.folder_name = CreateCollectionDialog::derive_folder_name(&dialog.name);
                }
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionLocationChanged(location) => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.location = location;
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionBrowse => Task::perform(
            async {
                rfd::AsyncFileDialog::new()
                    .pick_folder()
                    .await
                    .map(|handle| handle.path().to_path_buf())
            },
            |picked| Message::Sidebar(SidebarMsg::CreateCollectionLocationPicked(picked)),
        ),
        SidebarMsg::CreateCollectionLocationPicked(picked) => {
            if let (Some(path), Some(dialog)) = (picked, &mut state.sidebar.create_collection) {
                dialog.location = path.display().to_string();
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionFolderNameChanged(folder) => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.folder_name = folder;
                dialog.folder_edited = true;
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionFolderEditToggled => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.folder_editing = !dialog.folder_editing;
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionFolderReset => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.folder_edited = false;
                dialog.folder_name = CreateCollectionDialog::derive_folder_name(&dialog.name);
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionOptionsToggled => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.advanced = !dialog.advanced;
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionFormatChanged(format) => {
            if let Some(dialog) = &mut state.sidebar.create_collection {
                dialog.format = format;
            }
            Task::none()
        }
        SidebarMsg::CreateCollectionConfirmed => confirm_create(state),
        SidebarMsg::CreateCollectionCancelled => {
            state.sidebar.create_collection = None;
            Task::none()
        }
        SidebarMsg::NewFileOpened {
            kind,
            parent_id,
            parent_is_collection,
        } => {
            state.sidebar.context_menu = None;
            state.chrome.open_menu = None;
            state.sidebar.new_file = Some(NewFileDialog {
                kind,
                parent_id,
                parent_is_collection,
                name: String::new(),
                error: None,
            });
            Task::none()
        }
        SidebarMsg::NewFileNameChanged(name) => {
            if let Some(dialog) = &mut state.sidebar.new_file {
                dialog.name = name;
                dialog.error = None;
            }
            Task::none()
        }
        SidebarMsg::NewFileConfirmed => confirm_new_file(state),
        SidebarMsg::NewFileCancelled => {
            state.sidebar.new_file = None;
            Task::none()
        }
        SidebarMsg::FileOpened(id) => open_file(state, &id),
        SidebarMsg::FileContentChanged(action) => {
            if let Some(editor) = &mut state.sidebar.file_editor {
                editor.editor.perform(action);
                editor.content = editor.editor.text();
            }
            Task::none()
        }
        SidebarMsg::FileSaved => save_file(state),
        SidebarMsg::FilePreviewToggled(preview) => {
            if let Some(editor) = &mut state.sidebar.file_editor {
                editor.preview = preview;
            }
            Task::none()
        }
        SidebarMsg::FilePreviewInBrowser => preview_in_browser(state),
        SidebarMsg::FileEditorClosed => {
            state.sidebar.file_editor = None;
            Task::none()
        }
        SidebarMsg::CloneItem(id) => clone_item(state, &id),
        SidebarMsg::CopyItem(id) => copy_item(state, &id),
        SidebarMsg::CollapseCollection(id) => {
            let groups = workspace::groups_under(state, &id);
            state.sidebar.expanded.remove(&id);
            for group in groups {
                state.sidebar.expanded.remove(&group);
            }
            state.sidebar.context_menu = None;
            Task::none()
        }
        SidebarMsg::RevealItem(id) => reveal_item(state, &id),
        SidebarMsg::OpenTerminal(id) => open_terminal(state, &id),
        SidebarMsg::IgnoreFolder(id) => ignore_folder(state, &id),
        SidebarMsg::InfoOpened(id) => info_opened(state, &id),
        SidebarMsg::InfoClosed => {
            state.sidebar.info_dialog = None;
            Task::none()
        }
        SidebarMsg::SettingsOpened(id) => settings_opened(state, &id),
        SidebarMsg::SettingsTabChanged(tab) => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                settings.tab = tab;
            }
            Task::none()
        }
        SidebarMsg::SettingsDocsChanged(action) => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                settings.docs_editor.perform(action);
                settings.docs = settings.docs_editor.text();
            }
            Task::none()
        }
        SidebarMsg::SettingsDescriptionChanged(value) => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                settings.description = value;
            }
            Task::none()
        }
        SidebarMsg::SettingsTagInputChanged(value) => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                settings.tag_input = value;
            }
            Task::none()
        }
        SidebarMsg::SettingsTagAdded => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                let tag = settings.tag_input.trim().to_owned();
                if !tag.is_empty() && !settings.tags.contains(&tag) {
                    settings.tags.push(tag);
                }
                settings.tag_input.clear();
            }
            Task::none()
        }
        SidebarMsg::SettingsTagRemoved(index) => {
            if let Some(settings) = &mut state.sidebar.collection_settings
                && index < settings.tags.len()
            {
                settings.tags.remove(index);
            }
            Task::none()
        }
        SidebarMsg::SettingsSaved => settings_saved(state),
        SidebarMsg::SettingsFieldChanged(field, value) => {
            settings_field_changed(state, &field, value);
            Task::none()
        }
        SidebarMsg::SettingsAuthTypeChanged(kind) => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                settings.defaults.auth.auth_type = match kind.as_str() {
                    "bearer" => nyawit_core::domain::request::AuthType::Bearer,
                    "basic" => nyawit_core::domain::request::AuthType::Basic,
                    "apikey" => nyawit_core::domain::request::AuthType::ApiKey,
                    "oauth2" => nyawit_core::domain::request::AuthType::OAuth2,
                    "digest" => nyawit_core::domain::request::AuthType::Digest,
                    "ntlm" => nyawit_core::domain::request::AuthType::Ntlm,
                    "awsv4" => nyawit_core::domain::request::AuthType::AwsV4,
                    "oauth1" => nyawit_core::domain::request::AuthType::OAuth1,
                    "jwt" => nyawit_core::domain::request::AuthType::JwtUser,
                    "cookie" => nyawit_core::domain::request::AuthType::Cookie,
                    _ => nyawit_core::domain::request::AuthType::None,
                };
            }
            Task::none()
        }
        SidebarMsg::SettingsRowChanged(kind, index, part, value) => {
            settings_row_changed(state, kind, index, part, value);
            Task::none()
        }
        SidebarMsg::SettingsRowAdded(kind) => {
            settings_row_added(state, kind);
            Task::none()
        }
        SidebarMsg::SettingsRowRemoved(kind, index) => {
            settings_row_removed(state, kind, index);
            Task::none()
        }
        SidebarMsg::SettingsRowToggled(kind, index) => {
            settings_row_toggled(state, kind, index);
            Task::none()
        }
        SidebarMsg::SettingsScriptChanged(is_test, action) => {
            if let Some(settings) = &mut state.sidebar.collection_settings {
                if is_test {
                    settings.test_editor.perform(action);
                } else {
                    settings.pre_editor.perform(action);
                }
            }
            Task::none()
        }
        SidebarMsg::SettingsClosed => {
            state.sidebar.collection_settings = None;
            Task::none()
        }
        SidebarMsg::ShareOpened(id) => {
            state.sidebar.context_menu = None;
            state.chrome.open_menu = None;
            state.sidebar.share_collection = Some(ShareDialog {
                collection_id: id,
                tab: ShareTab::Git,
                format: ShareFormat::Zip,
            });
            Task::none()
        }
        SidebarMsg::ShareTabChanged(tab) => {
            if let Some(share) = &mut state.sidebar.share_collection {
                share.tab = tab;
            }
            Task::none()
        }
        SidebarMsg::ShareFormatChanged(format) => {
            if let Some(share) = &mut state.sidebar.share_collection {
                share.format = format;
            }
            Task::none()
        }
        SidebarMsg::ShareProceed => share_proceed(state),
        SidebarMsg::ShareGitInit => share_git_init(state),
        SidebarMsg::ShareEmbedCopy => share_embed_copy(state),
        SidebarMsg::ShareClosed => {
            state.sidebar.share_collection = None;
            Task::none()
        }
        SidebarMsg::RemoveCollectionAsked(id) => remove_asked(state, &id),
        SidebarMsg::RemoveCollectionConfirmed => remove_confirmed(state),
        SidebarMsg::RemoveCollectionCancelled => {
            state.sidebar.remove_collection = None;
            Task::none()
        }
        SidebarMsg::MoveWorkspaceConfirmed => match state.sidebar.move_workspace.take() {
            Some(pending) => {
                super::super::workspaces::move_into_workspace(state, &pending.collection_id)
            }
            None => Task::none(),
        },
        SidebarMsg::MoveWorkspaceCancelled => {
            state.sidebar.move_workspace = None;
            Task::none()
        }
        SidebarMsg::OpenApiOpened(id) => {
            state.sidebar.context_menu = None;
            state.chrome.open_menu = None;
            state.sidebar.openapi_dialog = Some(OpenApiDialog {
                collection_id: id,
                by_url: false,
                url: String::new(),
                error: None,
            });
            Task::none()
        }
        SidebarMsg::OpenApiTabChanged(by_url) => {
            if let Some(dialog) = &mut state.sidebar.openapi_dialog {
                dialog.by_url = by_url;
                dialog.error = None;
            }
            Task::none()
        }
        SidebarMsg::OpenApiUrlChanged(url) => {
            if let Some(dialog) = &mut state.sidebar.openapi_dialog {
                dialog.url = url;
                dialog.error = None;
            }
            Task::none()
        }
        SidebarMsg::OpenApiConnect => openapi_connect(state),
        SidebarMsg::OpenApiFilePicked(result) => openapi_file_picked(state, result),
        SidebarMsg::OpenApiClosed => {
            state.sidebar.openapi_dialog = None;
            Task::none()
        }
        SidebarMsg::GenerateCodeRequest {
            collection_id,
            request_id,
        } => generate_code(state, &collection_id, &request_id),
        SidebarMsg::CreateExampleRequest {
            collection_id,
            request_id,
        } => create_example(state, &collection_id, &request_id),
        _ => Task::none(),
    }
}

/// Bruno's default Create location is `~/bruno`; a Bruno workspace here
/// keeps its collections under `collections/`, so that is the default
/// parent while one is active — the folder can still be browsed anywhere.
fn default_location(state: &AppState) -> PathBuf {
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir) {
        state.workspace_dir.join("collections")
    } else {
        dirs::home_dir().map_or_else(|| state.workspace_dir.clone(), |home| home.join("bruno"))
    }
}

fn open_create(state: &mut AppState, clone_of: Option<String>) -> Task<Message> {
    state.sidebar.context_menu = None;
    state.chrome.open_menu = None;
    let (name, location) = match &clone_of {
        Some(id) => {
            let Some(collection) = state.collections.iter().find(|c| &c.id == id) else {
                return Task::none();
            };
            let location = state
                .folder_collections
                .get(id)
                .and_then(|root| root.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| default_location(state));
            (format!("{} copy", collection.name), location)
        }
        None => (String::new(), default_location(state)),
    };
    let folder_name = CreateCollectionDialog::derive_folder_name(&name);
    state.sidebar.create_collection = Some(CreateCollectionDialog {
        clone_of,
        name,
        location: location.display().to_string(),
        folder_name,
        folder_edited: false,
        folder_editing: false,
        advanced: false,
        format: CollectionFileFormat::OpenCollection,
        name_error: false,
        error: None,
    });
    Task::none()
}

/// Bruno's collision rule: a taken folder name gains ` 1`, ` 2`, …
fn free_root(location: &Path, folder_name: &str) -> PathBuf {
    let mut root = location.join(folder_name);
    let mut suffix = 1;
    while root.exists() {
        root = location.join(format!("{folder_name} {suffix}"));
        suffix += 1;
    }
    root
}

fn confirm_create(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = state.sidebar.create_collection.clone() else {
        return Task::none();
    };
    if let Some(problem) = dialog.validation() {
        if let Some(open) = &mut state.sidebar.create_collection {
            open.name_error = dialog.name.trim().is_empty();
            open.error = (!open.name_error).then_some(problem);
        }
        return Task::none();
    }
    let name = dialog.name.trim().to_owned();
    let location = expand_home(dialog.location.trim());
    let root = free_root(&location, dialog.folder_name.trim());
    let created = (|| -> Result<(), String> {
        std::fs::create_dir_all(&location)
            .map_err(|e| format!("Couldn't create {}: {e}", location.display()))?;
        if let Some(source_id) = &dialog.clone_of {
            crate::app::lazy::ensure_collection(state, source_id);
            let source_root = state.folder_collections.get(source_id).cloned();
            match source_root {
                Some(source_root) => {
                    copy_tree(&source_root, &root)?;
                    rename_marker(&root, &name)?;
                }
                None => {
                    // A collection with no folder yet: materialise the
                    // copy from state into the chosen folder.
                    let collection = state
                        .collections
                        .iter()
                        .find(|c| &c.id == source_id)
                        .cloned()
                        .ok_or("The collection to clone is gone")?;
                    let mut imported = workspace::collection_from_state(state, &collection);
                    imported.collection.name.clone_from(&name);
                    nyawit_store::collection_folder::create_with_format(
                        &root,
                        &name,
                        dialog.format,
                    )
                    .map_err(|e| e.to_string())?;
                    let groups: Vec<crate::domain::group::Group> = imported
                        .all_groups()
                        .into_iter()
                        .map(crate::domain::group::Group::from)
                        .collect();
                    let requests: Vec<_> = imported.all_requests().into_iter().cloned().collect();
                    nyawit_store::collection_folder::write(
                        &root,
                        &imported.collection,
                        &groups,
                        &requests,
                        None,
                        crate::services::import::ExportOptions {
                            include_secrets: true,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        } else {
            nyawit_store::collection_folder::create_with_format(&root, &name, dialog.format)
                .map_err(|e| e.to_string())?;
        }
        register_collection(state, &root, &name)
    })();
    match created {
        Ok(()) => {
            state.sidebar.create_collection = None;
            super::super::workspaces::reload_workspace(state);
            refresh_collection_files(state);
            if let Some(collection) = state
                .collections
                .iter()
                .find(|c| state.folder_collections.get(&c.id) == Some(&root))
            {
                state.sidebar.expanded.insert(collection.id.clone());
            }
            state.status_message = Some(format!(
                "{} '{name}' at {}",
                if dialog.clone_of.is_some() {
                    "Cloned collection"
                } else {
                    "Created collection"
                },
                root.display()
            ));
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&root);
            if let Some(open) = &mut state.sidebar.create_collection {
                open.error = Some(e);
            }
        }
    }
    Task::none()
}

/// Lists a new collection folder in the workspace manifest when a Bruno
/// workspace is active (Bruno's model, wherever the folder sits), else
/// in the opened-folders registry.
fn register_collection(state: &mut AppState, root: &Path, name: &str) -> Result<(), String> {
    if state
        .store
        .as_ref()
        .is_some_and(crate::app::store::Store::writable)
    {
        crate::app::boot::ensure_bruno_workspace(
            &state.workspace_dir.clone(),
            &state.workspaces.active().name.clone(),
        )?;
    }
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir) {
        let mut manifest = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir)
            .map_err(|e| e.to_string())?;
        if !manifest.collections.iter().any(|c| c.path == root) {
            manifest
                .collections
                .push(nyawit_store::WorkspaceCollectionRef {
                    name: name.to_owned(),
                    path: root.to_path_buf(),
                    remote: None,
                });
            nyawit_store::bruno_workspace::write_manifest(&state.workspace_dir, &manifest)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    } else {
        state
            .collection_folders
            .open(root, name)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

fn expand_home(text: &str) -> PathBuf {
    if let Some(rest) = text.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(text)
}

/// Copies a collection folder tree, leaving `.git` behind: a clone is a
/// new collection, not the same repository.
fn copy_tree(source: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target)
        .map_err(|e| format!("Couldn't create {}: {e}", target.display()))?;
    let entries = std::fs::read_dir(source)
        .map_err(|e| format!("Couldn't read {}: {e}", source.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let from = entry.path();
        let to = target.join(&name);
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)
                .map_err(|e| format!("Couldn't copy {}: {e}", from.display()))?;
        }
    }
    Ok(())
}

/// Points a copied folder's marker at its new name.
fn rename_marker(root: &Path, name: &str) -> Result<(), String> {
    let yml = root.join(nyawit_store::collection_folder::OPENCOLLECTION_YML);
    if yml.is_file() {
        let text = std::fs::read_to_string(&yml).map_err(|e| e.to_string())?;
        let mut doc: serde_json::Value = serde_yaml_bw::from_str(&text)
            .map_err(|e| format!("couldn't parse {}: {e}", yml.display()))?;
        if !doc.is_object() {
            return Err(format!("{} is not a YAML mapping", yml.display()));
        }
        doc["info"]["name"] = serde_json::Value::String(name.to_owned());
        let text = serde_yaml_bw::to_string(&doc).map_err(|e| e.to_string())?;
        return std::fs::write(&yml, text).map_err(|e| e.to_string());
    }
    let json = root.join(nyawit_store::collection_folder::BRUNO_JSON);
    if json.is_file() {
        let text = std::fs::read_to_string(&json).map_err(|e| e.to_string())?;
        let mut doc: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("couldn't parse {}: {e}", json.display()))?;
        if !doc.is_object() {
            return Err(format!("{} is not a JSON object", json.display()));
        }
        doc["name"] = serde_json::Value::String(name.to_owned());
        let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
        return std::fs::write(&json, text).map_err(|e| e.to_string());
    }
    Ok(())
}

/// Rescans every open collection folder for app / JS files and maps each
/// to the tree row it sits under.
pub(in crate::app) fn refresh_collection_files(state: &mut AppState) {
    let mut files = Vec::new();
    let roots: Vec<(String, PathBuf)> = state
        .folder_collections
        .iter()
        .map(|(id, root)| (id.clone(), root.clone()))
        .collect();
    for (collection_id, root) in roots {
        // Folder chain (directory names joined) -> group id, for this
        // collection only.
        let mut chains: HashMap<String, String> = HashMap::new();
        for group_id in workspace::groups_under(state, &collection_id) {
            let chain = crate::app::boot::group_chain(state, Some(&group_id)).join("/");
            chains.insert(chain, group_id);
        }
        for entry in nyawit_store::collection_folder::scan_collection_files(&root) {
            let parent_dir = entry
                .relative
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            let (parent_id, parent_is_collection) = if parent_dir.is_empty() {
                (collection_id.clone(), true)
            } else if let Some(group_id) = chains.get(parent_dir) {
                (group_id.clone(), false)
            } else {
                continue;
            };
            files.push(CollectionFile {
                id: CollectionFile::make_id(&collection_id, &entry.relative),
                collection_id: collection_id.clone(),
                parent_id,
                parent_is_collection,
                name: entry.name,
                relative: entry.relative,
                kind: entry.kind,
            });
        }
    }
    files.sort_by(|a, b| a.id.cmp(&b.id));
    state.sidebar.collection_files = files;
}

/// The directory a collection/folder row's files live in.
fn parent_dir(state: &AppState, parent_id: &str, parent_is_collection: bool) -> Option<PathBuf> {
    let collection_id = if parent_is_collection {
        parent_id.to_owned()
    } else {
        workspace::root_collection_of(&state.groups, parent_id)?
    };
    let root = state.folder_collections.get(&collection_id)?.clone();
    if parent_is_collection {
        Some(root)
    } else {
        // A group name is one directory name, never a path: a chain
        // segment like `../../x` (a rename or import that slipped
        // one in) must not point New File outside the collection.
        let chain = crate::app::boot::group_chain(state, Some(parent_id));
        if chain.iter().any(|segment| {
            segment.is_empty()
                || segment == "."
                || segment == ".."
                || segment.contains(['/', '\\'])
        }) {
            return None;
        }
        let mut dir = root.clone();
        for segment in chain {
            dir.push(segment);
        }
        dir.starts_with(&root).then_some(dir)
    }
}

fn confirm_new_file(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = state.sidebar.new_file.clone() else {
        return Task::none();
    };
    let name = dialog.name.trim().to_owned();
    let refuse = |state: &mut AppState, why: String| {
        if let Some(open) = &mut state.sidebar.new_file {
            open.error = Some(why);
        }
        Task::none()
    };
    if name.is_empty() {
        return refuse(
            state,
            match dialog.kind {
                NewFileKind::App => "App name is required",
                NewFileKind::Js => "Filename is required",
                NewFileKind::Folder => "Folder name is required",
            }
            .to_owned(),
        );
    }
    if let Some(why) = super::tree::invalid_item_name(&name) {
        return refuse(state, why);
    }
    if dialog.parent_is_collection
        && matches!(dialog.kind, NewFileKind::Folder)
        && (name.eq_ignore_ascii_case("environments")
            || name.eq_ignore_ascii_case("node_modules"))
    {
        return refuse(state, format!("'{name}' is reserved at the collection root"));
    }
    let parent_collection = if dialog.parent_is_collection {
        dialog.parent_id.clone()
    } else {
        workspace::root_collection_of(&state.groups, &dialog.parent_id).unwrap_or_default()
    };
    if crate::app::boot::bru_file_op_blocked(state, &parent_collection) {
        return refuse(
            state,
            "This collection is still .bru; file changes wait for the migration choice"
                .to_owned(),
        );
    }
    match dialog.kind {
        NewFileKind::Folder => {
            state.sidebar.new_file = None;
            super::tree::new_group(state, &dialog.parent_id, dialog.parent_is_collection, &name);
            // Bruno writes users/folder.yml at once.
            crate::app::boot::persist_workspace_folders(state);
            Task::none()
        }
        NewFileKind::App | NewFileKind::Js => {
            let Some(dir) = parent_dir(state, &dialog.parent_id, dialog.parent_is_collection)
            else {
                return refuse(
                    state,
                    "This collection has no folder on disk to hold the file".to_owned(),
                );
            };
            let (file_name, content) = match dialog.kind {
                NewFileKind::App => {
                    let stem = CreateCollectionDialog::derive_folder_name(&name);
                    (
                        format!("{stem}.yml"),
                        format!("info:\n  name: {name}\n  type: app\n  seq: 1\n"),
                    )
                }
                _ => {
                    let stem = name.strip_suffix(".js").unwrap_or(&name);
                    (format!("{stem}.js"), String::new())
                }
            };
            let path = dir.join(&file_name);
            if path.exists() {
                return refuse(state, format!("{file_name} already exists here"));
            }
            if let Err(e) =
                std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &content))
            {
                return refuse(state, format!("Couldn't create {file_name}: {e}"));
            }
            state.sidebar.new_file = None;
            state.sidebar.expanded.insert(dialog.parent_id.clone());
            refresh_collection_files(state);
            let collection_id = if dialog.parent_is_collection {
                dialog.parent_id.clone()
            } else {
                workspace::root_collection_of(&state.groups, &dialog.parent_id).unwrap_or_default()
            };
            let root = state.folder_collections.get(&collection_id).cloned();
            if let Some(root) = root
                && let Ok(relative) = path.strip_prefix(&root)
            {
                let relative = relative.to_string_lossy().replace('\\', "/");
                let id = CollectionFile::make_id(&collection_id, &relative);
                return open_file(state, &id);
            }
            Task::none()
        }
    }
}

fn open_file(state: &mut AppState, id: &str) -> Task<Message> {
    refresh_collection_files(state);
    let Some(file) = state
        .sidebar
        .collection_files
        .iter()
        .find(|f| f.id == id)
        .cloned()
    else {
        return Task::none();
    };
    let Some(root) = state.folder_collections.get(&file.collection_id) else {
        return Task::none();
    };
    let path = root.join(&file.relative);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => {
            state.status_message = Some(format!("Couldn't open {}: {e}", path.display()));
            return Task::none();
        }
    };
    let content = match file.kind {
        CollectionFileKind::Js => text,
        CollectionFileKind::App => {
            match serde_yaml_bw::from_str::<serde_json::Value>(&text) {
                Ok(doc) => doc
                    .get("code")
                    .and_then(|code| code.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                Err(e) => {
                    state.status_message = Some(format!(
                        "Couldn't open {}: it doesn't parse as YAML ({e})",
                        path.display()
                    ));
                    return Task::none();
                }
            }
        }
    };
    state.sidebar.file_editor = Some(FileEditor {
        file_id: file.id.clone(),
        collection_id: file.collection_id.clone(),
        name: file.name.clone(),
        path,
        kind: file.kind,
        original: content.clone(),
        editor: iced::widget::text_editor::Content::with_text(&content),
        content,
        preview: file.kind == CollectionFileKind::App,
    });
    state.sidebar.context_menu = None;
    Task::none()
}

fn save_file(state: &mut AppState) -> Task<Message> {
    let Some(editor) = state.sidebar.file_editor.clone() else {
        return Task::none();
    };
    if crate::app::boot::bru_file_op_blocked(state, &editor.collection_id) {
        return Task::none();
    }
    let written = match editor.kind {
        CollectionFileKind::Js => std::fs::write(&editor.path, &editor.content),
        CollectionFileKind::App => {
            // Re-read and re-parse the file being saved: if it no
            // longer parses, refuse instead of writing the edited
            // code into an empty document over the original.
            let parsed = std::fs::read_to_string(&editor.path).and_then(|text| {
                serde_yaml_bw::from_str::<serde_json::Value>(&text)
                    .map_err(|e| std::io::Error::other(format!("couldn't parse the app file: {e}")))
            });
            let mut doc = match parsed {
                Ok(doc) if doc.is_object() => doc,
                Ok(_) => {
                    return {
                        state.status_message = Some(format!(
                            "Couldn't save {}: it isn't a YAML mapping",
                            editor.path.display()
                        ));
                        Task::none()
                    };
                }
                Err(e) => {
                    return {
                        state.status_message =
                            Some(format!("Couldn't save {}: {e}", editor.path.display()));
                        Task::none()
                    };
                }
            };
            if editor.content.trim().is_empty() {
                if let Some(map) = doc.as_object_mut() {
                    map.remove("code");
                }
            } else {
                doc["code"] = serde_json::Value::String(editor.content.clone());
            }
            match serde_yaml_bw::to_string(&doc) {
                Ok(text) => std::fs::write(&editor.path, text),
                Err(e) => Err(std::io::Error::other(e.to_string())),
            }
        }
    };
    match written {
        Ok(()) => {
            if let Some(open) = &mut state.sidebar.file_editor {
                open.original.clone_from(&open.content);
            }
            state.status_message = Some(format!("Saved {}", editor.path.display()));
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't save {}: {e}", editor.path.display()));
        }
    }
    Task::none()
}

fn preview_in_browser(state: &mut AppState) -> Task<Message> {
    let Some(editor) = &state.sidebar.file_editor else {
        return Task::none();
    };
    let html = if editor.content.trim().is_empty() {
        "<!doctype html><title>App</title><p>No app yet. Add HTML/JS in the Code view and save to render a custom UI for this app.</p>".to_owned()
    } else {
        editor.content.clone()
    };
    let path = std::env::temp_dir().join(format!(
        "nyawit-app-preview-{}.html",
        editor.name.replace(['/', '\\', ' '], "-")
    ));
    match std::fs::write(&path, html) {
        Ok(()) => Task::done(Message::App(AppMsg::OpenUrl(path.display().to_string()))),
        Err(e) => {
            state.status_message = Some(format!("Couldn't write the preview: {e}"));
            Task::none()
        }
    }
}

fn clone_item(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    if let Some(file) = state
        .sidebar
        .collection_files
        .iter()
        .find(|f| f.id == id)
        .cloned()
    {
        return clone_file(state, &file);
    }
    if state.collections.iter().any(|c| c.id == id) {
        return open_create(state, Some(id.to_owned()));
    }
    if state.groups.iter().any(|g| g.id == id) {
        clone_folder(state, id);
        return Task::none();
    }
    if let Some(request) = state.requests.values().flatten().find(|r| r.id == id) {
        let collection_id = request.collection_id.clone();
        return super::tree::handle(
            state,
            SidebarMsg::CloneRequest {
                id: id.to_owned(),
                collection_id,
            },
        );
    }
    Task::none()
}

fn clone_file(state: &mut AppState, file: &CollectionFile) -> Task<Message> {
    if crate::app::boot::bru_file_op_blocked(state, &file.collection_id) {
        return Task::none();
    }
    let Some(root) = state.folder_collections.get(&file.collection_id).cloned() else {
        return Task::none();
    };
    let source = root.join(&file.relative);
    let dir = source
        .parent()
        .map_or_else(|| root.clone(), Path::to_path_buf);
    let stem = source
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = source
        .extension()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let mut candidate = dir.join(format!("{stem} copy.{ext}"));
    let mut suffix = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} copy {suffix}.{ext}"));
        suffix += 1;
    }
    match std::fs::copy(&source, &candidate) {
        Ok(_) => {
            if file.kind == CollectionFileKind::App {
                // The copy's info.name follows its file, as Bruno's
                // does — when the copy parses. An unparseable app is
                // cloned byte for byte, never rewritten from an
                // empty document.
                let parsed = std::fs::read_to_string(&candidate).and_then(|text| {
                    serde_yaml_bw::from_str::<serde_json::Value>(&text)
                        .map_err(|e| std::io::Error::other(e.to_string()))
                });
                match parsed {
                    Ok(mut doc) if doc.is_object() => {
                        let copy_name = candidate
                            .file_stem()
                            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                        doc["info"]["name"] = serde_json::Value::String(copy_name);
                        if let Ok(text) = serde_yaml_bw::to_string(&doc) {
                            let _ = std::fs::write(&candidate, text);
                        }
                    }
                    _ => {
                        state.status_message = Some(format!(
                            "Cloned to {}, but its contents don't parse, so its name inside was left alone",
                            candidate.display()
                        ));
                        refresh_collection_files(state);
                        return Task::none();
                    }
                }
            }
            refresh_collection_files(state);
            state.status_message = Some(format!("Cloned to {}", candidate.display()));
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't clone {}: {e}", source.display()));
        }
    }
    Task::none()
}

/// Duplicates a folder subtree beside the original, requests included.
fn clone_folder(state: &mut AppState, id: &str) {
    crate::app::lazy::ensure_subtree(state, id);
    let Some(original) = state.groups.iter().find(|g| g.id == id).cloned() else {
        return;
    };
    let Some(collection_id) = workspace::root_collection_of(&state.groups, id) else {
        return;
    };
    let siblings: Vec<String> = state
        .groups
        .iter()
        .filter(|g| {
            g.parent_id == original.parent_id
                && g.parent_is_collection == original.parent_is_collection
        })
        .map(|g| g.name.clone())
        .collect();
    let mut copy_name = format!("{} copy", original.name);
    let mut suffix = 2;
    while siblings.iter().any(|n| n.eq_ignore_ascii_case(&copy_name)) {
        copy_name = format!("{} copy {suffix}", original.name);
        suffix += 1;
    }
    // Map every group in the subtree to a fresh id, parents first.
    let mut order = vec![id.to_owned()];
    let mut index = 0;
    while index < order.len() {
        let parent = order[index].clone();
        index += 1;
        for group in &state.groups {
            if group.parent_id == parent && !group.parent_is_collection {
                order.push(group.id.clone());
            }
        }
    }
    let mut remap: HashMap<String, String> = HashMap::new();
    let mut new_groups = Vec::new();
    for old_id in &order {
        let Some(group) = state.groups.iter().find(|g| &g.id == old_id) else {
            continue;
        };
        let new_id = uuid::Uuid::new_v4().to_string();
        remap.insert(old_id.clone(), new_id.clone());
        let mut copy = group.clone();
        copy.id = new_id;
        if old_id == id {
            copy.name.clone_from(&copy_name);
            copy.sort_order = workspace::next_group_order(
                &state.groups,
                &original.parent_id,
                original.parent_is_collection,
            );
        } else if let Some(parent) = remap.get(&group.parent_id) {
            copy.parent_id.clone_from(parent);
        }
        new_groups.push(copy);
    }
    let mut changes: Vec<nyawit_core::store::Change> = new_groups
        .iter()
        .cloned()
        .map(nyawit_core::store::Change::AddGroup)
        .collect();
    let mut new_requests = Vec::new();
    if let Some(requests) = state.requests.get(&collection_id) {
        for request in requests {
            if let Some(group_id) = &request.group_id
                && let Some(new_group) = remap.get(group_id)
            {
                let mut copy = request.clone();
                copy.id = uuid::Uuid::new_v4().to_string();
                copy.group_id = Some(new_group.clone());
                changes.push(nyawit_core::store::Change::PutRequest(Box::new(
                    copy.clone(),
                )));
                new_requests.push(copy);
            }
        }
    }
    state.write(changes);
    state.groups.extend(new_groups);
    state
        .requests
        .entry(collection_id.clone())
        .or_default()
        .extend(new_requests);
    // Identity is the file's place: write the folder tree, then reload
    // so the copies take the ids their files derive.
    crate::app::boot::persist_workspace_folders(state);
    if state.folder_collections.contains_key(&collection_id) {
        super::super::workspaces::reload_workspace(state);
        refresh_collection_files(state);
    }
    state.status_message = Some(format!("Cloned folder '{copy_name}'"));
}

fn copy_item(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let text = if let Some(file) = state
        .sidebar
        .collection_files
        .iter()
        .find(|f| f.id == id)
        .cloned()
    {
        state
            .folder_collections
            .get(&file.collection_id)
            .and_then(|root| std::fs::read_to_string(root.join(&file.relative)).ok())
    } else if let Some(request) = state
        .requests
        .values()
        .flatten()
        .find(|r| r.id == id)
        .cloned()
    {
        crate::app::lazy::load_request(state, id);
        let request = state
            .requests
            .values()
            .flatten()
            .find(|r| r.id == id)
            .cloned()
            .unwrap_or(request);
        let collection = state
            .collections
            .iter()
            .find(|c| c.id == request.collection_id)
            .cloned();
        collection.map(|collection| {
            let imported = crate::domain::group::ImportedCollection {
                collection,
                requests: vec![request],
                groups: Vec::new(),
            };
            crate::services::import::bruno_export_yaml(
                &imported,
                crate::services::import::ExportOptions::default(),
            )
        })
    } else if state.groups.iter().any(|g| g.id == id) {
        crate::app::lazy::ensure_subtree(state, id);
        let collection_id = workspace::root_collection_of(&state.groups, id);
        collection_id.and_then(|collection_id| {
            let collection = state
                .collections
                .iter()
                .find(|c| c.id == collection_id)?
                .clone();
            let imported = workspace::collection_from_state(state, &collection);
            Some(crate::services::import::bruno_export_yaml(
                &imported,
                crate::services::import::ExportOptions::default(),
            ))
        })
    } else {
        None
    };
    match text {
        Some(text) => {
            state.status_message = Some(crate::i18n::tr("Copied to the clipboard").to_owned());
            iced::clipboard::write(text)
        }
        None => Task::none(),
    }
}

/// The on-disk path a row stands for, when it has one.
fn item_path(state: &AppState, id: &str) -> Option<PathBuf> {
    if let Some(file) = state.sidebar.collection_files.iter().find(|f| f.id == id) {
        return state
            .folder_collections
            .get(&file.collection_id)
            .map(|root| root.join(&file.relative));
    }
    if let Some(root) = state.folder_collections.get(id) {
        return Some(root.clone());
    }
    if state.groups.iter().any(|g| g.id == id) {
        return parent_dir(state, id, false);
    }
    if let Some(request) = state.requests.values().flatten().find(|r| r.id == id) {
        let root = state.folder_collections.get(&request.collection_id)?;
        let mut dir = root.clone();
        if let Some(group_id) = &request.group_id {
            for segment in crate::app::boot::group_chain(state, Some(group_id)) {
                dir.push(segment);
            }
        }
        return Some(dir);
    }
    None
}

fn reveal_item(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let Some(path) = item_path(state, id) else {
        state.status_message =
            Some(crate::i18n::tr("This item has no folder on disk yet").to_owned());
        return Task::none();
    };
    let target = if path.is_dir() {
        path
    } else {
        path.parent().map_or(path.clone(), Path::to_path_buf)
    };
    Task::done(Message::App(AppMsg::OpenUrl(target.display().to_string())))
}

fn open_terminal(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let Some(path) = item_path(state, id) else {
        state.status_message =
            Some(crate::i18n::tr("This item has no folder on disk yet").to_owned());
        return Task::none();
    };
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().map_or(path.clone(), Path::to_path_buf)
    };
    match spawn_terminal(&dir) {
        Ok(()) => Task::none(),
        Err(e) => {
            state.status_message = Some(format!("Couldn't open a terminal: {e}"));
            Task::none()
        }
    }
}

fn spawn_terminal(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "cmd"])
            .current_dir(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-a", "Terminal"])
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        for (program, args) in [
            ("x-terminal-emulator", Vec::<&str>::new()),
            ("gnome-terminal", Vec::new()),
            ("konsole", Vec::new()),
            ("xfce4-terminal", Vec::new()),
            ("alacritty", Vec::new()),
            ("kitty", Vec::new()),
            ("xterm", Vec::new()),
        ] {
            if std::process::Command::new(program)
                .args(&args)
                .current_dir(dir)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        Err("no terminal emulator found".to_owned())
    }
}

fn ignore_folder(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let Some(collection_id) = workspace::root_collection_of(&state.groups, id) else {
        return Task::none();
    };
    let Some(root) = state.folder_collections.get(&collection_id).cloned() else {
        state.status_message =
            Some(crate::i18n::tr("Ignore needs a collection folder on disk").to_owned());
        return Task::none();
    };
    if crate::app::boot::bru_file_op_blocked(state, &collection_id) {
        return Task::none();
    }
    let relative = crate::app::boot::group_chain(state, Some(id)).join("/");
    match nyawit_store::collection_folder::ignore_path(&root, &relative) {
        Ok(()) => {
            // The folder leaves the tree; its files stay where they are.
            let mut subtree = vec![id.to_owned()];
            let mut index = 0;
            while index < subtree.len() {
                let parent = subtree[index].clone();
                index += 1;
                for group in &state.groups {
                    if group.parent_id == parent && !group.parent_is_collection {
                        subtree.push(group.id.clone());
                    }
                }
            }
            state.groups.retain(|g| !subtree.contains(&g.id));
            if let Some(requests) = state.requests.get_mut(&collection_id) {
                requests.retain(|r| r.group_id.as_ref().is_none_or(|g| !subtree.contains(g)));
            }
            refresh_collection_files(state);
            state.status_message = Some(format!(
                "Ignored '{relative}' — it stays on disk, out of the collection"
            ));
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't ignore the folder: {e}"));
        }
    }
    Task::none()
}

fn info_opened(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let path =
        item_path(state, id).map_or_else(|| "—".to_owned(), |path| path.display().to_string());
    let (title, mut lines) =
        if let Some(file) = state.sidebar.collection_files.iter().find(|f| f.id == id) {
            (
                file.name.clone(),
                vec![
                    (
                        "Type".to_owned(),
                        match file.kind {
                            CollectionFileKind::App => "App".to_owned(),
                            CollectionFileKind::Js => "JS File".to_owned(),
                        },
                    ),
                    ("Path".to_owned(), path),
                ],
            )
        } else if let Some(group) = state.groups.iter().find(|g| g.id == id) {
            let subtree = workspace::groups_under(state, id);
            let requests = state
                .requests
                .values()
                .flatten()
                .filter(|r| {
                    r.group_id
                        .as_ref()
                        .is_some_and(|g| g == id || subtree.contains(g))
                })
                .count();
            (
                group.name.clone(),
                vec![
                    ("Type".to_owned(), "Folder".to_owned()),
                    ("Requests".to_owned(), requests.to_string()),
                    ("Path".to_owned(), path),
                ],
            )
        } else if let Some(request) = state.requests.values().flatten().find(|r| r.id == id) {
            (
                request.name.clone(),
                vec![
                    ("Type".to_owned(), "Request".to_owned()),
                    ("Method".to_owned(), request.method.as_str().to_owned()),
                    ("URL".to_owned(), request.url.clone()),
                    ("Path".to_owned(), path),
                ],
            )
        } else if let Some(collection) = state.collections.iter().find(|c| c.id == id) {
            (
                collection.name.clone(),
                vec![
                    ("Type".to_owned(), "Collection".to_owned()),
                    ("Path".to_owned(), path),
                ],
            )
        } else {
            return Task::none();
        };
    if let Some(meta) = item_path(state, id).and_then(|p| std::fs::metadata(p).ok())
        && meta.is_file()
    {
        lines.push(("Size".to_owned(), format!("{} bytes", meta.len())));
    }
    state.sidebar.info_dialog = Some(InfoDialog { title, lines });
    Task::none()
}

fn settings_opened(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    state.chrome.open_menu = None;
    // Bruno gives a folder its own Docs/Settings (tags included), so
    // the dialog targets the folder when a folder row asked, and the
    // collection when a collection row did.
    let (collection_id, group_id, docs, description, tags, defaults, var_rows) =
        if let Some(collection) = state.collections.iter().find(|c| c.id == id) {
            (
                collection.id.clone(),
                None,
                collection.docs.clone(),
                collection.description.clone(),
                collection.tags.clone(),
                collection.defaults.clone(),
                collection
                    .variables
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            value.clone(),
                            collection
                                .variable_descriptions
                                .get(name)
                                .cloned()
                                .unwrap_or_default(),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        } else if let Some(group) = state.groups.iter().find(|g| g.id == id) {
            let Some(root) = workspace::root_collection_of(&state.groups, id) else {
                return Task::none();
            };
            (
                root,
                Some(group.id.clone()),
                group.docs.clone(),
                group.description.clone(),
                group.tags.clone(),
                group.defaults.clone(),
                group
                    .defaults
                    .variables
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            value.clone(),
                            group
                                .defaults
                                .variable_descriptions
                                .get(name)
                                .cloned()
                                .unwrap_or_default(),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            return Task::none();
        };
    state.sidebar.collection_settings = Some(CollectionSettings {
        collection_id,
        group_id,
        tab: SettingsTab::Overview,
        docs_original: docs.clone(),
        docs_editor: iced::widget::text_editor::Content::with_text(&docs),
        docs,
        description,
        tags,
        tag_input: String::new(),
        secret_rows: defaults
            .secret_variables
            .iter()
            .map(|(n, v)| (n.clone(), v.clone()))
            .collect(),
        pre_editor: iced::widget::text_editor::Content::with_text(&defaults.pre_request_script),
        test_editor: iced::widget::text_editor::Content::with_text(&defaults.test_script),
        defaults,
        var_rows,
    });
    Task::none()
}

fn settings_field_changed(state: &mut AppState, field: &str, value: String) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    let d = &mut settings.defaults;
    let a = &mut d.auth;
    match field {
        "preset_method" => d.preset_method = value,
        "preset_url" => d.preset_url = value,
        "preset_body_type" => d.preset_body_type = value,
        "proxy_mode" => d.proxy_mode = value,
        "proxy_url" => d.proxy_url = value,
        "proxy_no_proxy" => d.proxy_no_proxy = value,
        "client_cert_path" => d.client_cert_path = value,
        "client_key_path" => d.client_key_path = value,
        "ca_cert_path" => d.ca_cert_path = value,
        "bearer_token" => a.bearer_token = value,
        "basic_user" => a.basic_user = value,
        "basic_pass" => a.basic_pass = value,
        "api_key_name" => a.api_key_name = value,
        "api_key_value" => a.api_key_value = value,
        "api_key_location" => {
            a.api_key_location = if value == "query" {
                nyawit_core::domain::request::ApiKeyLocation::Query
            } else {
                nyawit_core::domain::request::ApiKeyLocation::Header
            };
        }
        "cookie_string" => a.cookie_string = value,
        "jwt_secret" => a.jwt_secret = value,
        "jwt_subject" => a.jwt_subject = value,
        "jwt_algo" => a.jwt_algo = value,
        "oauth_token_url" => a.oauth_token_url = value,
        "oauth_auth_url" => a.oauth_auth_url = value,
        "oauth_client_id" => a.oauth_client_id = value,
        "oauth_client_secret" => a.oauth_client_secret = value,
        "oauth_scopes" => a.oauth_scopes = value,
        "oauth_access_token" => a.oauth_access_token = value,
        "oauth_refresh_token" => a.oauth_refresh_token = value,
        "oauth_grant" => a.oauth_grant = value,
        "digest_user" => a.digest_user = value,
        "digest_pass" => a.digest_pass = value,
        "ntlm_user" => a.ntlm_user = value,
        "ntlm_pass" => a.ntlm_pass = value,
        "ntlm_domain" => a.ntlm_domain = value,
        "aws_access_key_id" => a.aws_access_key_id = value,
        "aws_secret_access_key" => a.aws_secret_access_key = value,
        "aws_session_token" => a.aws_session_token = value,
        "aws_service" => a.aws_service = value,
        "aws_region" => a.aws_region = value,
        "aws_profile_name" => a.aws_profile_name = value,
        "oauth1_consumer_key" => a.oauth1_consumer_key = value,
        "oauth1_consumer_secret" => a.oauth1_consumer_secret = value,
        "oauth1_access_token" => a.oauth1_access_token = value,
        "oauth1_access_token_secret" => a.oauth1_access_token_secret = value,
        "oauth1_callback_url" => a.oauth1_callback_url = value,
        "oauth1_signature_method" => a.oauth1_signature_method = value,
        _ => {}
    }
}

fn settings_row_changed(
    state: &mut AppState,
    kind: SettingsRowKind,
    index: usize,
    part: usize,
    value: String,
) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers => {
            if let Some(row) = settings.defaults.headers.get_mut(index) {
                if part == 0 {
                    row.key = value;
                } else {
                    row.value = value;
                }
            }
        }
        SettingsRowKind::Vars => {
            if let Some(row) = settings.var_rows.get_mut(index) {
                match part {
                    0 => row.0 = value,
                    1 => row.1 = value,
                    _ => row.2 = value,
                }
            }
        }
        SettingsRowKind::Secrets => {
            if let Some(row) = settings.secret_rows.get_mut(index) {
                if part == 0 {
                    row.0 = value;
                } else {
                    row.1 = value;
                }
            }
        }
        SettingsRowKind::Assertions => {
            if let Some(row) = settings.defaults.assertions.get_mut(index) {
                match part {
                    0 => row.expression = value,
                    1 => row.operator = value,
                    _ => row.value = value,
                }
            }
        }
        SettingsRowKind::ProtoFiles => {
            if let Some(row) = settings.defaults.proto_files.get_mut(index) {
                *row = value;
            }
        }
        SettingsRowKind::ProtoDirs => {
            if let Some(row) = settings.defaults.proto_import_dirs.get_mut(index) {
                *row = value;
            }
        }
    }
}

fn settings_row_added(state: &mut AppState, kind: SettingsRowKind) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers => settings
            .defaults
            .headers
            .push(nyawit_core::domain::request::KeyValue::new_empty()),
        SettingsRowKind::Vars => settings.var_rows.push(Default::default()),
        SettingsRowKind::Secrets => settings.secret_rows.push(Default::default()),
        SettingsRowKind::Assertions => {
            settings
                .defaults
                .assertions
                .push(nyawit_core::domain::collection::Assertion::new(
                    String::new(),
                    "eq".to_owned(),
                    String::new(),
                ));
        }
        SettingsRowKind::ProtoFiles => settings.defaults.proto_files.push(String::new()),
        SettingsRowKind::ProtoDirs => settings.defaults.proto_import_dirs.push(String::new()),
    }
}

fn settings_row_removed(state: &mut AppState, kind: SettingsRowKind, index: usize) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers if index < settings.defaults.headers.len() => {
            settings.defaults.headers.remove(index);
        }
        SettingsRowKind::Vars if index < settings.var_rows.len() => {
            settings.var_rows.remove(index);
        }
        SettingsRowKind::Secrets if index < settings.secret_rows.len() => {
            settings.secret_rows.remove(index);
        }
        SettingsRowKind::Assertions if index < settings.defaults.assertions.len() => {
            settings.defaults.assertions.remove(index);
        }
        SettingsRowKind::ProtoFiles if index < settings.defaults.proto_files.len() => {
            settings.defaults.proto_files.remove(index);
        }
        SettingsRowKind::ProtoDirs if index < settings.defaults.proto_import_dirs.len() => {
            settings.defaults.proto_import_dirs.remove(index);
        }
        _ => {}
    }
}

fn settings_row_toggled(state: &mut AppState, kind: SettingsRowKind, index: usize) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers => {
            if let Some(row) = settings.defaults.headers.get_mut(index) {
                row.enabled = !row.enabled;
            }
        }
        SettingsRowKind::Assertions => {
            if let Some(row) = settings.defaults.assertions.get_mut(index) {
                row.enabled = !row.enabled;
            }
        }
        _ => {}
    }
}

fn settings_saved(state: &mut AppState) -> Task<Message> {
    let Some(mut settings) = state.sidebar.collection_settings.clone() else {
        return Task::none();
    };
    // Draft -> model defaults: scripts from editors, vars/secrets rows.
    settings.defaults.pre_request_script = settings.pre_editor.text();
    settings.defaults.test_script = settings.test_editor.text();
    let variables: std::collections::BTreeMap<String, String> = settings
        .var_rows
        .iter()
        .filter(|(name, _, _)| !name.trim().is_empty())
        .map(|(name, value, _)| (name.trim().to_owned(), value.clone()))
        .collect();
    let descriptions: std::collections::BTreeMap<String, String> = settings
        .var_rows
        .iter()
        .filter(|(name, _, desc)| !name.trim().is_empty() && !desc.trim().is_empty())
        .map(|(name, _, desc)| (name.trim().to_owned(), desc.clone()))
        .collect();
    settings.defaults.secret_variables = settings
        .secret_rows
        .iter()
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, value)| (name.trim().to_owned(), value.clone()))
        .collect();
    if settings.group_id.is_some() {
        settings.defaults.variables = variables.clone();
        settings.defaults.variable_descriptions = descriptions.clone();
    } else {
        settings.defaults.variables.clear();
        settings.defaults.variable_descriptions.clear();
    }
    settings.defaults.normalize();
    let changed = if let Some(group_id) = &settings.group_id {
        match state.groups.iter_mut().find(|g| &g.id == group_id) {
            Some(group) => {
                let changed = group.docs != settings.docs
                    || group.description != settings.description
                    || group.tags != settings.tags
                    || group.defaults != settings.defaults;
                group.docs.clone_from(&settings.docs);
                group.description.clone_from(&settings.description);
                group.tags.clone_from(&settings.tags);
                group.defaults.clone_from(&settings.defaults);
                changed
            }
            None => false,
        }
    } else {
        match state
            .collections
            .iter_mut()
            .find(|c| c.id == settings.collection_id)
        {
            Some(collection) => {
                let changed = collection.docs != settings.docs
                    || collection.description != settings.description
                    || collection.tags != settings.tags
                    || collection.defaults != settings.defaults
                    || collection.variables != variables
                    || collection.variable_descriptions != descriptions;
                collection.docs.clone_from(&settings.docs);
                collection.description.clone_from(&settings.description);
                collection.tags.clone_from(&settings.tags);
                collection.defaults.clone_from(&settings.defaults);
                collection.variables = variables;
                collection.variable_descriptions = descriptions;
                changed
            }
            None => false,
        }
    };
    if !changed {
        state.status_message =
            Some(crate::i18n::translate("collection.settings.no_changes").to_string());
        return Task::none();
    }
    // Secret values to local app data only; the folder write below
    // carries names with `secret: true` and no values.
    {
        let owner = state
            .folder_collections
            .get(&settings.collection_id)
            .map_or_else(
                || settings.collection_id.clone(),
                |p| p.to_string_lossy().into_owned(),
            );
        let scope = settings.group_id.clone().unwrap_or_default();
        let state_root = crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir);
        if let Err(e) = nyawit_store::collection_secrets::sync(
            &state_root,
            &owner,
            &scope,
            &settings.defaults.secret_variables,
        ) {
            state.status_message = Some(format!("Couldn't save secret values locally: {e}"));
            return Task::none();
        }
    }
    if state
        .folder_collections
        .contains_key(&settings.collection_id)
    {
        match crate::app::boot::write_folder_collection(state, &settings.collection_id) {
            Ok(()) => {
                if let Some(open) = &mut state.sidebar.collection_settings {
                    open.docs_original.clone_from(&open.docs);
                    open.defaults.clone_from(&settings.defaults);
                }
                state.status_message = Some(
                    crate::i18n::translate(if settings.group_id.is_some() {
                        "collection.settings.folder_saved"
                    } else {
                        "collection.settings.saved"
                    })
                    .to_string(),
                );
            }
            Err(e) => {
                state.status_message = Some(format!("Couldn't save: {e}"));
            }
        }
    } else {
        // Native collection: persist through the store.
        if let Some(collection) = state
            .collections
            .iter()
            .find(|c| c.id == settings.collection_id)
            .cloned()
        {
            state.write(vec![nyawit_core::store::Change::PutCollection(collection)]);
        }
        state.status_message =
            Some(crate::i18n::translate("collection.settings.saved").to_string());
    }
    state.session_dirty = true;
    Task::none()
}

fn share_proceed(state: &mut AppState) -> Task<Message> {
    let Some(share) = state.sidebar.share_collection.clone() else {
        return Task::none();
    };
    state.sidebar.share_collection = None;
    super::super::import::share_export(state, &share.collection_id, share.format)
}

fn share_git_init(state: &mut AppState) -> Task<Message> {
    let Some(share) = &state.sidebar.share_collection else {
        return Task::none();
    };
    let Some(root) = state.folder_collections.get(&share.collection_id).cloned() else {
        state.status_message =
            Some(crate::i18n::tr("Share needs a collection folder on disk").to_owned());
        return Task::none();
    };
    if root.join(".git").exists() {
        state.status_message = Some(format!(
            "{} is already a Git repository — push it and share the repository URL with your team.",
            root.display()
        ));
        return Task::none();
    }
    match crate::services::vcs::init(&root) {
        Ok(()) => {
            state.status_message = Some(format!(
                "Git initialized at {}. Push to GitHub, GitLab, or Bitbucket and share the repository URL with your team.",
                root.display()
            ));
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't initialize Git: {e}"));
        }
    }
    Task::none()
}

fn share_embed_copy(state: &mut AppState) -> Task<Message> {
    let Some(share) = &state.sidebar.share_collection else {
        return Task::none();
    };
    let Some(root) = state.folder_collections.get(&share.collection_id).cloned() else {
        return Task::none();
    };
    match crate::services::vcs::remote_url(&root) {
        Some(remote) => {
            let name = state
                .collections
                .iter()
                .find(|c| c.id == share.collection_id)
                .map_or("Collection", |c| c.name.as_str());
            let markdown = format!(
                "[![Fetch in Bruno](https://fetch.usebruno.com/button.svg)](https://fetch.usebruno.com?url={remote} \"{name}\")"
            );
            state.status_message =
                Some(crate::i18n::tr("Embed button copied to the clipboard").to_owned());
            iced::clipboard::write(markdown)
        }
        None => {
            state.status_message = Some(
                "Creating an embedded 'Fetch in Bruno' button requires a synchronized local and remote Git repository"
                    .to_owned(),
            );
            Task::none()
        }
    }
}

fn remove_asked(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let Some(collection) = state.collections.iter().find(|c| c.id == id) else {
        return Task::none();
    };
    let path = state
        .folder_collections
        .get(id)
        .cloned()
        .unwrap_or_else(|| state.workspace_dir.clone());
    state.sidebar.remove_collection = Some(RemoveCollection {
        collection_id: id.to_owned(),
        name: collection.name.clone(),
        path,
    });
    Task::none()
}

/// Bruno's Remove: the collection closes here; every file stays on disk
/// and can be re-opened later. The manifest/registry entry goes, the
/// folder does not.
fn remove_confirmed(state: &mut AppState) -> Task<Message> {
    let Some(pending) = state.sidebar.remove_collection.take() else {
        return Task::none();
    };
    let id = &pending.collection_id;
    // Unsaved tabs of this collection ask first, as on quit:
    // removing closes its tabs, and a dirty one would lose its
    // edits without a prompt.
    super::super::app_msg::refresh_modified_flags(state);
    if state.tabs.tabs.iter().any(|tab| {
        tab.modified
            && (tab.saved_as.as_ref().is_some_and(|(cid, _)| cid == id)
                || tab
                    .example
                    .as_ref()
                    .is_some_and(|example| &example.collection_id == id))
    }) {
        state.status_message = Some(format!(
            "'{}' has unsaved tabs — save or discard them before removing it",
            pending.name
        ));
        return Task::none();
    }
    // The manifest/registry entries go first, and a failure there
    // stops the removal: closing the collection here while its
    // entry survives would resurrect it on the next load, with no
    // sign anything went wrong.
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir)
        && let Err(e) =
            nyawit_store::bruno_workspace::remove_collection(&state.workspace_dir, &pending.path)
    {
        state.status_message = Some(format!(
            "Couldn't remove '{}' from the workspace: {e}",
            pending.name
        ));
        return Task::none();
    }
    match state.collection_folders.remove(&pending.path) {
        // Not registered is the ordinary case for a workspace
        // collection; anything else is a real failure.
        Ok(()) | Err(nyawit_store::CollectionRegistryError::NotFound) => {}
        Err(e) => {
            state.status_message = Some(format!(
                "Couldn't unregister '{}': {e}",
                pending.name
            ));
            return Task::none();
        }
    }
    let group_ids = workspace::groups_under(state, id);
    let request_ids: Vec<String> = state
        .requests
        .get(id)
        .into_iter()
        .flatten()
        .map(|r| r.id.clone())
        .collect();
    state.lazy.forget_collection(id, &group_ids, &request_ids);
    state.groups.retain(|g| !group_ids.contains(&g.id));
    state.collections.retain(|c| &c.id != id);
    state.requests.remove(id);
    // Its open tabs close with it; leaving one behind restored the
    // removed collection's request on the next launch.
    state.tabs.tabs.retain(|tab| {
        tab.saved_as.as_ref().is_none_or(|(cid, _)| cid != id)
            && tab
                .example
                .as_ref()
                .is_none_or(|example| &example.collection_id != id)
    });
    if state.tabs.tabs.is_empty() {
        state
            .tabs
            .tabs
            .push(crate::state::tabs::RequestTabState::new());
    }
    state.tabs.active = state.tabs.active.min(state.tabs.tabs.len() - 1);
    state.folder_collections.remove(id);
    // Its folder environments close with it. Dropping only the
    // ownership map left them in `environments`, where the scope
    // filter reads an ownerless environment as a workspace global —
    // another collection's variables (secrets included) offered
    // everywhere. The workspace's own globals (owner = workspace
    // dir) are not this collection's and stay.
    if pending.path != state.workspace_dir {
        let orphaned: Vec<String> = state
            .folder_environments
            .iter()
            .filter(|(_, owner)| *owner == &pending.path)
            .map(|(env_id, _)| env_id.clone())
            .collect();
        state
            .environments
            .retain(|env| !orphaned.contains(&env.id));
        if state
            .sidebar
            .env_editing
            .as_ref()
            .is_some_and(|editing| orphaned.contains(editing))
        {
            state.sidebar.close_environment_editor();
        }
    }
    state
        .folder_environments
        .retain(|_, owner| owner != &pending.path);
    state.write(vec![nyawit_core::store::Change::DeleteCollection {
        id: id.clone(),
    }]);
    refresh_collection_files(state);
    state.status_message = Some(format!(
        "Removed '{}' — its files stay at {}",
        pending.name,
        pending.path.display()
    ));
    Task::none()
}

/// Bruno's Move into Workspace confirmation, opened from the menu item
/// that used to move at once.
pub(super) fn move_asked(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let Some(root) = state.folder_collections.get(id).cloned() else {
        state.status_message =
            Some(crate::i18n::tr("That collection is not a folder collection.").to_owned());
        return Task::none();
    };
    if root.starts_with(&state.workspace_dir) {
        state.status_message =
            Some(crate::i18n::tr("That collection is already inside this workspace.").to_owned());
        return Task::none();
    }
    let name = state
        .collections
        .iter()
        .find(|c| c.id == id)
        .map_or_else(|| "Collection".to_owned(), |c| c.name.clone());
    state.sidebar.move_workspace = Some(MoveWorkspace {
        collection_id: id.to_owned(),
        name,
        path: root,
        destination: state.workspace_dir.join("collections"),
        workspace_name: state.workspaces.active().name.clone(),
    });
    Task::none()
}

fn openapi_connect(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = state.sidebar.openapi_dialog.clone() else {
        return Task::none();
    };
    if dialog.by_url {
        let url = dialog.url.trim().to_owned();
        if url.is_empty() {
            if let Some(open) = &mut state.sidebar.openapi_dialog {
                open.error = Some("Enter the spec URL".to_owned());
            }
            return Task::none();
        }
        let collection_id = dialog.collection_id.clone();
        return Task::perform(
            async move {
                let response = reqwest::get(&url)
                    .await
                    .map_err(|e| format!("Couldn't fetch the spec: {e}"))?;
                let text = response
                    .text()
                    .await
                    .map_err(|e| format!("Couldn't read the spec: {e}"))?;
                Ok((url, text))
            },
            move |result| {
                let _ = &collection_id;
                Message::Sidebar(SidebarMsg::OpenApiFilePicked(result))
            },
        );
    }
    Task::perform(
        async {
            let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title("Connect to OpenAPI Spec — choose the spec file")
                .add_filter("OpenAPI", &["json", "yml", "yaml"])
                .pick_file()
                .await
            else {
                return Err("cancelled".to_owned());
            };
            let path = handle.path().to_path_buf();
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
            Ok((path.display().to_string(), text))
        },
        |result| Message::Sidebar(SidebarMsg::OpenApiFilePicked(result)),
    )
}

fn openapi_file_picked(
    state: &mut AppState,
    result: Result<(String, String), String>,
) -> Task<Message> {
    let Some(dialog) = state.sidebar.openapi_dialog.clone() else {
        return Task::none();
    };
    let (source, text) = match result {
        Ok(pair) => pair,
        Err(e) => {
            if e != "cancelled"
                && let Some(open) = &mut state.sidebar.openapi_dialog
            {
                open.error = Some(e);
            }
            return Task::none();
        }
    };
    // Sync: the spec's operations land in the collection, matched by
    // operationId where a previous connect recorded one — the refresh
    // merge the source importer already does.
    match crate::services::import::import_collection(&text) {
        Ok(outcome) => {
            let mut added = 0;
            for imported in outcome.collections {
                for request in imported.all_requests() {
                    let exists = state
                        .requests
                        .get(&dialog.collection_id)
                        .is_some_and(|bucket| bucket.iter().any(|r| r.name == request.name));
                    if !exists {
                        let mut request = request.clone();
                        request.collection_id.clone_from(&dialog.collection_id);
                        request.group_id = None;
                        state.write(vec![nyawit_core::store::Change::PutRequest(Box::new(
                            request.clone(),
                        ))]);
                        state
                            .requests
                            .entry(dialog.collection_id.clone())
                            .or_default()
                            .push(request);
                        added += 1;
                    }
                }
            }
            crate::app::boot::persist_workspace_folders(state);
            state.sidebar.openapi_dialog = None;
            state.status_message = Some(format!(
                "Connected to {source}: {added} new request{} synced into the collection",
                if added == 1 { "" } else { "s" }
            ));
        }
        Err(e) => {
            if let Some(open) = &mut state.sidebar.openapi_dialog {
                open.error = Some(format!("Couldn't read that spec: {e}"));
            }
        }
    }
    Task::none()
}

fn generate_code(state: &mut AppState, collection_id: &str, request_id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    crate::app::lazy::load_request(state, request_id);
    let Some(request) = state
        .requests
        .get(collection_id)
        .and_then(|bucket| bucket.iter().find(|r| r.id == request_id))
        .cloned()
    else {
        return Task::none();
    };
    state.tabs.open_request(&request);
    Task::done(Message::Request(crate::message::RequestMsg::ExportCurl))
}

fn create_example(state: &mut AppState, collection_id: &str, request_id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    crate::app::lazy::load_request(state, request_id);
    let Some(request) = state
        .requests
        .get_mut(collection_id)
        .and_then(|bucket| bucket.iter_mut().find(|r| r.id == request_id))
    else {
        return Task::none();
    };
    let count = request.examples.len();
    let name = if count == 0 {
        "example".to_owned()
    } else {
        format!("example {}", count + 1)
    };
    request
        .examples
        .push(crate::domain::collection::RequestExample {
            name,
            description: String::new(),
            request: crate::domain::collection::ExampleRequest {
                method: request.method.clone(),
                url: request.url.clone(),
                headers: request.headers.clone(),
                params: request.params.clone(),
                body_type: request.body_type,
                body: request.body.clone(),
            },
            response: Default::default(),
        });
    let index = request.examples.len() - 1;
    let request = request.clone();
    state
        .sidebar
        .expanded_examples
        .insert(request_id.to_owned());
    crate::app::boot::persist_workspace_folders(state);
    state.tabs.open_example(&request, index);
    state.status_message = Some(crate::i18n::tr("Example created").to_owned());
    Task::none()
}

#[cfg(test)]
mod tests;
