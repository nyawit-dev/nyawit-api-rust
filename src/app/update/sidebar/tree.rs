use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::Task;
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::app::tree::{self as workspace, NodeKind};
use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::group::Group;
use crate::message::{AppMsg, Message, SidebarMsg};
use crate::state::sidebar::{
    CollectionLocation, CollectionLocationKind, DropTarget, Rename, RenameTarget, TreeDrag,
    rename_input_id,
};

/// Two clicks on one request row within this window are Postman's
/// double-click: the second opens the request in a new tab. Rename
/// is never a double-click (Bruno and Postman both open the tab).
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Writes a folder collection to disk at once after a tree creation
/// (new folder, new request, clone): Bruno creates the file when the
/// row appears, and a row that only lives in memory vanishes on the
/// next restart. A failed write says so instead of looking saved.
fn persist_created(state: &mut AppState, collection_id: &str) {
    if state.folder_collections.contains_key(collection_id)
        && let Err(e) = crate::app::boot::write_folder_collection(state, collection_id)
    {
        state.status_message = Some(format!("Couldn't save to the collection folder: {e}"));
    }
}

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    match msg {
        SidebarMsg::RequestOpened(id) => {
            state.sidebar.context_menu = None;
            open_request(state, &id, false);
        }
        SidebarMsg::RequestOpenedInNewTab(id) => {
            state.sidebar.context_menu = None;
            open_request(state, &id, true);
        }
        SidebarMsg::ExamplesToggled(id) => {
            crate::app::lazy::load_request(state, &id);
            if !state.sidebar.expanded_examples.remove(&id) {
                state.sidebar.expanded_examples.insert(id);
            }
        }
        SidebarMsg::NewCollection => {
            new_collection(state, NEW_COLLECTION);
        }
        SidebarMsg::NewRequestIn {
            parent_id,
            parent_is_collection,
        } => new_request(state, &parent_id, parent_is_collection),
        SidebarMsg::NewGroupIn {
            parent_id,
            parent_is_collection,
        } => new_group(state, &parent_id, parent_is_collection, NEW_FOLDER),
        SidebarMsg::CloneRequest { id, collection_id } => {
            return clone_request(state, &id, &collection_id);
        }
        SidebarMsg::RenameStarted(target) => return start_rename(state, target),
        SidebarMsg::RenameEdited(name) => {
            if let Some(target) = state.sidebar.renaming.as_ref().map(|r| r.target.clone()) {
                apply_name(state, &target, name);
            }
        }
        SidebarMsg::RenameFinished => finish_rename(state),
        SidebarMsg::CancelRename => cancel_rename(state),
        SidebarMsg::ContextMenuOpened(id) => {
            super::collection_menu::refresh_collection_files(state);
            state.sidebar.context_menu =
                (state.sidebar.context_menu.as_deref() != Some(&id)).then_some(id);
        }
        SidebarMsg::ContextMenuClosed => state.sidebar.context_menu = None,
        SidebarMsg::ContextShortcut(action) => return context_shortcut(state, &action),
        SidebarMsg::MoveToWorkspace(id) => {
            return super::collection_menu::move_asked(state, &id);
        }
        SidebarMsg::ShowCollectionLocation(id) => show_collection_location(state, &id),
        SidebarMsg::CopyCollectionLocation => return copy_collection_location(state),
        SidebarMsg::OpenCollectionLocationFolder => return open_collection_location_folder(state),
        SidebarMsg::CloseCollectionLocation => state.sidebar.collection_location = None,
        SidebarMsg::FolderLevelLoaded {
            group_id,
            collection_id,
            chain,
            root,
            result,
        } => crate::app::lazy::finish_load_group_level(
            state,
            &group_id,
            &collection_id,
            &chain,
            &root,
            result,
        ),
        gesture => return handle_gesture(state, gesture),
    }
    Task::none()
}

/// A rebindable tree chord while a row menu is open: acts on that row,
/// exactly as the menu item with the same label does.
fn context_shortcut(state: &mut AppState, action: &str) -> Task<Message> {
    let Some(id) = state.sidebar.context_menu.clone() else {
        return Task::none();
    };
    let is_collection = state.collections.iter().any(|c| c.id == id);
    let is_group = state.groups.iter().any(|g| g.id == id);
    let request = find_request(&state.requests, &id).cloned();
    let is_file = state.sidebar.collection_files.iter().any(|f| f.id == id);
    match action {
        "tree_new_request" if is_collection || is_group => {
            state.sidebar.context_menu = None;
            new_request(state, &id, is_collection);
            Task::none()
        }
        "tree_clone" if is_collection => {
            super::collection_menu::handle(state, SidebarMsg::CloneCollectionOpened(id))
        }
        "tree_clone" if is_group || request.is_some() || is_file => {
            super::collection_menu::handle(state, SidebarMsg::CloneItem(id))
        }
        "tree_copy" if is_group || request.is_some() || is_file => {
            super::collection_menu::handle(state, SidebarMsg::CopyItem(id))
        }
        "tree_rename" if is_collection => start_rename(state, RenameTarget::Collection { id }),
        "tree_rename" if is_group => start_rename(state, RenameTarget::Group { id }),
        "tree_rename" if request.is_some() => {
            let collection_id = request.map_or_default(|r| r.collection_id);
            start_rename(state, RenameTarget::Request { id, collection_id })
        }
        "tree_rename" if is_file => start_rename(state, RenameTarget::File { id }),
        "tree_open_terminal" if is_collection || is_group => {
            super::collection_menu::handle(state, SidebarMsg::OpenTerminal(id))
        }
        _ => Task::none(),
    }
}

