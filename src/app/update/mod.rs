use iced::Task;

use crate::message::{LayoutMsg, Message};

use super::AppState;

mod app_msg;
mod git;
pub(crate) mod global_search;
mod graphql_sub;
mod grpc;
mod import;
pub(crate) mod palette;
pub(crate) mod productivity;
pub(crate) mod request;
mod response;
pub(crate) mod runner;
mod save_dialog;
pub(crate) mod scenario;
pub(crate) mod settings;
mod sidebar;
mod sse;
pub(crate) mod tools;
#[cfg(feature = "self-update")]
mod updater;
mod variables;
mod window;
mod workspaces;

pub(crate) use git::branch_task as git_branch_task;
pub(crate) use git::default_identity_task as git_default_identity_task;
pub(in crate::app) use sidebar::apply_collection_files_for_level;
pub(in crate::app) use sidebar::ensure_editor_open;
pub(crate) use sidebar::extensions_auto_update_task;
pub(crate) use sidebar::extensions_cleanup_task;
pub(crate) use sidebar::extensions_defaults_task;
pub(in crate::app) use sidebar::finish_rename;
pub(crate) use sidebar::reconcile;
pub(crate) use window::decorations_toggle as window_decorations_toggle;
pub(in crate::app) use workspaces::bru_folders_in_workspace;
pub(in crate::app) use workspaces::restore_migrated_env_values;
mod ws;

pub(crate) fn update(state: &mut AppState, message: Message) -> Task<Message> {
    // While the workspace loads in the background the placeholder state
    // must not collect edits that the loaded state would then overwrite:
    // only the load finishing, the spinner, window chrome and closing
    // get through.
    if state.boot_loading
        && !matches!(
            message,
            Message::App(
                crate::message::AppMsg::BootLoaded
                    | crate::message::AppMsg::SmokeExit(_)
                    | crate::message::AppMsg::BruScanFinished(_)
                    | crate::message::AppMsg::SpinnerTick
                    | crate::message::AppMsg::WindowCloseRequested(_)
                    | crate::message::AppMsg::McpServerStarted(_)
                    | crate::message::AppMsg::McpServerStopped
                    | crate::message::AppMsg::McpAgentActivity { .. }
                    | crate::message::AppMsg::McpUiRequest { .. }
                    | crate::message::AppMsg::McpScreenshotReady { .. }
            ) | Message::Window(_)
                | Message::ModifiersChanged(_)
                // The startup `.bru` migration dialog answers while the
                // placeholder is up: the load waits on them.
                | Message::Workspace(
                    crate::message::WorkspaceMsg::BruMigrationAgreed
                    | crate::message::WorkspaceMsg::BruMigrationRefused
                    | crate::message::WorkspaceMsg::BruMigrationProgress { .. }
                    | crate::message::WorkspaceMsg::BruMigrationCancelled
                    | crate::message::WorkspaceMsg::BruMigrationDetailClosed
                    | crate::message::WorkspaceMsg::BruMigrationFinished(_)
                    | crate::message::WorkspaceMsg::BruMigrationDialogClosed
                    | crate::message::WorkspaceMsg::CollectionOpenScanned { .. }
                    | crate::message::WorkspaceMsg::WorkspaceOpenScanned { .. }
                    | crate::message::WorkspaceMsg::WorkspaceFolderPrepared { .. }
                    | crate::message::WorkspaceMsg::SwitchScanned { .. }
                    | crate::message::WorkspaceMsg::SwitchLoaded { .. }
                    | crate::message::WorkspaceMsg::ReloadScanned { .. }
                    | crate::message::WorkspaceMsg::ReloadLoaded { .. },
                )
        )
    {
        return Task::none();
    }
    let message = shift_click_extends_selection(state.keyboard_modifiers, message);
    // A sidebar rename ends (and stores) when the user clicks away —
    // another row, a tab, a menu — the way Bruno's inline rename
    // commits on blur. Without this the row stayed a text input
    // forever after its tab was closed, and clicking it could never
    // open the request again. Escape still cancels (CancelRename),
    // and the rename's own messages never finish it early.
    if state.sidebar.renaming.is_some() && finishes_rename(&message) {
        sidebar::finish_rename(state);
    }
    if navigates_to_request(&message) {
        // The main area was managing variables (Environments panel):
        // going to a request tab returns it to the request view. The
        // sidebar list stays; picking an environment reopens the editor.
        state.sidebar.close_environment_editor();
    }
    if clears_variable_hover(&message) {
        state.chrome.variable_hover = None;
    }
    let dirty = marks_session_dirty(&message);
    if affects_tree(&message) {
        state
            .tree_generation
            .set(state.tree_generation.get().wrapping_add(1));
    }
    let before = (state.tabs.active, state.tabs.tabs.len());
    let modal_before = state.modal_top();
    let task = dispatch(state, message);
    // Focus follows the modal stack: a modal that just opened takes
    // Tab focus into itself; the last modal closing hands focus back
    // to the URL bar instead of leaving it nowhere (keyboard users
    // had to click to get back in). A modal replaced by another
    // keeps focus inside the new top.
    let modal_after = state.modal_top();
    let focus_task = match (modal_before, modal_after) {
        (Some(_), None) => app_msg::focus_url_bar(state),
        // A modal replaced by another: focus the new top's first
        // field. A fresh modal from none keeps its own autofocus
        // (name fields, palette query) — except the surfaces with
        // no field of their own, where Tab would start from nowhere.
        (Some(_), Some(_)) if modal_before != modal_after => {
            crate::ui::widgets::focus_nav::focus_next_in(crate::ui::layout::MODAL_ID)
        }
        (
            None,
            Some(
                crate::app::modal::ModalKind::Settings
                | crate::app::modal::ModalKind::PluginDialog
                | crate::app::modal::ModalKind::ExtensionDialog,
            ),
        ) => crate::ui::widgets::focus_nav::focus_next_in(crate::ui::layout::MODAL_ID),
        _ => Task::none(),
    };
    let task = Task::batch([task, focus_task]);
    // A response landing under an open find bar owes a background
    // scan of the new body; spawn it here so no landing path scans
    // synchronously or forgets.
    let task = Task::batch([task, response::pending_scan_tasks(state)]);
    state
        .tabs
        .enforce_memory_budget(crate::state::tabs::TAB_RESPONSE_BUDGET_BYTES);
    crate::ui::layout::sync_strip_labels(&mut state.tabs);
    let task = if before == (state.tabs.active, state.tabs.tabs.len()) {
        task
    } else {
        Task::batch([task, crate::ui::layout::reveal_active_tab(state)])
    };

    if dirty {
        state.session_dirty = true;
        state.session_autosave_pending = true;
    }
    task
}

