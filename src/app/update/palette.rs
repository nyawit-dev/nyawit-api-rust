use std::collections::HashMap;

use iced::Task;
use iced::widget::operation::{self, AbsoluteOffset};

use crate::app::AppState;
use crate::domain::group::Group;
use crate::message::{Message, PaletteMsg, RequestMsg, SidebarMsg, WorkspaceMsg};
use crate::ui::command_palette::search::{self, OwnedCorpus, OwnedRequest, OwnedTab, Target};
use crate::ui::command_palette::{LIST_ID, SEARCH_ID, commands::COMMANDS, list_viewport, row_span};

pub(super) fn handle(state: &mut AppState, msg: PaletteMsg) -> Task<Message> {
    match msg {
        PaletteMsg::Open => {
            state.palette_open = true;
            state.palette_query.clear();
            // The palette is the topmost surface the user just asked
            // for: a menu, context menu, status panel or extension
            // notice left open underneath it kept its overlay (and
            // its Escape/click capture) alive over the palette, so
            // the palette looked dead or never appeared at all.
            // A pending extension *confirmation* is not touched:
            // that is a decision waiting, not a notice.
            state.chrome.open_menu = None;
            state.chrome.variable_hover = None;
            state.sidebar.context_menu = None;
            state.sidebar.extension_notice = None;
            state.version_panel_open = false;
            state.notifications_panel_open = false;
            state.git.branch_popup_open = false;
            state.global_search = None;
            // Build the corpus once, here: per keystroke it is only
            // searched. The palette is modal while open, so nothing it
            // snapshots can change under it.
            state.palette_corpus = Some(corpus(state));
            return Task::batch([refresh(state), operation::focus(SEARCH_ID)]);
        }
        PaletteMsg::Close => {
            state.palette_open = false;
            state.palette_corpus = None;
        }
        PaletteMsg::QueryChanged(query) => {
            state.palette_query = query;
            return refresh(state);
        }
        PaletteMsg::MoveDown => {
            let last = state.palette_results.hits.len().saturating_sub(1);
            state.palette_selected = (state.palette_selected + 1).min(last);
            return keep_in_view(state);
        }
        PaletteMsg::MoveUp => {
            state.palette_selected = state.palette_selected.saturating_sub(1);
            return keep_in_view(state);
        }
        PaletteMsg::Scrolled(y) => state.palette_results.scroll_y = y,
        PaletteMsg::Confirm => return confirm(state, state.palette_selected),
        PaletteMsg::ConfirmAt(index) => return confirm(state, index),
    }
    Task::none()
}

/// Re-runs the search for the current query and scrolls back to the top.
fn refresh(state: &mut AppState) -> Task<Message> {
    if state.palette_corpus.is_none() {
        state.palette_corpus = Some(corpus(state));
    }
    let corpus = state.palette_corpus.as_ref().expect("just built");
    let mut hits = search::search(
        &corpus.as_corpus(chrono::Utc::now().timestamp_millis()),
        &state.palette_query,
    );
    crate::ui::command_palette::fit_rows(&mut hits);
    state.palette_results.hits = hits;
    state.palette_results.scroll_y = 0.0;
    state.palette_selected = 0;
    operation::scroll_to(
        LIST_ID,
        AbsoluteOffset {
            x: None,
            y: Some(0.0),
        },
    )
}

/// What the cached extension commands were built from: the data
/// directory plus, per installed record, its id, name, version,
/// effective enabled state and its manifest's `(len, mtime)` stamp.
/// Any install, update, toggle, safe-mode change or manifest edit
/// changes the key and rebuilds; an unchanged key reuses the cache.
type ExtCommandKey = Vec<(String, String, (u64, u64, u64), bool, Option<(u64, u128)>)>;

/// Extension-contributed palette commands, cached across palette
/// opens. Building them reads and parses every enabled extension's
/// `extension.toml` from disk; doing that synchronously on every
/// open put disk IO in front of the palette's first frame.
#[derive(Default)]
struct ExtCommandCache {
    key: Option<ExtCommandKey>,
    commands: Vec<search::OwnedExtCommand>,
    views: Vec<search::OwnedExtView>,
}