fn show_collection_location(state: &mut AppState, id: &str) {
    state.sidebar.context_menu = None;
    state.chrome.open_menu = None;
    let Some(collection) = state.collections.iter().find(|c| c.id == id) else {
        return;
    };
    let (path, kind) = if let Some(root) = state.folder_collections.get(id) {
        let kind = if root.starts_with(&state.workspace_dir) {
            CollectionLocationKind::InsideWorkspace
        } else {
            CollectionLocationKind::ExternalFolder
        };
        (root.clone(), kind)
    } else {
        // Every collection is a folder; one not registered yet sits
        // under the workspace's `collections/` by slug.
        let candidate = state
            .workspace_dir
            .join("collections")
            .join(nyawit_formats::import::bruno::slug(&collection.name));
        let path = if candidate.exists() {
            candidate
        } else {
            state.workspace_dir.clone()
        };
        (path, CollectionLocationKind::InsideWorkspace)
    };
    state.sidebar.collection_location = Some(CollectionLocation {
        name: collection.name.clone(),
        path,
        kind,
    });
}

fn copy_collection_location(state: &mut AppState) -> Task<Message> {
    let Some(loc) = &state.sidebar.collection_location else {
        return Task::none();
    };
    let path = loc.path.to_string_lossy().into_owned();
    state.status_message = Some(crate::i18n::t!("dialog.location_copied").to_string());
    iced::clipboard::write(path)
}

fn open_collection_location_folder(state: &mut AppState) -> Task<Message> {
    let Some(loc) = &state.sidebar.collection_location else {
        return Task::none();
    };
    if !loc.path.exists() {
        state.status_message = Some(format!("Folder does not exist: {}", loc.path.display()));
        return Task::none();
    }
    let path = loc.path.to_string_lossy().into_owned();
    Task::done(Message::App(AppMsg::OpenUrl(path)))
}

fn handle_gesture(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    match msg {
        SidebarMsg::ItemPressed(id) => {
            state.sidebar.context_menu = None;
            let mut drag = TreeDrag::pressed(id);
            // Postman's Ctrl+Shift+click opens in a new tab.
            drag.open_in_new_tab =
                state.keyboard_modifiers.command() && state.keyboard_modifiers.shift();
            state.sidebar.drag = Some(drag);
        }
        SidebarMsg::ItemDragStarted(id) => {
            if let Some(drag) = state.sidebar.drag.as_mut().filter(|d| d.item == id) {
                drag.active = true;
                state.sidebar.last_click = None;
            }
        }
        SidebarMsg::ItemDragHover { id, position } => {
            let Some(drag) = state.sidebar.drag.as_ref().filter(|d| d.active) else {
                return Task::none();
            };
            let allowed = workspace::plan_drop(
                &state.collections,
                &state.groups,
                &state.requests,
                &drag.item,
                &id,
                position,
            )
            .is_some();
            if let Some(drag) = state.sidebar.drag.as_mut() {
                drag.target = allowed.then_some(DropTarget { id, position });
            }
        }
        SidebarMsg::ItemDragLeave(id) => {
            if let Some(drag) = state.sidebar.drag.as_mut()
                && drag.target.as_ref().is_some_and(|t| t.id == id)
            {
                drag.target = None;
            }
        }
        SidebarMsg::ItemDragStray { pressed }
            if state.sidebar.drag.as_ref().is_some_and(|d| d.active) =>
        {
            if pressed {
                state.sidebar.drag = None;
            } else {
                return finish_gesture(state);
            }
        }
        SidebarMsg::ItemDragEnd => return finish_gesture(state),
        SidebarMsg::ItemDragCancel => state.sidebar.drag = None,
        _ => {}
    }
    Task::none()
}

/// The pressed row saw the release: a click, or a drop when it was dragged.
/// When both the row and the global backstop report one release, the second
/// finds no gesture and does nothing.
fn finish_gesture(state: &mut AppState) -> Task<Message> {
    let Some(drag) = state.sidebar.drag.take() else {
        return Task::none();
    };
    if !drag.active {
        return click(state, drag.item, drag.open_in_new_tab);
    }
    if let Some(target) = drag.target {
        drop_item(state, &drag.item, &target);
    }
    Task::none()
}