/// Whether `message` can change the collections tree rows. Deliberately
/// conservative — everything not plainly transient counts — because a
/// spurious bump only rebuilds the rows once, while a missed one leaves
/// stale rows on screen. The win is the common case: view builds
/// between messages (frames, hovers, scrolls, spinner ticks, typing in
/// editors) reuse the cached rows instead of hashing the whole
/// workspace to prove nothing changed.
fn affects_tree(message: &Message) -> bool {
    !matches!(
        message,
        Message::Window(_)
            | Message::ModifiersChanged(_)
            | Message::Palette(_)
            | Message::Layout(_)
            | Message::App(
                crate::message::AppMsg::SpinnerTick
                    | crate::message::AppMsg::SessionAutosaveTick
                    | crate::message::AppMsg::MenuToggled(_)
                    | crate::message::AppMsg::MenuDismissed
                    | crate::message::AppMsg::TabStripScrolled { .. }
                    | crate::message::AppMsg::ToggleVersionPanel
                    | crate::message::AppMsg::ToggleNotificationsPanel
                    | crate::message::AppMsg::CloseStatusPanels
                    | crate::message::AppMsg::RefreshNotifications
                    | crate::message::AppMsg::NotificationsLoaded(_)
                    | crate::message::AppMsg::OpenNotificationUrl(_)
                    | crate::message::AppMsg::DismissStatus(_)
                    | crate::message::AppMsg::FocusNextField
                    | crate::message::AppMsg::FocusPreviousField
                    | crate::message::AppMsg::McpServerStarted(_)
                    | crate::message::AppMsg::McpServerStopped
                    | crate::message::AppMsg::McpScreenshotReady { .. }
            )
            | Message::Response(
                crate::message::ResponseMsg::SearchOpen
                    | crate::message::ResponseMsg::SearchClose
                    | crate::message::ResponseMsg::SearchQueryChanged(_)
                    | crate::message::ResponseMsg::SearchSettled { .. }
                    | crate::message::ResponseMsg::SearchScanned { .. }
                    | crate::message::ResponseMsg::SearchToggleCase
                    | crate::message::ResponseMsg::SearchNext
                    | crate::message::ResponseMsg::SearchPrev
                    | crate::message::ResponseMsg::ViewerEdited(_)
                    | crate::message::ResponseMsg::ViewerPagePrev
                    | crate::message::ResponseMsg::ViewerPageNext
                    | crate::message::ResponseMsg::ConsoleEdited(_)
            )
            | Message::Sidebar(
                crate::message::SidebarMsg::ItemPressed(_)
                    | crate::message::SidebarMsg::ItemDragStarted(_)
                    | crate::message::SidebarMsg::ItemDragHover { .. }
                    | crate::message::SidebarMsg::ItemDragLeave(_)
                    | crate::message::SidebarMsg::TreeScrolled(_)
                    | crate::message::SidebarMsg::HistoryScrolled(_)
                    | crate::message::SidebarMsg::GitScrolled(_)
                    | crate::message::SidebarMsg::ExtListScrolled { .. }
                    // Switching the sidebar panel (or the Extensions
                    // tab/query) does not change tree rows; the
                    // follow-up work it schedules (Git refresh,
                    // catalog fetch) arrives as its own message and
                    // bumps then. Without this, first opening
                    // Extensions/Git/Settings rebuilt and re-measured
                    // every tree row on the same frame.
                    | crate::message::SidebarMsg::PanelSelected(_)
                    | crate::message::SidebarMsg::ExtensionTabChanged(_)
                    | crate::message::SidebarMsg::ExtensionQueryChanged(_)
                    | crate::message::SidebarMsg::ExtensionLocalPathChanged(_)
            )
            // Opening/closing Settings does not change tree rows.
            // Theme and icon-theme changes are separate messages and
            // still bump, so row icons stay fresh.
            | Message::Settings(
                crate::message::SettingsMsg::PageSelected(_)
                    | crate::message::SettingsMsg::Closed
            )
    )
}