impl ExtCommandCache {
    fn get_or_build(
        &mut self,
        key: ExtCommandKey,
        build: impl FnOnce() -> (Vec<search::OwnedExtCommand>, Vec<search::OwnedExtView>),
    ) -> (Vec<search::OwnedExtCommand>, Vec<search::OwnedExtView>) {
        if self.key.as_ref() != Some(&key) {
            (self.commands, self.views) = build();
            self.key = Some(key);
        }
        (self.commands.clone(), self.views.clone())
    }
}

thread_local! {
    static EXT_COMMANDS: std::cell::RefCell<ExtCommandCache> =
        const { std::cell::RefCell::new(ExtCommandCache { key: None, commands: Vec::new(), views: Vec::new() }) };
}

/// One resolved `[[menus]]` contribution ready for any app menu surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MenuContribution {
    pub extension_id: String,
    pub extension_name: String,
    pub command_id: String,
    pub title: String,
    pub location: String,
    pub priority: i32,
}

/// Evaluate a simple declarative `when` clause against the current app state.
/// Supports conjunctions (`&&` or `,`), negation (`!flag`), and the host flags
/// `workspace_open`, `request_open`, `safe_mode_off`, and `true`/`false`.
pub(crate) fn when_clause_matches(when: Option<&str>, state: &AppState) -> bool {
    let Some(raw) = when.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let workspace_open =
        !state.collections.is_empty() || !state.workspace_dir.as_os_str().is_empty();
    let request_open = !state.tabs.tabs.is_empty();
    let safe_mode_off = !state.extension_ui.installed.safe_mode();
    raw.split(['&', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .all(|clause| {
            let (negated, name) = match clause.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, clause),
            };
            let value = match name {
                "workspace_open" => workspace_open,
                "request_open" => request_open,
                "safe_mode_off" => safe_mode_off,
                "true" => true,
                "false" => false,
                _ => false,
            };
            if negated { !value } else { value }
        })
}

/// Collect, filter (`when`, grant, health, quarantine), and priority-sort all
/// `[[menus]]` contributions targeting `location` (e.g. `"sidebar.extensions"`,
/// `"request.context"`, `"command.palette"`).
pub(crate) fn menu_contributions(state: &AppState, location: &str) -> Vec<MenuContribution> {
    let ext_dir = state.data_dir.join("extensions");
    let mut items = Vec::new();
    for record in state.extension_ui.installed.extensions() {
        if !state.extension_ui.installed.effective_enabled(&record.id)
            || state.extension_ui.corrupt.contains_key(&record.id)
            || nyawit_extensions::is_extension_quarantined(&record.id)
        {
            continue;
        }
        let Ok(manifest) = nyawit_extensions::Manifest::from_path(
            &ext_dir.join(&record.id).join("extension.toml"),
        ) else {
            continue;
        };
        if !record.manifest_within_grant(&manifest) {
            continue;
        }
        for menu in &manifest.menus {
            if !menu.location.eq_ignore_ascii_case(location) {
                continue;
            }
            if !when_clause_matches(menu.when.as_deref(), state) {
                continue;
            }
            let cmd = manifest.commands.iter().find(|c| c.id == menu.command);
            if let Some(cmd) = cmd
                && !when_clause_matches(cmd.when.as_deref(), state)
            {
                continue;
            }
            let title = menu
                .title
                .clone()
                .or_else(|| cmd.map(|c| c.title.clone()))
                .unwrap_or_else(|| menu.command.clone());
            items.push(MenuContribution {
                extension_id: record.id.clone(),
                extension_name: record.name.clone(),
                command_id: menu.command.clone(),
                title,
                location: menu.location.clone(),
                priority: menu.priority.unwrap_or(0),
            });
        }
    }
    items.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.command_id.cmp(&b.command_id))
    });
    items
}