/// Opens a request, or toggles a collection or folder.
///
/// Bruno's rule for a request click: already open → focus that tab,
/// not open → add a tab and focus it. Postman's additions: a
/// double-click, Ctrl+Shift+click, or the "always open in new tab"
/// setting opens a second tab instead of focusing. A click is never
/// a rename and never a no-op for a request row.
fn click(state: &mut AppState, id: String, open_in_new_tab: bool) -> Task<Message> {
    // A saved example nested under its request opens read-only in
    // its own tab, as in Bruno; it is not a tree node and never drags.
    if let Some(rest) = id.strip_prefix("example:")
        && let Some((request_id, index)) = rest.rsplit_once(':')
        && let Ok(index) = index.parse::<usize>()
    {
        // Examples live in the request file: a stub only knows their
        // names, so the request loads fully before one opens.
        crate::app::lazy::load_request(state, request_id);
        if let Some(request) = find_request(&state.requests, request_id)
            && index < request.examples.len()
        {
            state.tabs.open_example(request, index);
            return Task::none();
        }
    }
    if id.starts_with("file:") {
        return super::collection_menu::handle(state, SidebarMsg::FileOpened(id));
    }
    let kind = workspace::node_kind(&state.collections, &state.groups, &state.requests, &id);
    match kind {
        Some(NodeKind::Collection | NodeKind::Group) => {
            state.sidebar.last_click = None;
            return toggle_expanded(state, &id);
        }
        Some(NodeKind::Request) => {
            // Clicking a request reads its full file.
            crate::app::lazy::load_request(state, &id);
            let Some(request) = find_request(&state.requests, &id) else {
                return Task::none();
            };
            let double = state
                .sidebar
                .last_click
                .as_ref()
                .is_some_and(|(prev, at)| *prev == id && at.elapsed() < DOUBLE_CLICK);
            state.sidebar.last_click = (!double).then(|| (id.clone(), Instant::now()));
            if open_in_new_tab || double || state.always_open_new_tab {
                state.tabs.open_request_in_new_tab(request);
            } else {
                state.tabs.open_request(request);
            }
        }
        None => {}
    }
    Task::none()
}

fn toggle_expanded(state: &mut AppState, id: &str) -> Task<Message> {
    super::collection_menu::refresh_collection_files(state);
    if state.sidebar.expanded.remove(id) {
        // Closing while its level is still reading is fine: the read
        // lands loaded but collapsed.
        return Task::none();
    }
    // Opening a folder loads its contents, one level, VS Code style —
    // off the UI thread, so the click itself never waits on the disk
    // and a slow folder shows its row spinner instead of a frozen
    // window. The row expands at once either way.
    let loading = crate::app::lazy::begin_load_group_level(state, id);
    state.sidebar.expanded.insert(id.to_owned());
    loading.unwrap_or_else(Task::none)
}

/// Takes the requests alone, not the whole state, so a request can open a
/// tab without being cloned out first: bodies can run to megabytes.
fn find_request<'a>(
    requests: &'a HashMap<String, Vec<SavedRequest>>,
    id: &str,
) -> Option<&'a SavedRequest> {
    requests.values().flatten().find(|r| r.id == id)
}

fn open_request(state: &mut AppState, id: &str, in_new_tab: bool) {
    // From the palette the request may live in a folder never opened:
    // load its chain, then the request itself.
    let collection_id = state
        .lazy
        .index
        .iter()
        .find(|e| e.request_id == id)
        .map(|e| e.collection_id.clone())
        .or_else(|| {
            state
                .requests
                .values()
                .flatten()
                .find(|r| r.id == id)
                .map(|r| r.collection_id.clone())
        });
    if let Some(collection_id) = collection_id {
        crate::app::lazy::ensure_request(state, &collection_id, id);
    }
    let Some(request) = find_request(&state.requests, id) else {
        return;
    };
    if in_new_tab {
        state.tabs.open_request_in_new_tab(request);
    } else {
        state.tabs.open_request(request);
    }
    let (collection_id, group_id) = (request.collection_id.clone(), request.group_id.clone());
    expand_to_request(state, &collection_id, group_id.as_deref());
}

pub(in crate::app::update) const NEW_COLLECTION: &str = "New Collection";
pub(super) const NEW_FOLDER: &str = "New Folder";