/// Whether `message` changes persisted session state, i.e. whether a
/// manual save (or the exit flush, or the session autosave) would write
/// anything new. Transient UI (autosave ticks, spinner frames, read-only
/// viewer navigation, protocol feed traffic) must not mark dirty: saving
/// serializes every tab, so marking a selection scroll dirty would leave
/// a phantom "unsaved" state and feed the autosave a rewrite for no
/// reason. Expanded editors DO dirty on content edits (their write-back
/// mutates the snapshot); navigation/selection/search inside them does
/// not. The protocol configuration the snapshot keeps (the SSE config
/// sub-tab, the gRPC request JSON / schema path / picked service and
/// method) dirties like any other tab field; the WS draft and config
/// sub-tab already do, as `RequestMsg`s.
pub(crate) fn marks_session_dirty(message: &Message) -> bool {
    if let Message::Variable(variable) = message {
        return matches!(variable, crate::message::VariableMsg::Save);
    }
    if let Message::Request(crate::message::RequestMsg::FormValueEdited(_, editor_msg)) = message {
        return editor_msg.edits_content();
    }
    // Protocol messages are feed traffic and connection state, which
    // the snapshot never keeps — except the configuration picks below,
    // which it does. `Discovered` can move the picked service/method
    // (auto-select, or clear them on failure), so it counts too.
    if let Message::Sse(sse) = message {
        return matches!(sse, crate::message::SseMsg::TabSelected(_));
    }
    if let Message::Grpc(grpc) = message {
        return match grpc {
            crate::message::GrpcMsg::ServiceSelected(_)
            | crate::message::GrpcMsg::MethodSelected(_)
            | crate::message::GrpcMsg::SchemaPathChanged(_)
            | crate::message::GrpcMsg::Discovered { .. } => true,
            crate::message::GrpcMsg::RequestEdited(editor_msg) => editor_msg.edits_content(),
            _ => false,
        };
    }
    // The code editors publish a message for every pointer move over them
    // (hover tracking) and for scrolls and focus changes. None of those
    // change content; counting them as edits left the session permanently
    // "unsaved" for as long as the mouse moved over a body editor.
    if let Message::Request(
        crate::message::RequestMsg::BodyEdited(editor_msg)
        | crate::message::RequestMsg::GraphQLVariablesEdited(editor_msg)
        | crate::message::RequestMsg::PreRequestScriptEdited(editor_msg)
        | crate::message::RequestMsg::TestScriptEdited(editor_msg),
    ) = message
        && editor_msg.is_pointer_only()
    {
        return false;
    }
    !matches!(
        message,
        Message::App(
            crate::message::AppMsg::SaveSession
                | crate::message::AppMsg::SessionAutosaveTick
                | crate::message::AppMsg::WindowCloseRequested(_)
                | crate::message::AppMsg::Noop
                | crate::message::AppMsg::SpinnerTick
                | crate::message::AppMsg::BootLoaded
                | crate::message::AppMsg::SmokeExit(_)
                | crate::message::AppMsg::BruScanFinished(_)
                | crate::message::AppMsg::WorkspaceFilesChanged { .. }
                | crate::message::AppMsg::McpServerStarted(_)
                | crate::message::AppMsg::McpServerStopped
                | crate::message::AppMsg::McpAgentActivity { .. }
                | crate::message::AppMsg::McpUiRequest { .. }
                | crate::message::AppMsg::McpScreenshotReady { .. }
                | crate::message::AppMsg::MenuToggled(_)
                | crate::message::AppMsg::MenuDismissed
                | crate::message::AppMsg::TabStripScrolled { .. }
        ) | Message::Window(
            crate::message::WindowMsg::Drag
                | crate::message::WindowMsg::DragResize(_)
                | crate::message::WindowMsg::ToggleMaximize
                | crate::message::WindowMsg::Minimize
                | crate::message::WindowMsg::Close
                | crate::message::WindowMsg::Resized(_)
                | crate::message::WindowMsg::MaximizedChanged(_)
        ) | Message::Response(
            crate::message::ResponseMsg::FailureDetailsToggled
                | crate::message::ResponseMsg::SaveBody
                | crate::message::ResponseMsg::BodySaved(_)
                | crate::message::ResponseMsg::OpenBodyInBrowser
                | crate::message::ResponseMsg::BodyOpened(_)
                | crate::message::ResponseMsg::SearchOpen
                | crate::message::ResponseMsg::SearchClose
                | crate::message::ResponseMsg::SearchQueryChanged(_)
                | crate::message::ResponseMsg::SearchSettled { .. }
                | crate::message::ResponseMsg::SearchScanned { .. }
                | crate::message::ResponseMsg::SearchToggleCase
                | crate::message::ResponseMsg::SearchNext
                | crate::message::ResponseMsg::SearchPrev
                | crate::message::ResponseMsg::ViewerEdited(_)
                | crate::message::ResponseMsg::ExampleRequestBodyEdited(_)
                | crate::message::ResponseMsg::ViewerPagePrev
                | crate::message::ResponseMsg::ViewerPageNext
                | crate::message::ResponseMsg::ConsoleEdited(_)
        ) | Message::Git(crate::message::GitMsg::BranchLoaded { .. })
            | Message::ModifiersChanged(_)
            | Message::Sidebar(
                crate::message::SidebarMsg::ItemPressed(_)
                    | crate::message::SidebarMsg::ItemDragStarted(_)
                    | crate::message::SidebarMsg::ItemDragHover { .. }
                    | crate::message::SidebarMsg::ItemDragLeave(_)
                    | crate::message::SidebarMsg::ItemDragCancel
                    | crate::message::SidebarMsg::ItemDragStray { pressed: true }
                    | crate::message::SidebarMsg::ContextMenuOpened(_)
                    | crate::message::SidebarMsg::ContextMenuClosed
                    | crate::message::SidebarMsg::TreeScrolled(_)
                    | crate::message::SidebarMsg::HistoryScrolled(_)
                    | crate::message::SidebarMsg::GitScrolled(_)
                    | crate::message::SidebarMsg::ExtListScrolled { .. }
            )
            | Message::Request(
                crate::message::RequestMsg::FormValueExpandToggled(_)
                    | crate::message::RequestMsg::FormValuePagePrev(_)
                    | crate::message::RequestMsg::FormValuePageNext(_)
                    | crate::message::RequestMsg::OversizedUrlRejected(_)
                    | crate::message::RequestMsg::OpenImportDialog
                    | crate::message::RequestMsg::CloseImportDialog
                    | crate::message::RequestMsg::ImportFromClipboard
                    | crate::message::RequestMsg::ImportFromFile
            )
            | Message::Import(crate::message::ImportMsg::Url(
                crate::message::UrlMsg::UrlChanged(_)
                    | crate::message::UrlMsg::HeaderNameChanged(_)
                    | crate::message::UrlMsg::HeaderValueChanged(_)
            ))
            | Message::WebSocket(_)
            | Message::Sse(_)
            | Message::GraphQLSub(_)
            | Message::Grpc(_)
            | Message::Workspace(_)
            | Message::Runner(_)
            | Message::Scenario(_)
            | Message::Tools(_)
            | Message::Palette(
                crate::message::PaletteMsg::Open
                    | crate::message::PaletteMsg::Close
                    | crate::message::PaletteMsg::QueryChanged(_)
                    | crate::message::PaletteMsg::MoveDown
                    | crate::message::PaletteMsg::MoveUp
                    | crate::message::PaletteMsg::Scrolled(_)
            )
    )
}

/// Messages that take the user to a request tab: switching, opening or
/// closing one, or focusing the URL bar. `CycleTab` and palette picks
/// land here too, as the `SwitchTab`/`RequestOpened` tasks they return.
fn navigates_to_request(message: &Message) -> bool {
    use crate::message::{AppMsg, RequestMsg, SidebarMsg};
    matches!(
        message,
        Message::Request(
            RequestMsg::SwitchTab(_)
                | RequestMsg::NewTab
                | RequestMsg::NewTabOf(_)
                | RequestMsg::CloseTab(_)
                | RequestMsg::CloseCurrentTab
                | RequestMsg::DuplicateTab(_)
                | RequestMsg::CloseOtherTabs(_)
                | RequestMsg::CloseTabsToRight(_)
                | RequestMsg::CloseTabsToLeft(_)
                | RequestMsg::CloseAllTabs
                | RequestMsg::CloseSavedTabs
                | RequestMsg::ReopenClosedTab
                | RequestMsg::ReopenClosedTabAt(_)
        ) | Message::Sidebar(
            SidebarMsg::RequestOpened(_)
                | SidebarMsg::RequestOpenedInNewTab(_)
                | SidebarMsg::HistoryEntryOpened(_),
        ) | Message::App(AppMsg::FocusUrlBar)
    )
}

/// Messages that commit an open sidebar rename, Bruno-blur style:
/// pressing any tree row, opening a row menu, or navigating tabs.
/// The rename field's own edits and its Enter/Escape are excluded.
fn finishes_rename(message: &Message) -> bool {
    use crate::message::SidebarMsg;
    navigates_to_request(message)
        || matches!(
            message,
            Message::Sidebar(
                SidebarMsg::ItemPressed(_)
                    | SidebarMsg::ContextMenuOpened(_)
                    | SidebarMsg::PanelSelected(_)
            )
        )
}

/// Messages that move the user away from the hovered span (another
/// tab, panel, environment, or a modal opening): the popover's span
/// and resolution would be stale, so it closes instead of floating
/// over the new surface.
fn clears_variable_hover(message: &Message) -> bool {
    use crate::message::{AppMsg, PaletteMsg, RequestMsg, SidebarMsg};
    navigates_to_request(message)
        || matches!(
            message,
            Message::Sidebar(
                SidebarMsg::PanelSelected(_)
                    | SidebarMsg::EnvironmentSelected(_)
                    | SidebarMsg::EnvironmentOpened(_)
                    | SidebarMsg::CollectionVariablesOpened(_)
            ) | Message::Palette(PaletteMsg::Open)
                | Message::App(AppMsg::CycleTab(_))
                | Message::Request(RequestMsg::TabSelected(_))
        )
}