fn ext_commands(state: &AppState) -> (Vec<search::OwnedExtCommand>, Vec<search::OwnedExtView>) {
    let ext_dir = state.data_dir.join("extensions");
    let mut key: ExtCommandKey = vec![(
        ext_dir.to_string_lossy().into_owned(),
        String::new(),
        (0, 0, 0),
        false,
        None,
    )];
    let mut enabled: Vec<&nyawit_extensions::InstalledExtension> = Vec::new();
    for record in state.extension_ui.installed.extensions() {
        let on = state.extension_ui.installed.effective_enabled(&record.id)
            && !state.extension_ui.corrupt.contains_key(&record.id)
            && !nyawit_extensions::is_extension_quarantined(&record.id);
        let stamp = on.then(|| {
            std::fs::metadata(ext_dir.join(&record.id).join("extension.toml"))
                .ok()
                .map(|meta| {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |since| since.as_nanos());
                    (meta.len(), mtime)
                })
        });
        key.push((
            record.id.clone(),
            record.name.clone(),
            (
                record.version.major,
                record.version.minor,
                record.version.patch,
            ),
            on,
            stamp.flatten(),
        ));
        if on {
            enabled.push(record);
        }
    }
    EXT_COMMANDS.with(|cache| {
        cache.borrow_mut().get_or_build(key, || {
            let mut commands = Vec::new();
            let mut views = Vec::new();
            for record in &enabled {
                let id = &record.id;
                let name = &record.name;
                if let Ok(manifest) =
                    nyawit_extensions::Manifest::from_path(&ext_dir.join(id).join("extension.toml"))
                    && record.manifest_within_grant(&manifest)
                {
                    for view in manifest.views {
                        views.push(search::OwnedExtView {
                            extension_id: id.clone(),
                            extension_name: name.clone(),
                            view_id: view.id,
                            title: view.title,
                            location: view.location,
                        });
                    }
                    for cmd in manifest.commands {
                        if when_clause_matches(cmd.when.as_deref(), state) {
                            commands.push(search::OwnedExtCommand {
                                extension_id: id.clone(),
                                extension_name: name.clone(),
                                command_id: cmd.id,
                                title: cmd.title,
                                category: cmd.category,
                            });
                        }
                    }
                }
            }
            (commands, views)
        })
    })
}

fn corpus(state: &AppState) -> OwnedCorpus {
    let folders: HashMap<&str, &Group> = state.groups.iter().map(|g| (g.id.as_str(), g)).collect();
    let collection_name = |id: &str| {
        state
            .collections
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.as_str())
    };
    let path = |collection_id: &str, folder: Option<&str>| {
        let mut parts: Vec<&str> = Vec::new();
        let mut current = folder;
        while let Some(group) = current.and_then(|id| folders.get(id)) {
            if parts.len() > folders.len() {
                break;
            }
            parts.push(&group.name);
            current = (!group.parent_is_collection).then_some(group.parent_id.as_str());
        }
        parts.extend(collection_name(collection_id));
        parts.reverse();
        parts.join(" / ")
    };
    let mut requests: Vec<OwnedRequest> = state
        .collections
        .iter()
        .flat_map(|c| state.requests.get(&c.id).into_iter().flatten())
        .map(|r| OwnedRequest {
            id: r.id.clone(),
            method: r.method.as_str().to_owned(),
            name: r.name.clone(),
            url: r.url.clone(),
            path: path(&r.collection_id, r.group_id.as_deref()),
        })
        .collect();
    // Requests in folders never opened are searchable through the
    // background metadata index, VS Code style.
    let in_memory: std::collections::HashSet<String> =
        requests.iter().map(|r| r.id.clone()).collect();
    for entry in &state.lazy.index {
        if !in_memory.contains(entry.request_id.as_str()) {
            requests.push(OwnedRequest {
                id: entry.request_id.clone(),
                method: entry.method.clone(),
                name: entry.name.clone(),
                url: entry.url.clone(),
                path: entry.path.clone(),
            });
        }
    }
    // Tab paths by request id, indexed once instead of a linear scan
    // of every request per tab.
    let request_paths: HashMap<&str, &str> = requests
        .iter()
        .map(|r| (r.id.as_str(), r.path.as_str()))
        .collect();
    let tabs = state
        .tabs
        .tabs
        .iter()
        .enumerate()
        .filter(|&(index, _)| index != state.tabs.active)
        .map(|(index, tab)| OwnedTab {
            id: tab.id.clone(),
            index,
            method: if tab.is_websocket() {
                "WS".to_owned()
            } else {
                tab.method.as_str().to_owned()
            },
            title: tab.title.clone(),
            url: tab.url.clone(),
            path: tab
                .saved_as
                .as_ref()
                .and_then(|(_, id)| request_paths.get(id.as_str()))
                .map_or_else(String::new, |path| (*path).to_owned()),
        })
        .collect();
    let open = state
        .tabs
        .tabs
        .iter()
        .filter_map(|tab| tab.saved_as.as_ref().map(|(_, id)| id.clone()))
        .collect();
    let (ext_commands, ext_views) = ext_commands(state);
    let active_id = state.workspaces.active_id();
    let workspaces = state
        .workspaces
        .recent()
        .into_iter()
        .map(|w| search::OwnedWorkspace {
            active: w.id == active_id,
            id: w.id.clone(),
            name: w.name.clone(),
        })
        .collect();
    OwnedCorpus {
        tabs,
        open,
        requests,
        history: state.history.clone(),
        ext_commands,
        ext_views,
        workspaces,
    }
}