/// Adds a collection and returns its id. A collection is a folder:
/// the folder under `collections/` (listed in the workspace manifest)
/// is created here, up front, or the collection would vanish on the
/// next switch or restart.
pub(in crate::app::update) fn new_collection(state: &mut AppState, name: &str) -> String {
    let collection = Collection {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.to_owned(),
        created_at: chrono::Utc::now().timestamp_millis(),
        source: None,
        variables: std::collections::BTreeMap::new(),
        variable_descriptions: std::collections::BTreeMap::new(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    };
    if state
        .store
        .as_ref()
        .is_some_and(crate::app::store::Store::writable)
        && crate::app::boot::ensure_bruno_workspace(
            &state.workspace_dir.clone(),
            &state.workspaces.active().name.clone(),
        )
        .is_ok()
    {
        let imported = crate::domain::group::ImportedCollection {
            collection: collection.clone(),
            requests: Vec::new(),
            groups: Vec::new(),
        };
        match crate::app::boot::materialize_folder_collection(state, &imported) {
            Ok(read_back) => {
                let collection = read_back.collection;
                let id = collection.id.clone();
                state.collections.push(collection);
                state.requests.entry(id.clone()).or_default();
                return id;
            }
            Err(e) => {
                state.status_message = Some(format!(
                    "Couldn't create the collection folder ({e}); the collection won't be saved."
                ));
            }
        }
    }
    state.write(vec![Change::PutCollection(collection.clone())]);
    let id = collection.id.clone();
    state.collections.push(collection);
    id
}

fn new_request(state: &mut AppState, parent_id: &str, parent_is_collection: bool) {
    if !parent_is_collection {
        crate::app::lazy::load_group_level(state, parent_id);
    }
    let collection_id = if parent_is_collection {
        Some(parent_id.to_owned())
    } else {
        workspace::root_collection_of(&state.groups, parent_id)
    };
    let Some(collection_id) = collection_id else {
        return;
    };
    let siblings = state
        .requests
        .get(&collection_id)
        .map_or(&[][..], Vec::as_slice);
    let order = workspace::next_request_order(siblings, parent_id, parent_is_collection);
    let group_id = (!parent_is_collection).then(|| parent_id.to_owned());
    let mut request = SavedRequest::new_in_group(
        collection_id.clone(),
        group_id.clone(),
        "New Request".to_owned(),
        order,
    );
    // Collection/folder Presets: a new request starts from them.
    {
        let defaults = state.defaults_for(Some(&collection_id), group_id.as_deref());
        if let Ok(method) = defaults
            .preset_method
            .parse::<nyawit_core::domain::request::HttpMethod>()
        {
            request.method = method;
        }
        if !defaults.preset_url.is_empty() {
            defaults.preset_url.clone_into(&mut request.url);
        }
        request.body_type = match defaults.preset_body_type.to_ascii_lowercase().as_str() {
            "none" => nyawit_core::domain::request::BodyType::None,
            "form-data" | "form" | "formdata" => nyawit_core::domain::request::BodyType::FormData,
            "x-www-form-urlencoded" | "urlencoded" | "form-urlencoded" => {
                nyawit_core::domain::request::BodyType::UrlEncoded
            }
            "raw" | "json" => nyawit_core::domain::request::BodyType::Raw(
                nyawit_core::domain::request::RawBodyType::Json,
            ),
            "xml" => nyawit_core::domain::request::BodyType::Raw(
                nyawit_core::domain::request::RawBodyType::Xml,
            ),
            "text" => nyawit_core::domain::request::BodyType::Raw(
                nyawit_core::domain::request::RawBodyType::Text,
            ),
            "html" => nyawit_core::domain::request::BodyType::Raw(
                nyawit_core::domain::request::RawBodyType::Html,
            ),
            "javascript" => nyawit_core::domain::request::BodyType::Raw(
                nyawit_core::domain::request::RawBodyType::JavaScript,
            ),
            "binary" | "file" => nyawit_core::domain::request::BodyType::Binary,
            "graphql" => nyawit_core::domain::request::BodyType::GraphQL,
            _ => request.body_type,
        };
    }
    // Identity is the file's place: mint the id the folder reads back.
    if let Some(id) = crate::app::boot::folder_request_id(
        state,
        &collection_id,
        group_id.as_deref(),
        &request.name,
        order,
        None,
    ) {
        request.id = id;
    }
    state.write(vec![Change::PutRequest(Box::new(request.clone()))]);
    expand_to_request(state, &request.collection_id, request.group_id.as_deref());
    state.tabs.open_request(&request);
    state
        .requests
        .entry(collection_id.clone())
        .or_default()
        .push(request);
    persist_created(state, &collection_id);
}

pub(super) fn new_group(
    state: &mut AppState,
    parent_id: &str,
    parent_is_collection: bool,
    name: &str,
) {
    if !parent_is_collection {
        crate::app::lazy::load_group_level(state, parent_id);
    }
    let order = workspace::next_group_order(&state.groups, parent_id, parent_is_collection);
    let mut group = Group::new(
        parent_id.to_owned(),
        parent_is_collection,
        name.to_owned(),
        order,
    );
    let collection_id = if parent_is_collection {
        Some(parent_id.to_owned())
    } else {
        workspace::root_collection_of(&state.groups, parent_id)
    };
    if let Some(collection_id) = &collection_id
        && let Some(root) = state.folder_collections.get(collection_id).cloned()
    {
        let mut chain =
            crate::app::boot::group_chain(state, (!parent_is_collection).then_some(parent_id));
        chain.push(name.to_owned());
        let occurrence = state
            .groups
            .iter()
            .filter(|g| {
                g.name == name
                    && g.parent_id == parent_id
                    && g.parent_is_collection == parent_is_collection
                    && g.sort_order < order
            })
            .count();
        group.id = nyawit_store::collection_folder::group_id(&root, &chain, occurrence);
    }
    state.write(vec![Change::AddGroup(group.clone())]);
    state.groups.push(group);
    expand_to(state, parent_id, parent_is_collection);
    if let Some(collection_id) = collection_id {
        persist_created(state, &collection_id);
    }
}

/// Duplicates a request next to the original and opens the copy straight
/// into its rename field: a copy only earns its keep once it has its own name.
fn clone_request(state: &mut AppState, id: &str, collection_id: &str) -> Task<Message> {
    crate::app::lazy::load_request(state, id);
    let Some(siblings) = state.requests.get(collection_id) else {
        return Task::none();
    };
    let Some(original) = siblings.iter().find(|r| r.id == id) else {
        return Task::none();
    };
    let names: Vec<&str> = siblings.iter().map(|r| r.name.as_str()).collect();
    let mut copy =
        original.duplicate_in(collection_id.to_owned(), clone_name(&original.name, &names));
    if let Some(id) = crate::app::boot::folder_request_id(
        state,
        collection_id,
        copy.group_id.as_deref(),
        &copy.name,
        copy.sort_order,
        None,
    ) {
        copy.id = id;
    }
    state.write(vec![Change::PutRequest(Box::new(copy.clone()))]);
    state.tabs.open_request(&copy);
    expand_to_request(state, &copy.collection_id, copy.group_id.as_deref());
    let target = RenameTarget::Request {
        id: copy.id.clone(),
        collection_id: copy.collection_id.clone(),
    };
    state
        .requests
        .entry(collection_id.to_owned())
        .or_default()
        .push(copy);
    persist_created(state, collection_id);
    start_rename(state, target)
}

/// `<name> copy`, then `<name> copy 2`, `<name> copy 3`… until unique in the
/// collection, ignoring case: names that differ only in case read the same.
fn clone_name(name: &str, existing: &[&str]) -> String {
    let taken = |candidate: &str| existing.iter().any(|n| n.eq_ignore_ascii_case(candidate));
    let base = format!("{name} copy");
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|candidate| !taken(candidate))
        .expect("an unbounded range always yields a free name")
}