fn dispatch(state: &mut AppState, message: Message) -> Task<Message> {
    match message {
        Message::Sidebar(msg) => sidebar::handle(state, msg),
        Message::Workspace(msg) => workspaces::handle(state, msg),
        Message::Request(msg) => request::handle(state, msg),
        Message::Sse(msg) => sse::handle(state, msg),
        Message::GraphQLSub(msg) => graphql_sub::handle(state, msg),
        Message::Grpc(msg) => grpc::handle(state, msg),
        Message::Response(msg) => response::handle(state, msg),
        Message::WebSocket(msg) => ws::handle(state, msg),
        Message::Palette(msg) => palette::handle(state, msg),
        Message::GlobalSearch(msg) => global_search::handle(state, msg),
        Message::SaveDialog(msg) => save_dialog::handle(state, msg),
        Message::Git(msg) => git::handle(state, msg),
        Message::Import(msg) => import::handle(state, msg),
        Message::Runner(msg) => runner::handle(state, msg),
        Message::Scenario(msg) => scenario::handle(state, msg),
        Message::Productivity(msg) => productivity::handle(state, msg),
        Message::Tools(msg) => tools::handle(state, msg),
        Message::App(msg) => app_msg::handle(state, msg),
        Message::Settings(msg) => settings::handle(state, msg),
        Message::Layout(msg) => handle_layout(state, msg),
        Message::Variable(msg) => variables::handle(state, msg),
        Message::Window(msg) => window::handle(state, msg),
        #[cfg(feature = "self-update")]
        Message::Update(msg) => updater::handle(state, msg),
        Message::ModifiersChanged(modifiers) => {
            state.keyboard_modifiers = modifiers;
            Task::none()
        }
    }
}

/// Shift+click in a plain `text_editor` extends the selection (issue #68).
///
/// iced's `text_editor` turns every single click into `Action::Click`, which
/// moves the caret and drops the selection — it never looks at Shift. A
/// `Drag` to the same point is exactly "extend from the anchor" (it keeps an
/// existing selection's anchor, or anchors at the caret), and holding the
/// button afterwards keeps extending, so Shift turns the click into that.
/// The code editors (request body, response viewer) handle Shift+click
/// themselves in the Nyawit editor adapter.
fn shift_click_extends_selection(
    modifiers: iced::keyboard::Modifiers,
    message: Message,
) -> Message {
    use crate::message::{RequestMsg, ResponseMsg, SettingsMsg};
    use iced::widget::text_editor::Action;

    if !modifiers.shift() {
        return message;
    }
    let extend = |action: Action| match action {
        Action::Click(point) => Action::Drag(point),
        other => other,
    };
    match message {
        Message::Request(RequestMsg::UrlEdited(a)) => {
            Message::Request(RequestMsg::UrlEdited(extend(a)))
        }
        Message::Request(RequestMsg::HeadersBulkEdited(a)) => {
            Message::Request(RequestMsg::HeadersBulkEdited(extend(a)))
        }
        Message::Request(RequestMsg::ParamsBulkEdited(a)) => {
            Message::Request(RequestMsg::ParamsBulkEdited(extend(a)))
        }
        Message::Response(ResponseMsg::ConsoleEdited(a)) => {
            Message::Response(ResponseMsg::ConsoleEdited(extend(a)))
        }
        Message::Settings(SettingsMsg::GlobalPreRequestScriptEdited(a)) => {
            Message::Settings(SettingsMsg::GlobalPreRequestScriptEdited(extend(a)))
        }
        Message::Settings(SettingsMsg::GlobalTestScriptEdited(a)) => {
            Message::Settings(SettingsMsg::GlobalTestScriptEdited(extend(a)))
        }
        other => other,
    }
}

fn handle_layout(state: &mut AppState, msg: LayoutMsg) -> Task<Message> {
    match msg {
        LayoutMsg::ZoomIn => state.ui_scale = (state.ui_scale + 0.1).min(2.0),
        LayoutMsg::ZoomOut => state.ui_scale = (state.ui_scale - 0.1).max(0.5),
        LayoutMsg::ZoomReset => state.ui_scale = 1.0,
        LayoutMsg::SidebarWidthChanged(width) => {
            state.sidebar_width = crate::state::session::clamp_sidebar_width(width);
        }
        LayoutMsg::GitLogResized(px) => {
            state.git.log_height = Some(crate::state::git::clamp_git_log_height(px));
        }
        LayoutMsg::GraphQLQueryResized(px) => {
            state.window_prefs.graphql_query_height = Some(px.clamp(80.0, 4000.0));
        }
        // No eye toggles: Bruno and Postman close a pane by dragging
        // the divider to the edge (CollapsePane) and reopen it by
        // dragging back; the title-bar layout icon only switches the
        // split orientation.
        LayoutMsg::CollapsePane(request) => {
            let prefs = &mut state.window_prefs;
            prefs.request_collapsed = request;
            prefs.response_collapsed = !request;
        }
        LayoutMsg::ExtDockSidebarResized(px) => {
            state.ext_dock_sidebar_width = crate::state::session::clamp_ext_dock_width(px);
            state.ext_dock_sidebar_collapsed = false;
        }
        LayoutMsg::ExtDockPanelResized(px) => {
            state.ext_dock_panel_height = crate::state::session::clamp_ext_dock_height(px);
            state.ext_dock_panel_collapsed = false;
        }
        LayoutMsg::ToggleExtDock(sidebar) => {
            if sidebar {
                state.ext_dock_sidebar_collapsed = !state.ext_dock_sidebar_collapsed;
            } else {
                state.ext_dock_panel_collapsed = !state.ext_dock_panel_collapsed;
            }
        }
        LayoutMsg::RequestPaneResized(px) => {
            let prefs = &mut state.window_prefs;
            prefs.request_collapsed = false;
            prefs.response_collapsed = false;
            if state.horizontal_layout {
                prefs.request_width = Some(px);
            } else {
                prefs.request_height = Some(px);
            }
        }
    }
    Task::none()
}

#[cfg(test)]
mod dirty_tests {
    use super::*;
    use crate::message::RequestMsg;

    #[test]
    fn opening_a_panel_or_settings_does_not_rebuild_the_tree() {
        use crate::message::{SettingsMsg, SidebarMsg, SidebarPanel};
        for panel in [
            SidebarPanel::Collections,
            SidebarPanel::Flows,
            SidebarPanel::LoadTest,
            SidebarPanel::History,
            SidebarPanel::Environments,
            SidebarPanel::Git,
            SidebarPanel::Extensions,
        ] {
            assert!(
                !affects_tree(&Message::Sidebar(SidebarMsg::PanelSelected(panel))),
                "panel switch must not rebuild tree rows"
            );
        }
        assert!(!affects_tree(&Message::Settings(
            SettingsMsg::PageSelected(crate::ui::settings::Page::General)
        )));
        assert!(!affects_tree(&Message::Settings(SettingsMsg::Closed)));
        // Theme/icon changes can change row icons: still rebuild.
        assert!(affects_tree(&Message::Settings(SettingsMsg::ThemeChanged(
            1
        ))));
        assert!(affects_tree(&Message::Settings(
            SettingsMsg::ExtensionIconsSelected(None)
        )));
    }