/// Scrolls the list just enough to show the selected row.
fn keep_in_view(state: &AppState) -> Task<Message> {
    let (top, bottom) = row_span(&state.palette_results.hits, state.palette_selected);
    let y = state.palette_results.scroll_y;
    let viewport = list_viewport();
    let to = if top < y + crate::ui::command_palette::HEADER {
        (top - crate::ui::command_palette::HEADER).max(0.0)
    } else if bottom > y + viewport {
        bottom + crate::ui::command_palette::LIST_PAD - viewport
    } else {
        return Task::none();
    };
    operation::scroll_to(
        LIST_ID,
        AbsoluteOffset {
            x: None,
            y: Some(to),
        },
    )
}

/// Closes the palette and runs the hit at `index`. Guarded on `palette_open`
/// because both `text_input::on_submit` and the global `palette_keys`
/// subscription fire on the same Enter press.
fn confirm(state: &mut AppState, index: usize) -> Task<Message> {
    if !state.palette_open {
        return Task::none();
    }
    let target = state
        .palette_results
        .hits
        .get(index)
        .map(|hit| hit.target.clone());
    state.palette_open = false;
    state.palette_corpus = None;
    match target.and_then(|target| message_for(state, target)) {
        Some(message) => Task::done(message),
        None => Task::none(),
    }
}