fn start_rename(state: &mut AppState, target: RenameTarget) -> Task<Message> {
    // Renaming rewrites files: a stub or an unopened folder loads first,
    // or the rename would write metadata over real contents.
    match &target {
        RenameTarget::Request { id, .. } => {
            crate::app::lazy::load_request(state, id);
        }
        RenameTarget::Group { id } => crate::app::lazy::ensure_subtree(state, id),
        RenameTarget::Collection { id } => crate::app::lazy::ensure_collection(state, id),
        RenameTarget::Environment { .. } | RenameTarget::File { .. } => {}
    }
    let original = match &target {
        RenameTarget::Collection { id } => state
            .collections
            .iter()
            .find(|c| &c.id == id)
            .map(|c| c.name.clone()),
        RenameTarget::Group { id } => state
            .groups
            .iter()
            .find(|g| &g.id == id)
            .map(|g| g.label().to_owned()),
        RenameTarget::Request { id, .. } => {
            find_request(&state.requests, id).map(|r| r.name.clone())
        }
        RenameTarget::Environment { id } => state
            .environments
            .iter()
            .find(|e| &e.id == id)
            .map(|e| e.name.clone()),
        RenameTarget::File { id } => state
            .sidebar
            .collection_files
            .iter()
            .find(|f| &f.id == id)
            .map(|f| f.name.clone()),
    };
    let Some(original) = original else {
        return Task::none();
    };
    state.sidebar.context_menu = None;
    finish_rename(state);
    state.sidebar.renaming = Some(Rename { target, original });
    iced::widget::operation::focus(rename_input_id())
}

/// Why `name` cannot be an item's name at all, whatever it renames:
/// empty, a path (`a/b`, `../../x` — a group name is a directory),
/// or hidden (`.hidden` folders and files are skipped by every
/// scan, so the item would vanish on reload).
pub(in crate::app) fn invalid_item_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some("Name cannot be empty".to_owned());
    }
    if trimmed.contains(['/', '\\']) {
        return Some(format!("'{trimmed}' cannot contain path separators"));
    }
    if trimmed.starts_with('.') {
        return Some(format!(
            "'{trimmed}' starts with a dot, which would hide it from the collection"
        ));
    }
    None
}

/// Why renaming `target` to `name` is refused, if it is: the
/// general name rules plus the reserved root folders and a
/// duplicate sibling name (same place, same name — the files and
/// the derived ids would collide).
fn invalid_rename_reason(state: &AppState, target: &RenameTarget, name: &str) -> Option<String> {
    if let Some(why) = invalid_item_name(name) {
        return Some(why);
    }
    let trimmed = name.trim();
    let duplicate = |what: &str| Some(format!("A {what} named '{trimmed}' already exists here"));
    match target {
        RenameTarget::Collection { id } => state
            .collections
            .iter()
            .any(|c| &c.id != id && c.name.trim().eq_ignore_ascii_case(trimmed))
            .then(|| duplicate("collection"))
            .flatten(),
        RenameTarget::Group { id } => {
            let group = state.groups.iter().find(|g| &g.id == id)?;
            if group.parent_is_collection
                && (trimmed.eq_ignore_ascii_case("environments")
                    || trimmed.eq_ignore_ascii_case("node_modules"))
            {
                return Some(format!("'{trimmed}' is reserved at the collection root"));
            }
            state
                .groups
                .iter()
                .any(|g| {
                    &g.id != id
                        && g.parent_id == group.parent_id
                        && g.parent_is_collection == group.parent_is_collection
                        && (g.name.trim().eq_ignore_ascii_case(trimmed)
                            || g.label().trim().eq_ignore_ascii_case(trimmed))
                })
                .then(|| duplicate("folder"))
                .flatten()
        }
        RenameTarget::Request { id, collection_id } => {
            let request = state
                .requests
                .get(collection_id)
                .and_then(|bucket| bucket.iter().find(|r| &r.id == id))?;
            state
                .requests
                .get(collection_id)
                .is_some_and(|bucket| {
                    bucket.iter().any(|r| {
                        &r.id != id
                            && r.group_id == request.group_id
                            && r.name.trim().eq_ignore_ascii_case(trimmed)
                    })
                })
                .then(|| duplicate("request"))
                .flatten()
        }
        RenameTarget::Environment { id } => state
            .environments
            .iter()
            .any(|e| &e.id != id && e.name.trim().eq_ignore_ascii_case(trimmed))
            .then(|| duplicate("environment"))
            .flatten(),
        RenameTarget::File { id } => {
            let file = state
                .sidebar
                .collection_files
                .iter()
                .find(|f| &f.id == id)?;
            state
                .sidebar
                .collection_files
                .iter()
                .any(|f| {
                    &f.id != id
                        && f.collection_id == file.collection_id
                        && f.parent_id == file.parent_id
                        && f.name.trim().eq_ignore_ascii_case(trimmed)
                })
                .then(|| duplicate("file"))
                .flatten()
        }
    }
}