    #[test]
    fn viewer_navigation_never_dirties_but_edits_do() {
        use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;

        assert!(!marks_session_dirty(&Message::Request(
            RequestMsg::FormValueExpandToggled("f".into())
        )));
        assert!(!marks_session_dirty(&Message::Request(
            RequestMsg::FormValuePageNext("f".into())
        )));
        assert!(!marks_session_dirty(&Message::Request(
            RequestMsg::FormValueEdited(
                "f".into(),
                EditorMessage::Action(nyawit_editor::Action::SelectAll),
            )
        )));
        assert!(marks_session_dirty(&Message::Request(
            RequestMsg::FormValueEdited(
                "f".into(),
                EditorMessage::Action(nyawit_editor::Action::InsertChar('x')),
            )
        )));
        assert!(marks_session_dirty(&Message::Request(
            RequestMsg::UrlChanged("https://x.test".to_owned())
        )));
    }

    #[test]
    fn shift_click_in_a_text_editor_extends_the_selection() {
        use iced::keyboard::Modifiers;
        use iced::widget::text_editor::{Action, Content};

        let mut content = Content::<iced::Renderer>::with_text("https://example.com/users");
        let click = |x: f32| Action::Click(iced::Point::new(x, 5.0));
        let as_action = |message: Message| match message {
            Message::Request(RequestMsg::UrlEdited(a)) => a,
            other => panic!("unexpected {other:?}"),
        };

        // A plain click stays a click; with Shift it becomes a drag.
        let plain = shift_click_extends_selection(
            Modifiers::empty(),
            Message::Request(RequestMsg::UrlEdited(click(10.0))),
        );
        assert!(matches!(as_action(plain), Action::Click(_)));

        content.perform(Action::Move(iced::widget::text_editor::Motion::Home));
        let shifted = shift_click_extends_selection(
            Modifiers::SHIFT,
            Message::Request(RequestMsg::UrlEdited(click(1.0e6))),
        );
        let action = as_action(shifted);
        assert!(matches!(action, Action::Drag(_)));
        content.perform(action);
        assert_eq!(
            content.selection().as_deref(),
            Some("https://example.com/users"),
            "Shift+click past the end selects from the caret to the end"
        );

        // Unrelated messages pass through untouched.
        assert!(matches!(
            shift_click_extends_selection(Modifiers::SHIFT, Message::Request(RequestMsg::NewTab)),
            Message::Request(RequestMsg::NewTab)
        ));
    }

    #[test]
    fn pointer_tracking_and_tree_gestures_never_dirty() {
        use crate::message::SidebarMsg;
        use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;

        let hover = EditorMessage::Scrolled { dx: 0.0, dy: 4.0 };
        assert!(!marks_session_dirty(&Message::Request(
            RequestMsg::BodyEdited(hover)
        )));
        assert!(!marks_session_dirty(&Message::Request(
            RequestMsg::TestScriptEdited(crate::ui::widgets::nyawit_editor::Msg::Release)
        )));
        assert!(marks_session_dirty(&Message::Request(
            RequestMsg::BodyEdited(EditorMessage::Action(nyawit_editor::Action::InsertChar(
                'x'
            )))
        )));

        for msg in [
            SidebarMsg::ItemPressed("r".into()),
            SidebarMsg::ItemDragStarted("r".into()),
            SidebarMsg::ItemDragLeave("r".into()),
            SidebarMsg::ItemDragCancel,
            SidebarMsg::ContextMenuOpened("r".into()),
            SidebarMsg::ContextMenuClosed,
            SidebarMsg::TreeScrolled(280.0),
        ] {
            assert!(!marks_session_dirty(&Message::Sidebar(msg)));
        }
        // The release is what clicks (opens a tab) or drops (moves a row).
        assert!(marks_session_dirty(&Message::Sidebar(
            SidebarMsg::ItemDragEnd
        )));
    }

    #[test]
    fn response_viewer_palette_and_socket_traffic_never_dirty() {
        use crate::message::{PaletteMsg, ResponseMsg, WsMsg};
        use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;

        for msg in [
            ResponseMsg::ViewerEdited(EditorMessage::Release),
            ResponseMsg::ViewerEdited(EditorMessage::Click {
                offset: 4,
                extend: false,
                count: 1,
            }),
            ResponseMsg::ViewerEdited(EditorMessage::Action(nyawit_editor::Action::MoveDown {
                extend: true,
            })),
            ResponseMsg::ViewerPageNext,
            ResponseMsg::ViewerPagePrev,
            ResponseMsg::ConsoleEdited(iced::widget::text_editor::Action::SelectAll),
        ] {
            assert!(!marks_session_dirty(&Message::Response(msg)));
        }
        for msg in [
            PaletteMsg::Open,
            PaletteMsg::QueryChanged("req".into()),
            PaletteMsg::MoveDown,
            PaletteMsg::MoveUp,
            PaletteMsg::Scrolled(40.0),
            PaletteMsg::Close,
        ] {
            assert!(!marks_session_dirty(&Message::Palette(msg)));
        }
        let frame = WsMsg::TextFrame {
            tab_id: "t".into(),
            text: "hi".into(),
        };
        assert!(!marks_session_dirty(&Message::WebSocket(frame)));

        // Picking a palette entry can open a tab or switch the theme.
        assert!(marks_session_dirty(&Message::Palette(PaletteMsg::Confirm)));
        assert!(marks_session_dirty(&Message::Palette(
            PaletteMsg::ConfirmAt(0)
        )));
        // Switching the response tab is part of the saved tab.
        assert!(marks_session_dirty(&Message::Response(
            ResponseMsg::TabSelected(crate::message::ResponseTab::Headers)
        )));
    }

    #[test]
    fn variable_hover_never_dirties_the_session_but_save_does() {
        use crate::message::VariableMsg;
        assert!(!marks_session_dirty(&Message::Variable(
            VariableMsg::Hovered {
                hit: None,
                left: None
            }
        )));
        assert!(!marks_session_dirty(&Message::Variable(
            VariableMsg::DraftChanged("x".to_owned())
        )));
        assert!(marks_session_dirty(&Message::Variable(VariableMsg::Save)));
    }

    #[test]
    fn the_autosave_tick_never_dirties_but_protocol_configuration_does() {
        use crate::message::{GrpcMsg, SseMsg};
        use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;

        assert!(!marks_session_dirty(&Message::App(
            crate::message::AppMsg::SessionAutosaveTick
        )));
        assert!(!affects_tree(&Message::App(
            crate::message::AppMsg::SessionAutosaveTick
        )));

        // The configuration the snapshot keeps dirties, so the autosave
        // (and a manual save) actually writes it.
        assert!(marks_session_dirty(&Message::Sse(SseMsg::TabSelected(
            crate::state::tabs::SseConfigTab::Headers
        ))));
        assert!(marks_session_dirty(&Message::Grpc(
            GrpcMsg::ServiceSelected("greet.v1.Greeter".into())
        )));
        assert!(marks_session_dirty(&Message::Grpc(
            GrpcMsg::MethodSelected("SayHello".into())
        )));
        assert!(marks_session_dirty(&Message::Grpc(
            GrpcMsg::SchemaPathChanged("greet.proto".into())
        )));
        assert!(marks_session_dirty(&Message::Grpc(GrpcMsg::RequestEdited(
            EditorMessage::Action(nyawit_editor::Action::InsertChar('x')),
        ))));
        assert!(marks_session_dirty(&Message::Grpc(GrpcMsg::Discovered {
            tab_id: "t".into(),
            generation: 1,
            result: Err("nope".into()),
        })));

        // Feed traffic and connection state still never dirty.
        assert!(!marks_session_dirty(&Message::Sse(SseMsg::Connect)));
        assert!(!marks_session_dirty(&Message::Grpc(GrpcMsg::Call)));
        assert!(!marks_session_dirty(&Message::Grpc(
            GrpcMsg::RequestEdited(EditorMessage::Release,)
        )));
    }