/// What confirming `target` does; `None` for a tab closed meanwhile.
fn message_for(state: &AppState, target: Target) -> Option<Message> {
    Some(match target {
        Target::Tab(id) => Message::Request(RequestMsg::SwitchTab(
            state.tabs.tabs.iter().position(|t| t.id == id)?,
        )),
        Target::Request(id) => Message::Sidebar(SidebarMsg::RequestOpened(id)),
        Target::History(id) => Message::Sidebar(SidebarMsg::HistoryEntryOpened(id)),
        Target::Command(index) => (COMMANDS[index].action)(),
        Target::Workspace(id) => Message::Workspace(WorkspaceMsg::Switch(id)),
        Target::ExtensionCommand {
            extension_id,
            command_id,
            title,
        } => Message::Sidebar(SidebarMsg::ExtensionCommandTriggered {
            extension_id,
            command_id,
            title,
        }),
        Target::ExtensionView {
            extension_id,
            view_id,
            title,
        } => Message::Sidebar(SidebarMsg::ExtensionWorkspaceViewOpen {
            extension_id,
            view_id,
            title,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::collection::{Collection, SavedRequest};

    fn state_with_requests(count: usize) -> (AppState, crate::test_support::TempDir) {
        let dir = crate::test_support::TempDir::new("palette");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.store = None;
        for c in 0..10 {
            let cid = format!("c{c}");
            state.collections.push(Collection {
                id: cid.clone(),
                name: format!("Collection {c}"),
                created_at: 0,
                source: None,
                variables: std::collections::BTreeMap::new(),
                variable_descriptions: std::collections::BTreeMap::new(),
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                defaults: Default::default(),
            });
            for r in 0..count / 10 {
                let mut request = SavedRequest::new_in(cid.clone(), format!("Request {r} of {c}"));
                request.url = format!("https://api.example.com/v1/{c}/{r}");
                state.requests.entry(cid.clone()).or_default().push(request);
            }
        }
        (state, dir)
    }

    fn send(state: &mut AppState, msg: PaletteMsg) {
        let _ = crate::app::update::update(state, Message::Palette(msg));
    }

    #[test]
    fn typing_ranks_in_update_and_confirm_opens_the_hit() {
        let (mut state, _dir) = state_with_requests(20);
        send(&mut state, PaletteMsg::Open);
        assert!(!state.palette_results.hits.is_empty());
        send(
            &mut state,
            PaletteMsg::QueryChanged("request 1 of 3".into()),
        );
        let first = state.palette_results.hits[0].clone();
        assert_eq!(first.label, "Request 1 of 3");
        assert_eq!(first.sub, "Collection 3");
        send(&mut state, PaletteMsg::Confirm);
        assert!(!state.palette_open);
        let open = message_for(&state, first.target).unwrap();
        let _ = crate::app::update::update(&mut state, open);
        assert_eq!(state.tabs.active_tab().title, "Request 1 of 3");
    }

    #[test]
    fn a_tab_hit_finds_its_tab_after_others_close() {
        let (mut state, _dir) = state_with_requests(0);
        for title in ["one", "two", "three"] {
            let _ = crate::app::update::update(&mut state, Message::Request(RequestMsg::NewTab));
            title.clone_into(&mut state.tabs.active_tab_mut().title);
        }
        send(&mut state, PaletteMsg::Open);
        send(&mut state, PaletteMsg::QueryChanged("two".into()));
        let hit = state
            .palette_results
            .hits
            .iter()
            .find(|h| h.label == "two")
            .expect("the tab is listed")
            .clone();
        state.tabs.tabs.retain(|t| t.title != "one");
        state.tabs.active = state.tabs.tabs.len() - 1;
        let switch = message_for(&state, hit.target.clone()).unwrap();
        let _ = crate::app::update::update(&mut state, switch);
        assert_eq!(state.tabs.active_tab().title, "two");

        state.tabs.tabs.retain(|t| t.title != "two");
        state.tabs.active = 0;
        assert!(
            message_for(&state, hit.target).is_none(),
            "a closed tab switches nowhere"
        );
    }

    #[test]
    fn opening_the_palette_clears_transient_overlays_under_it() {
        let (mut state, _dir) = state_with_requests(0);
        state.chrome.open_menu = Some(crate::message::MenuId::Environment);
        state.sidebar.context_menu = Some("c0".into());
        state.sidebar.extension_notice = Some("done".into());
        state.notifications_panel_open = true;
        send(&mut state, PaletteMsg::Open);
        assert!(state.palette_open);
        assert!(state.chrome.open_menu.is_none());
        assert!(state.sidebar.context_menu.is_none());
        assert!(state.sidebar.extension_notice.is_none());
        assert!(!state.notifications_panel_open);
    }

    #[test]
    fn a_second_confirm_in_the_same_frame_does_nothing() {
        let (mut state, _dir) = state_with_requests(0);
        send(&mut state, PaletteMsg::Open);
        // Confirm the first suggested hit directly: searching by a
        // command's label races the global UI language other tests
        // flip in parallel, which renames every command.
        assert!(!state.palette_results.hits.is_empty());
        let first = confirm(&mut state, 0);
        let second = confirm(&mut state, 0);
        assert_eq!(first.units(), 1, "first Enter runs the command");
        assert_eq!(
            second.units(),
            0,
            "duplicate Enter in the same frame is ignored"
        );
    }

    #[test]
    fn extension_commands_are_rebuilt_only_when_the_key_changes() {
        let builds = std::cell::Cell::new(0);
        let mut cache = ExtCommandCache::default();
        let key = |enabled: bool| {
            vec![(
                "dev.demo.ext".to_owned(),
                "Demo".to_owned(),
                (1, 0, 0),
                enabled,
                Some((42, 7)),
            )]
        };
        let build = |builds: &std::cell::Cell<i32>| {
            builds.set(builds.get() + 1);
            (
                vec![search::OwnedExtCommand {
                    extension_id: "dev.demo.ext".into(),
                    extension_name: "Demo".into(),
                    command_id: "demo.sync".into(),
                    title: "Sync".into(),
                    category: None,
                }],
                Vec::new(),
            )
        };
        let first = cache.get_or_build(key(true), || build(&builds));
        let second = cache.get_or_build(key(true), || build(&builds));
        assert_eq!(builds.get(), 1, "same key: no disk re-read");
        assert_eq!(first.0.len(), second.0.len());
        let _ = cache.get_or_build(key(false), || build(&builds));
        assert_eq!(builds.get(), 2, "toggling the extension rebuilds");
    }

    #[test]
    fn when_clause_matches_host_flags_and_negation() {
        let (mut state, _dir) = state_with_requests(1);
        state.extension_ui.installed.exit_safe_mode();
        assert!(when_clause_matches(None, &state));
        assert!(when_clause_matches(Some(""), &state));
        assert!(when_clause_matches(Some("workspace_open"), &state));
        assert!(when_clause_matches(
            Some("request_open && safe_mode_off"),
            &state
        ));
        assert!(!when_clause_matches(Some("!workspace_open"), &state));
        assert!(!when_clause_matches(Some("unknown_flag"), &state));

        state.extension_ui.installed.enter_safe_mode();
        assert!(!when_clause_matches(Some("safe_mode_off"), &state));
        assert!(when_clause_matches(Some("!safe_mode_off"), &state));
    }

    #[test]
    fn menu_contributions_filters_by_when_grant_and_sorts_by_priority() {
        let (mut state, _dir) = state_with_requests(1);
        let id = "dev.test.menus";
        let ext_dir = state.data_dir.join("extensions").join(id);
        std::fs::create_dir_all(&ext_dir).expect("ext dir");
        let manifest_toml = r#"
id = "dev.test.menus"
name = "Menu Demo"
version = "1.0.0"
api-version = "0.4.0"
kind = "ui"
description = "Menu test"
author = "Test"
license = "MIT"
permissions = ["ui.panel"]
entry = "ui.wasm"

[[commands]]
id = "cmd.low"
title = "Low"

[[commands]]
id = "cmd.high"
title = "High"
when = "safe_mode_off"

[[menus]]
command = "cmd.low"
location = "request.context"
priority = 1

[[menus]]
command = "cmd.high"
location = "request.context"
title = "High Menu"
priority = 10

[[menus]]
command = "cmd.low"
location = "sidebar.extensions"
"#;
        std::fs::write(ext_dir.join("extension.toml"), manifest_toml).expect("manifest");
        state
            .extension_ui
            .installed
            .register(nyawit_extensions::InstalledExtension {
                id: id.to_owned(),
                name: "Menu Demo".to_owned(),
                kind: nyawit_extensions::ExtensionKind::Ui,
                version: nyawit_extensions::Version::new(1, 0, 0),
                source: nyawit_extensions::InstallSource::Local,
                enabled: true,
                granted_permissions: vec![nyawit_extensions::Permission::UiPanel],
                granted_capabilities: Vec::new(),
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            })
            .expect("register");

        let items = menu_contributions(&state, "request.context");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].command_id, "cmd.high");
        assert_eq!(items[0].title, "High Menu");
        assert_eq!(items[1].command_id, "cmd.low");

        state.extension_ui.installed.enter_safe_mode();
        assert!(menu_contributions(&state, "request.context").is_empty());
    }

    /// `cargo test --release bench_palette -- --ignored --nocapture`
    #[test]
    #[ignore = "bench: palette view and search"]
    fn bench_palette() {
        let (mut state, _dir) = state_with_requests(500);
        state.palette_open = true;
        for (label, query) in [("empty query", ""), ("query", "request 4")] {
            state.palette_query = query.into();
            let _ = refresh(&mut state);
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                std::hint::black_box(crate::ui::command_palette::view(&state));
            }
            eprintln!(
                "BENCH palette view, {label}: {:?} per build",
                start.elapsed() / 1000
            );
            let cached = corpus(&state);
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                std::hint::black_box(search::search(&cached.as_corpus(0), query));
            }
            eprintln!(
                "BENCH palette search on keystroke, {label}: {:?}",
                start.elapsed() / 1000
            );
        }
    }
}