/// Stores the name the rename ended on. Keystrokes only change it in
/// memory, so a request's row is written once, not once per letter.
pub(in crate::app) fn finish_rename(state: &mut AppState) {
    let Some(Rename { target, original }) = state.sidebar.renaming.take() else {
        return;
    };
    // A name the folder cannot hold (empty, a path, a hidden or
    // reserved folder, a sibling's name) is refused and the row
    // goes back to its old name: identity is the file's place, so
    // accepting it would move, hide or merge files on the next save.
    if let Some(name) = current_name(state, &target).map(str::to_owned)
        && name != original
    {
        if let Some(why) = invalid_rename_reason(state, &target, &name) {
            apply_name(state, &target, original);
            state.status_message = Some(why);
            return;
        }
        if name.trim() != name {
            apply_name(state, &target, name.trim().to_owned());
        }
    }
    let change = match &target {
        RenameTarget::Collection { id } => {
            state
                .collections
                .iter()
                .find(|c| &c.id == id)
                .map(|c| Change::RenameCollection {
                    id: id.clone(),
                    name: c.name.clone(),
                })
        }
        RenameTarget::Group { id } => {
            state
                .groups
                .iter()
                .find(|g| &g.id == id)
                .map(|g| Change::RenameGroup {
                    id: id.clone(),
                    name: g.name.clone(),
                })
        }
        RenameTarget::Environment { id } => state
            .environments
            .iter()
            .find(|e| &e.id == id)
            .map(|e| Change::PutEnvironment(e.clone())),
        RenameTarget::Request { id, .. } => {
            find_request(&state.requests, id).map(|r| Change::RenameRequest {
                id: id.clone(),
                name: r.name.clone(),
            })
        }
        RenameTarget::File { .. } => None,
    };
    let renamed = current_name(state, &target).is_some_and(|name| name != original);
    if let Some(change) = change.filter(|_| renamed) {
        state.write(vec![change]);
    }
    if renamed {
        // Identity is the file's place: a rename moves the file, so the
        // id follows and every reference (tabs, expansion) is remapped,
        // then the folder is written so the file itself moves now.
        let mut map = std::collections::HashMap::new();
        match &target {
            RenameTarget::Request { id, collection_id } => {
                if let Some(request) = state
                    .requests
                    .get(collection_id)
                    .and_then(|bucket| bucket.iter().find(|r| &r.id == id))
                    .cloned()
                    && let Some(new_id) = crate::app::boot::folder_request_id(
                        state,
                        collection_id,
                        request.group_id.as_deref(),
                        &request.name,
                        request.sort_order,
                        Some(id),
                    )
                    && new_id != *id
                {
                    map.insert(id.clone(), new_id);
                }
                crate::app::boot::remap_ids(state, &map);
                let _ = crate::app::boot::write_folder_collection(state, collection_id);
            }
            RenameTarget::Group { id } => {
                if let Some(collection_id) = workspace::root_collection_of(&state.groups, id)
                    && let Some(root) = state.folder_collections.get(&collection_id).cloned()
                {
                    let subtree = subtree_ids(state, id);
                    for group_id in &subtree {
                        if let Some(group) = state.groups.iter().find(|g| &g.id == group_id) {
                            let chain = crate::app::boot::group_chain(state, Some(group_id));
                            let occurrence = state
                                .groups
                                .iter()
                                .filter(|g| {
                                    g.name == group.name
                                        && g.parent_id == group.parent_id
                                        && g.parent_is_collection == group.parent_is_collection
                                        && g.sort_order < group.sort_order
                                        && g.id != *group_id
                                })
                                .count();
                            let new_id = nyawit_store::collection_folder::group_id(
                                &root, &chain, occurrence,
                            );
                            if new_id != *group_id {
                                map.insert(group_id.clone(), new_id);
                            }
                        }
                    }
                    if let Some(bucket) = state.requests.get(&collection_id) {
                        for request in bucket {
                            if request
                                .group_id
                                .as_ref()
                                .is_some_and(|g| subtree.contains(g))
                                && let Some(new_id) = crate::app::boot::folder_request_id(
                                    state,
                                    &collection_id,
                                    request.group_id.as_deref(),
                                    &request.name,
                                    request.sort_order,
                                    Some(&request.id),
                                )
                                && new_id != request.id
                            {
                                map.insert(request.id.clone(), new_id);
                            }
                        }
                    }
                    crate::app::boot::remap_ids(state, &map);
                    let _ = crate::app::boot::write_folder_collection(state, &collection_id);
                }
            }
            RenameTarget::Collection { id } => {
                if let Some(root) = state.folder_collections.get(id).cloned()
                    && let Some(collection) = state.collections.iter().find(|c| &c.id == id)
                {
                    let _ = nyawit_store::bruno_workspace::rename_collection_entry(
                        &state.workspace_dir.clone(),
                        &root,
                        &collection.name.clone(),
                    );
                    let _ = crate::app::boot::write_folder_collection(state, id);
                }
            }
            RenameTarget::File { id } => {
                rename_collection_file(state, id, &original);
            }
            RenameTarget::Environment { id } => {
                if id != "global"
                    && let Some(root) = state.folder_environments.get(id).cloned()
                    && let Some(env) = state.environments.iter().find(|e| &e.id == id)
                {
                    crate::app::boot::rename_env_secrets(state, &root, &original, &env.name);
                    let new_id = nyawit_store::collection_folder::environment_id(&root, &env.name);
                    if new_id != *id {
                        map.insert(id.clone(), new_id);
                    }
                    crate::app::boot::remap_ids(state, &map);
                    crate::app::boot::persist_workspace_folders(state);
                }
            }
        }
    }
}