    #[test]
    fn a_workspace_disk_change_never_dirties_the_session() {
        assert!(!marks_session_dirty(&Message::App(
            crate::message::AppMsg::WorkspaceFilesChanged {
                dir: std::path::PathBuf::from("somewhere"),
                changed: 2,
            }
        )));
    }
}

#[cfg(test)]
mod open_cost {
    use std::fmt::Write as _;
    use std::time::{Duration, Instant};

    use crate::app::AppState;
    use crate::domain::collection::SavedRequest;
    use crate::domain::history::HistoryEntry;
    use crate::domain::request::{BodyType, KeyValue, RawBodyType};
    use crate::message::{Message, RequestMsg, SidebarMsg};
    use crate::state::tabs::TabManager;

    const LARGE_BODY: usize = 5 * 1024 * 1024;
    const RUNS: usize = 5;
    const COLLECTION: &str = "c";

    fn json_body(min_bytes: usize) -> String {
        let mut body = String::from("[\n");
        let mut id = 0;
        while body.len() < min_bytes {
            let _ = writeln!(
                body,
                "  {{\"id\": {id}, \"name\": \"user-{id}\", \"email\": \"user{id}@example.com\"}},"
            );
            id += 1;
        }
        body.push_str("  {}\n]");
        body
    }

    fn request(id: &str, body: String) -> SavedRequest {
        let mut req = SavedRequest::new_in_group(COLLECTION.to_owned(), None, id.to_owned(), 0);
        req.id = id.to_owned();
        req.url = "https://api.example.com/users?page=1".to_owned();
        req.headers = vec![KeyValue {
            key: "Accept".to_owned(),
            value: "application/json".to_owned(),
            ..KeyValue::new_empty()
        }];
        req.body_type = if body.is_empty() {
            BodyType::None
        } else {
            BodyType::Raw(RawBodyType::Json)
        };
        req.body = body;
        req
    }

    fn history_entry(request: SavedRequest) -> HistoryEntry {
        HistoryEntry {
            id: request.id.clone(),
            timestamp: 0,
            method: request.method.as_str().to_owned(),
            url: request.url.clone(),
            status: 200,
            duration_ms: 2,
            request,
            omitted: Vec::new(),
            response_body: String::new(),
            response_status_text: String::new(),
        }
    }

    /// Fastest of `RUNS` runs of `messages`, each starting from a lone
    /// default tab so the tab under test is built every time.
    fn fastest(state: &mut AppState, messages: impl Fn() -> Vec<Message>) -> Duration {
        (0..RUNS)
            .map(|_| {
                state.tabs = TabManager::default();
                state.sidebar.last_click = None;
                let batch = messages();
                let start = Instant::now();
                for msg in batch {
                    let _ = super::update(state, msg);
                }
                start.elapsed()
            })
            .min()
            .unwrap_or_default()
    }

    /// Opens a new tab, then an empty, a small and a 5 MB request with a
    /// click on its tree row and from history, through the full update. A
    /// history entry is read off the UI thread, so its timing starts when
    /// the entry lands. Run with `--ignored --nocapture`.
    #[test]
    #[ignore = "bench: opening a request from the tree and history"]
    fn open_request_time() {
        let dir = crate::test_support::TempDir::new("open-cost");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let cases = [
            ("empty", request("empty", String::new())),
            ("small", request("small", json_body(256))),
            ("5 MB", request("large", json_body(LARGE_BODY))),
        ];
        state.requests.insert(
            COLLECTION.to_owned(),
            cases.iter().map(|(_, r)| r.clone()).collect(),
        );

        let new_tab = fastest(&mut state, || vec![Message::Request(RequestMsg::NewTab)]);
        println!("new tab: {new_tab:?}");
        for (label, req) in &cases {
            let opened = |state: &AppState| {
                state.tabs.active_tab().saved_as.as_ref().map(|(_, id)| id) == Some(&req.id)
            };
            let drafted = |state: &AppState| {
                state.tabs.tabs.len() == 2 && state.tabs.active_tab().title == req.name
            };
            let tree = fastest(&mut state, || {
                vec![
                    Message::Sidebar(SidebarMsg::ItemPressed(req.id.clone())),
                    Message::Sidebar(SidebarMsg::ItemDragEnd),
                ]
            });
            assert!(
                opened(&state),
                "a click on the row opens the {label} request"
            );
            let entry = history_entry(req.clone());
            let history = fastest(&mut state, || {
                vec![Message::Sidebar(SidebarMsg::HistoryRequestLoaded(Ok(
                    Some(Box::new(entry.clone())),
                )))]
            });
            assert!(
                drafted(&state),
                "the history entry opens the {label} request as a draft"
            );
            println!("{label} request: {tree:?} from the tree, {history:?} from history");
        }
    }
}

#[cfg(test)]
mod modal_focus_tests {
    use futures_util::StreamExt as _;
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::operation::{self, Operation, Outcome, focusable};
    use iced::{Pixels, Size, Task};
    use iced_runtime::Action;
    use iced_runtime::user_interface::{Cache, UserInterface};

    use crate::message::{AppMsg, Message, RequestMsg};
    use crate::test_support::TempDir;
    use crate::ui::request::url_bar::URL_EDITOR_ID;

    /// Tab and Shift+Tab presses, more than the dialog has fields.
    const PRESSES: usize = 12;
    const TASK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    type Ui<'a> = UserInterface<'a, Message, iced::Theme, iced::Renderer>;