/// `id` plus every group below it.
fn subtree_ids(state: &AppState, id: &str) -> Vec<String> {
    let mut out = vec![id.to_owned()];
    let mut index = 0;
    while index < out.len() {
        let parent = out[index].clone();
        for group in &state.groups {
            if group.parent_id == parent && !group.parent_is_collection && !out.contains(&group.id)
            {
                out.push(group.id.clone());
            }
        }
        index += 1;
    }
    out
}

fn cancel_rename(state: &mut AppState) {
    state.sidebar.context_menu = None;
    state.chrome.open_menu = None;
    state.chrome.variable_hover = None;
    state.git.branch_popup_open = false;
    state.version_panel_open = false;
    state.notifications_panel_open = false;
    if let Some(Rename { target, original }) = state.sidebar.renaming.take() {
        apply_name(state, &target, original);
    }
}

fn current_name<'a>(state: &'a AppState, target: &RenameTarget) -> Option<&'a str> {
    match target {
        RenameTarget::Collection { id } => state
            .collections
            .iter()
            .find(|c| &c.id == id)
            .map(|c| c.name.as_str()),
        RenameTarget::Group { id } => state
            .groups
            .iter()
            .find(|g| &g.id == id)
            .map(nyawit_core::domain::group::Group::label),
        RenameTarget::Request { id, .. } => {
            find_request(&state.requests, id).map(|r| r.name.as_str())
        }
        RenameTarget::Environment { id } => state
            .environments
            .iter()
            .find(|e| &e.id == id)
            .map(|e| e.name.as_str()),
        RenameTarget::File { id } => state
            .sidebar
            .collection_files
            .iter()
            .find(|f| &f.id == id)
            .map(|f| f.name.as_str()),
    }
}

/// Renames an app / JS file on disk to the name its row ended on: the
/// file moves, and an app's `info.name` follows.
fn rename_collection_file(state: &mut AppState, id: &str, _original: &str) {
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
        super::collection_menu::refresh_collection_files(state);
        return;
    }
    let Some(root) = state.folder_collections.get(&file.collection_id).cloned() else {
        return;
    };
    let source = root.join(&file.relative);
    let dir = source
        .parent()
        .map_or_else(|| root.clone(), std::path::Path::to_path_buf);
    let ext = source
        .extension()
        .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
    let stem = file
        .name
        .strip_suffix(&format!(".{ext}"))
        .unwrap_or(&file.name)
        .trim()
        .to_owned();
    if stem.is_empty() || stem.contains(['/', '\\']) {
        super::collection_menu::refresh_collection_files(state);
        return;
    }
    let target = dir.join(format!("{stem}.{ext}"));
    if target != source && target.exists() {
        state.status_message = Some(format!("{} already exists", target.display()));
        super::collection_menu::refresh_collection_files(state);
        return;
    }
    if target != source
        && let Err(e) = std::fs::rename(&source, &target)
    {
        state.status_message = Some(format!("Couldn't rename {}: {e}", source.display()));
        super::collection_menu::refresh_collection_files(state);
        return;
    }
    if file.kind == nyawit_store::collection_folder::CollectionFileKind::App {
        // The file already moved; only its `info.name` follows, and
        // only when the document parses — rewriting an unparseable
        // app from an empty document would erase its code.
        match std::fs::read_to_string(&target)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                serde_yaml_bw::from_str::<serde_json::Value>(&text).map_err(|e| e.to_string())
            }) {
            Ok(mut doc) if doc.is_object() => {
                doc["info"]["name"] = serde_json::Value::String(stem);
                if let Ok(text) = serde_yaml_bw::to_string(&doc)
                    && let Err(e) = std::fs::write(&target, text)
                {
                    state.status_message = Some(format!(
                        "Renamed the file, but couldn't update its name: {e}"
                    ));
                }
            }
            Ok(_) => {
                state.status_message = Some(
                    "Renamed the file, but its contents aren't a YAML mapping, so its name inside was left alone"
                        .to_owned(),
                );
            }
            Err(e) => {
                state.status_message = Some(format!(
                    "Renamed the file, but couldn't update its name inside: {e}"
                ));
            }
        }
    }
    if let Some(editor) = &mut state.sidebar.file_editor
        && editor.path == source
    {
        editor.path = target;
        editor.name.clone_from(&file.name);
    }
    nyawit_store::collection_folder::refresh_baseline(&root);
    super::collection_menu::refresh_collection_files(state);
}

/// Shows `name` on the row; a renamed request also retitles the tabs it
/// is open in. Nothing is stored until the rename finishes.
fn apply_name(state: &mut AppState, target: &RenameTarget, name: String) {
    match target {
        RenameTarget::Collection { id } => {
            if let Some(collection) = state.collections.iter_mut().find(|c| &c.id == id) {
                collection.name = name;
            }
        }
        RenameTarget::Group { id } => {
            if let Some(group) = state.groups.iter_mut().find(|g| &g.id == id) {
                // A folder whose shown name is its directory name
                // renames the directory, as before. A folder with
                // its own `folder.yml` name edits that name only;
                // the directory — its path identity — stays.
                if group.display_name.is_empty() {
                    group.name = name;
                } else {
                    group.display_name = if name == group.name {
                        String::new()
                    } else {
                        name
                    };
                }
            }
        }
        RenameTarget::Environment { id } => {
            if let Some(environment) = state.environments.iter_mut().find(|e| &e.id == id) {
                environment.name = name;
            }
        }
        RenameTarget::File { id } => {
            if let Some(file) = state
                .sidebar
                .collection_files
                .iter_mut()
                .find(|f| &f.id == id)
            {
                file.name = name;
            }
        }
        RenameTarget::Request { id, collection_id } => {
            for tab in &mut state.tabs.tabs {
                if tab.saved_as.as_ref().is_some_and(|(_, saved)| saved == id) {
                    tab.title.clone_from(&name);
                }
                // An open example of this request keeps its breadcrumb
                // ("Request / Example") in step with the rename.
                if let Some(example) = &mut tab.example
                    && example.request_id == *id
                {
                    example.request_name.clone_from(&name);
                }
            }
            if let Some(request) = state
                .requests
                .get_mut(collection_id)
                .and_then(|reqs| reqs.iter_mut().find(|r| &r.id == id))
            {
                request.name = name;
            }
        }
    }
}

/// Applies a finished drag: moves the row, persists exactly the rows that
/// changed, keeps open tabs linked to moved requests, and reveals the
/// destination.
fn drop_item(state: &mut AppState, dragged: &str, target: &DropTarget) {
    // Moving rewrites files on both sides: load what moves and where
    // it lands before planning against partial state.
    crate::app::lazy::load_request(state, dragged);
    crate::app::lazy::ensure_subtree(state, dragged);
    crate::app::lazy::load_group_level(state, &target.id);
    crate::app::lazy::ensure_subtree(state, &target.id);
    let Some(plan) = workspace::plan_drop(
        &state.collections,
        &state.groups,
        &state.requests,
        dragged,
        &target.id,
        target.position,
    ) else {
        return;
    };
    let outcome = workspace::apply_drop(&mut state.groups, &mut state.requests, dragged, &plan);
    // Identity is the file's place: a row that moved to another folder
    // or collection takes the id its new place derives, and every
    // reference (open tabs included) follows it.
    let mut map: HashMap<String, String> = HashMap::new();
    for request in state.requests.values().flatten() {
        if outcome.requests.contains(&request.id)
            && let Some(new_id) = crate::app::boot::folder_request_id(
                state,
                &request.collection_id,
                request.group_id.as_deref(),
                &request.name,
                request.sort_order,
                Some(&request.id),
            )
            && new_id != request.id
        {
            map.insert(request.id.clone(), new_id);
        }
    }
    crate::app::boot::remap_ids(state, &map);
    // The folder files are the collection: write them, or a reload
    // would undo the move.
    crate::app::boot::persist_workspace_folders(state);
    // A tab is linked by (collection, request): one left pointing at the old
    // collection would save the request back there.
    for (request_id, collection_id) in &outcome.moved_collection {
        for tab in &mut state.tabs.tabs {
            if let Some((collection, id)) = tab.saved_as.as_mut()
                && id == request_id
            {
                collection.clone_from(collection_id);
            }
        }
    }
    expand_to(state, &plan.parent_id, plan.parent_is_collection);
}

/// Expands `parent` and, for a folder, every folder above it.
fn expand_to(state: &mut AppState, parent_id: &str, parent_is_collection: bool) {
    state.sidebar.expanded.insert(parent_id.to_owned());
    if parent_is_collection {
        return;
    }
    let mut current = parent_id.to_owned();
    for _ in 0..=state.groups.len() {
        let Some(group) = state.groups.iter().find(|g| g.id == current) else {
            return;
        };
        state.sidebar.expanded.insert(group.parent_id.clone());
        if group.parent_is_collection {
            return;
        }
        current.clone_from(&group.parent_id);
    }
}

/// Expands the tree down to a request in `group_id`, or at the top of
/// `collection_id` when it has none.
fn expand_to_request(state: &mut AppState, collection_id: &str, group_id: Option<&str>) {
    match group_id {
        Some(group_id) => expand_to(state, group_id, false),
        None => {
            state.sidebar.expanded.insert(collection_id.to_owned());
        }
    }
}

#[cfg(test)]
mod tests;