    /// Runs the widget operations `task` carries on `ui`, as the runtime would.
    fn apply(ui: &mut Ui<'_>, renderer: &iced::Renderer, task: Task<Message>) {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return;
        };
        // One action at a time: a widget operation's task only ends once the
        // operation has run. The timeout turns a stream that never ends into
        // a failure instead of a hung test run.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let drained = runtime.block_on(async {
            tokio::time::timeout(TASK_TIMEOUT, async {
                while let Some(action) = stream.next().await {
                    if let Action::Widget(mut op) = action {
                        loop {
                            ui.operate(renderer, op.as_mut());
                            match op.finish() {
                                Outcome::Chain(next) => op = next,
                                _ => break,
                            }
                        }
                    }
                }
            })
            .await
        });
        assert!(drained.is_ok(), "a focus task never finished");
    }

    fn outcome<T: 'static>(
        ui: &mut Ui<'_>,
        renderer: &iced::Renderer,
        op: impl Operation<T> + 'static,
    ) -> Option<T> {
        let mut op: Box<dyn Operation<T>> = Box::new(op);
        loop {
            ui.operate(renderer, &mut operation::black_box(op.as_mut()));
            match op.finish() {
                Outcome::Some(value) => return Some(value),
                Outcome::Chain(next) => op = next,
                Outcome::None => return None,
            }
        }
    }

    #[test]
    fn tab_and_shift_tab_stay_inside_an_open_dialog() {
        let dir = TempDir::new("modal-focus");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .set_url("https://api.example.com/users".to_owned());
        state.tabs.reveal_active();
        let _ = super::update(&mut state, Message::Request(RequestMsg::SaveRequest));
        assert!(state.modal_open(), "the Save dialog is up");

        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let presses: Vec<Task<Message>> = (0..PRESSES)
            .map(|step| {
                let key = if step % 3 == 2 {
                    AppMsg::FocusPreviousField
                } else {
                    AppMsg::FocusNextField
                };
                super::update(&mut state, Message::App(key))
            })
            .collect();
        let mut ui = UserInterface::build(
            crate::ui::layout::view(&state),
            Size::new(1280.0, 800.0),
            Cache::default(),
            &mut renderer,
        );
        let url_bar = || focusable::is_focused(URL_EDITOR_ID.into());
        let in_modal = || operation::scope(crate::ui::layout::MODAL_ID.into(), focusable::count());

        let fields = outcome(&mut ui, &renderer, in_modal()).map_or(0, |c| c.total);
        assert!(
            fields >= 2,
            "the dialog has fields to cycle through: {fields}"
        );
        let mut landed = 0;
        for task in presses {
            apply(&mut ui, &renderer, task);
            assert_eq!(
                outcome(&mut ui, &renderer, url_bar()),
                Some(false),
                "Tab reached the URL bar behind the dialog"
            );
            let anywhere = outcome(&mut ui, &renderer, focusable::count()).and_then(|c| c.focused);
            let inside = outcome(&mut ui, &renderer, in_modal()).and_then(|c| c.focused);
            // Past the last field iced focuses nothing for one press, then wraps.
            assert!(
                anywhere.is_none() || inside.is_some(),
                "the focus left the dialog"
            );
            landed += usize::from(inside.is_some());
        }
        assert!(
            landed > PRESSES / 2,
            "Tab moved through the dialog's fields"
        );

        // The same presses without the scope walk out of the dialog.
        for _ in 0..400 {
            apply(
                &mut ui,
                &renderer,
                crate::ui::widgets::focus_nav::focus_next(),
            );
            if outcome(&mut ui, &renderer, url_bar()) == Some(true) {
                return;
            }
        }
        panic!("unscoped traversal never reached the URL bar, so this test proves nothing");
    }

    #[test]
    fn the_variable_popover_appearing_keeps_the_input_focused() {
        // Typing {{base}} puts a variable span under the pointer; the
        // hover card appearing must not throw the field's focus away.
        let dir = TempDir::new("variable-popover-focus");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .set_url("{{baseUrl}}/items".to_owned());
        state.tabs.reveal_active();
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let mut ui = UserInterface::build(
            crate::ui::layout::view(&state),
            Size::new(1280.0, 800.0),
            Cache::default(),
            &mut renderer,
        );
        apply(
            &mut ui,
            &renderer,
            iced::widget::operation::focus(URL_EDITOR_ID),
        );
        assert_eq!(
            outcome(
                &mut ui,
                &renderer,
                focusable::is_focused(URL_EDITOR_ID.into())
            ),
            Some(true),
            "the URL bar starts focused"
        );
        // The hover card appears, then disappears: focus stays put.
        for hover in [true, false] {
            let cache = ui.into_cache();
            state.chrome.variable_hover = hover.then(|| {
                let settings = state.variable_settings(None);
                let resolved = settings.resolve("baseUrl");
                crate::message::VariableHover {
                    name: "baseUrl".to_owned(),
                    span: iced::Rectangle {
                        x: 420.0,
                        y: 90.0,
                        width: 90.0,
                        height: 20.0,
                    },
                    collection_id: None,
                    draft: String::new(),
                    resolved,
                    editing: false,
                    pinned: false,
                    seq: 1,
                }
            });
            ui = UserInterface::build(
                crate::ui::layout::view(&state),
                Size::new(1280.0, 800.0),
                cache,
                &mut renderer,
            );
            assert_eq!(
                outcome(
                    &mut ui,
                    &renderer,
                    focusable::is_focused(URL_EDITOR_ID.into())
                ),
                Some(true),
                "popover hover={hover} stole the URL bar's focus"
            );
        }
    }

    #[test]
    fn pane_collapse_is_drag_to_edge_only() {
        // Bruno/Postman have no eye toggle for panes: dragging the
        // divider to an edge collapses, dragging back reopens.
        use crate::message::LayoutMsg;
        let dir = TempDir::new("pane-collapse");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let layout = |state: &mut crate::app::AppState, msg| {
            let _ = super::update(state, Message::Layout(msg));
        };
        layout(&mut state, LayoutMsg::CollapsePane(false));
        assert!(!state.window_prefs.request_collapsed);
        assert!(state.window_prefs.response_collapsed);
        layout(&mut state, LayoutMsg::CollapsePane(true));
        assert!(state.window_prefs.request_collapsed);
        assert!(!state.window_prefs.response_collapsed);
        // Dragging the divider back open clears the collapse.
        layout(&mut state, LayoutMsg::RequestPaneResized(520.0));
        assert!(!state.window_prefs.request_collapsed);
        assert!(!state.window_prefs.response_collapsed);
        // The title-bar toggles never close a pane or tab: switching
        // split orientation reopens a folded pane, and toggling the
        // sidebar touches neither pane nor the open tabs.
        layout(&mut state, LayoutMsg::CollapsePane(true));
        let tabs_before = state.tabs.tabs.len();
        let _ = super::update(
            &mut state,
            Message::Settings(crate::message::SettingsMsg::LayoutDirectionToggled),
        );
        assert!(!state.window_prefs.request_collapsed);
        assert!(!state.window_prefs.response_collapsed);
        assert_eq!(state.tabs.tabs.len(), tabs_before);
        let _ = super::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::ToggleCollapsed),
        );
        assert!(!state.window_prefs.request_collapsed);
        assert!(!state.window_prefs.response_collapsed);
        assert_eq!(state.tabs.tabs.len(), tabs_before);
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;
    use crate::message::AppMsg;

    #[test]
    fn github_notifications_mark_read_preserve_read_state_and_clear() {
        let dir = crate::test_support::TempDir::new("notifications");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        // Local status toasts no longer pollute the GitHub notifications bell.
        let _ = update(
            &mut state,
            Message::App(AppMsg::OpenFailed("Local error".to_owned())),
        );
        assert!(state.notifications.is_empty());

        let loaded = vec![crate::app::Notification {
            id: "gh-release-1".to_owned(),
            kind: crate::app::NotificationKind::Info,
            title: "Nyawit API 0.9.1".to_owned(),
            body: "Release notes".to_owned(),
            published_at: "2026-12-24".to_owned(),
            url: Some(
                "https://github.com/nyawit-dev/nyawit-api-rust/releases/tag/v0.9.1".to_owned(),
            ),
            read: false,
        }];
        let _ = update(
            &mut state,
            Message::App(AppMsg::NotificationsLoaded(Ok(loaded.clone()))),
        );
        assert_eq!(state.notifications.len(), 1);
        assert!(!state.notifications[0].read);

        let _ = update(&mut state, Message::App(AppMsg::ToggleVersionPanel));
        assert!(state.version_panel_open);
        assert!(!state.notifications_panel_open);
        assert!(!state.notifications[0].read);

        let _ = update(&mut state, Message::App(AppMsg::ToggleNotificationsPanel));
        assert!(state.notifications_panel_open);
        assert!(!state.version_panel_open);
        assert!(state.notifications[0].read);

        let _ = update(
            &mut state,
            Message::App(AppMsg::NotificationsLoaded(Ok(loaded))),
        );
        assert!(state.notifications[0].read);

        let _ = update(&mut state, Message::App(AppMsg::ClearNotifications));
        assert!(state.notifications.is_empty());
        assert!(state.dismissed_notifications.contains("gh-release-1"));

        // Closing and reopening does not re-fetch or bring back cleared items.
        let _ = update(&mut state, Message::App(AppMsg::ToggleNotificationsPanel));
        assert!(!state.notifications_panel_open);
        let _ = update(&mut state, Message::App(AppMsg::ToggleNotificationsPanel));
        assert!(state.notifications_panel_open);
        assert!(!state.notifications_loading);
        assert!(state.notifications.is_empty());

        // Re-fetching keeps cleared IDs hidden, while a new release still appears.
        let newer = crate::app::Notification {
            id: "gh-release-2".to_owned(),
            kind: crate::app::NotificationKind::Warning,
            title: "Nyawit API 0.9.2".to_owned(),
            body: "New announcement".to_owned(),
            published_at: "2026-12-25".to_owned(),
            url: None,
            read: false,
        };
        let _ = update(
            &mut state,
            Message::App(AppMsg::NotificationsLoaded(Ok(vec![
                newer,
                crate::app::Notification {
                    id: "gh-release-1".to_owned(),
                    kind: crate::app::NotificationKind::Info,
                    title: "Nyawit API 0.9.1".to_owned(),
                    body: "Release notes".to_owned(),
                    published_at: "2026-12-24".to_owned(),
                    url: None,
                    read: false,
                },
            ]))),
        );
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0].id, "gh-release-2");
    }

    /// Regression smoke test: boot -> Settings, Command Palette, Create
    /// Collection, and Environment Compare picker must all open cleanly
    /// without being blocked by boot notices or stale modals.
    #[test]
    fn ui_flow_smoke_settings_palette_create_collection_and_env_compare() {
        use crate::message::{PaletteMsg, SettingsMsg, SidebarMsg};

        let dir = crate::test_support::TempDir::new("ui-flow-smoke");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());

        // Settings opens and closes.
        let _ = update(
            &mut state,
            Message::Settings(SettingsMsg::PageSelected(
                crate::ui::settings::Page::General,
            )),
        );
        assert!(state.settings_page.is_some(), "Settings view should open");
        let _ = update(&mut state, Message::Settings(SettingsMsg::Closed));
        assert!(state.settings_page.is_none(), "Settings view should close");

        // Command palette opens and closes.
        let _ = update(&mut state, Message::Palette(PaletteMsg::Open));
        assert!(state.palette_open, "Command palette should open");
        let _ = update(&mut state, Message::Palette(PaletteMsg::Close));
        assert!(!state.palette_open, "Command palette should close");

        // Create Collection dialog opens and cancels.
        let _ = update(
            &mut state,
            Message::Sidebar(SidebarMsg::CreateCollectionOpened),
        );
        assert!(
            state.sidebar.create_collection.is_some(),
            "Create Collection dialog should open"
        );
        let _ = update(
            &mut state,
            Message::Sidebar(SidebarMsg::CreateCollectionCancelled),
        );
        assert!(state.sidebar.create_collection.is_none());

        // Environment Compare picker opens and closes.
        let _ = update(&mut state, Message::Sidebar(SidebarMsg::EnvironmentCreated));
        let _ = update(&mut state, Message::Sidebar(SidebarMsg::EnvironmentCreated));
        assert!(state.environments.len() >= 2);
        let first_id = state.environments[0].id.clone();
        let _ = update(
            &mut state,
            Message::Sidebar(SidebarMsg::EnvironmentComparePickerOpened(first_id)),
        );
        assert!(
            state.sidebar.env_compare_picker.is_some(),
            "Compare Environment picker dialog should open"
        );
        let _ = update(
            &mut state,
            Message::Sidebar(SidebarMsg::EnvironmentComparePickerClosed),
        );
        assert!(state.sidebar.env_compare_picker.is_none());
    }

    #[test]
    fn settings_gear_and_escape_clear_open_popovers_and_menus() {
        use crate::message::{MenuId, SettingsMsg, SidebarMsg};

        let dir = crate::test_support::TempDir::new("gui-fixes-smoke");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());

        // Escape / CancelRename closes dropdowns and popovers.
        state.chrome.open_menu = Some(MenuId::Workspace);
        state.version_panel_open = true;
        state.notifications_panel_open = true;
        state.git.branch_popup_open = true;
        let _ = update(&mut state, Message::Sidebar(SidebarMsg::CancelRename));
        assert!(state.chrome.open_menu.is_none());
        assert!(!state.version_panel_open);
        assert!(!state.notifications_panel_open);
        assert!(!state.git.branch_popup_open);

        // Gear Settings clears transient chrome & extension notices so Settings is visible.
        state.chrome.open_menu = Some(MenuId::Environment);
        state.version_panel_open = true;
        state.notifications_panel_open = true;
        state.palette_open = true;
        state.sidebar.extension_notice = Some("Old notice".to_owned());
        let _ = update(
            &mut state,
            Message::Settings(SettingsMsg::PageSelected(
                crate::ui::settings::Page::General,
            )),
        );
        assert!(state.settings_page.is_some());
        assert!(state.chrome.open_menu.is_none());
        assert!(!state.version_panel_open);
        assert!(!state.notifications_panel_open);
        assert!(!state.palette_open);
        assert!(state.sidebar.extension_notice.is_none());

        // Reserved Windows folder names are safely suffixed.
        assert_eq!(
            crate::state::sidebar::CreateCollectionDialog::derive_folder_name("CON"),
            "CON-col"
        );
        assert_eq!(
            crate::state::sidebar::CreateCollectionDialog::derive_folder_name("my api."),
            "my api"
        );
    }
}
