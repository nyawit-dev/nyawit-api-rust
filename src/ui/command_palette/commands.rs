use iced::widget::Text;

use crate::message::{
    AppMsg, ImportMsg, LayoutMsg, Message, ProductivityMsg, RequestMsg, SettingsMsg, SidebarMsg,
    SidebarPanel, ToolsMsg, WorkspaceMsg,
};
use crate::state::tools::ToolsTab;
use crate::ui::icons;

/// Palette lead icon: a font glyph, or the Extensions blocks
/// vector mark (the subsetted font has no such glyph).
#[derive(Clone, Copy)]
pub enum CommandIcon {
    Glyph(fn() -> Text<'static>),
    Extensions,
}

/// One action the palette can run.
pub struct Command {
    pub label: &'static str,
    /// Extra search words: the menu/dialog wording for the same
    /// action, so either name finds it ("Create Collection" in the
    /// menu, "New Collection" here, and the reverse).
    pub keywords: &'static str,
    /// Rebindable shortcut action id, shown with its chord in force.
    pub key: Option<&'static str>,
    pub icon: CommandIcon,
    pub action: fn() -> Message,
    /// Listed before anything is typed.
    pub suggested: bool,
}

impl Command {
    pub fn label_text(&self) -> &'static str {
        crate::i18n::tr(self.label)
    }

    pub fn shortcut(&self) -> Option<String> {
        self.key
            .and_then(crate::ui::settings::shortcuts::active_display)
    }
}

const fn command(
    label: &'static str,
    key: Option<&'static str>,
    icon: fn() -> Text<'static>,
    action: fn() -> Message,
) -> Command {
    command_icon(label, key, CommandIcon::Glyph(icon), action)
}

const fn command_icon(
    label: &'static str,
    key: Option<&'static str>,
    icon: CommandIcon,
    action: fn() -> Message,
) -> Command {
    Command {
        label,
        keywords: "",
        key,
        icon,
        action,
        suggested: false,
    }
}

const fn keywords(command: Command, keywords: &'static str) -> Command {
    Command {
        keywords,
        ..command
    }
}

const fn suggested(command: Command) -> Command {
    Command {
        suggested: true,
        ..command
    }
}

pub static COMMANDS: [Command; 54] = [
    suggested(command("New Tab", Some("new_tab"), icons::plus, || {
        Message::Request(RequestMsg::NewTab)
    })),
    command("New WebSocket Request", None, icons::plus, || {
        Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::WebSocket))
    }),
    command("New SSE Request", None, icons::plus, || {
        Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::Sse))
    }),
    command("New gRPC Request", None, icons::plus, || {
        Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::Grpc))
    }),
    command("Send Request", Some("send_request"), icons::send, || {
        Message::Request(RequestMsg::Send)
    }),
    command("Save Request", Some("save_request"), icons::check, || {
        Message::Request(RequestMsg::SaveRequest)
    }),
    command("Save Session", Some("save_session"), icons::check, || {
        Message::App(AppMsg::SaveSession)
    }),
    command("Close Tab", Some("close_tab"), icons::close, || {
        Message::Request(RequestMsg::CloseCurrentTab)
    }),
    command("Focus URL Bar", Some("focus_url"), icons::globe, || {
        Message::App(AppMsg::FocusUrlBar)
    }),
    command(
        "Export Request as cURL",
        Some("copy_as_curl"),
        icons::curl,
        || Message::Request(RequestMsg::ExportCurl),
    ),
    command("Import cURL / HTTPie Command", None, icons::import, || {
        Message::Request(RequestMsg::OpenImportDialog)
    }),
    suggested(command(
        "Import cURL From Clipboard",
        Some("import_curl"),
        icons::clipboard_paste,
        || Message::Request(RequestMsg::ImportFromClipboard),
    )),
    command(
        "Import Collection From File",
        None,
        icons::file_input,
        || Message::Import(ImportMsg::ImportCollectionFile),
    ),
    command("Export All Collections", None, icons::export, || {
        Message::Import(ImportMsg::ExportAllCollections)
    }),
    keywords(
        command("Create Collection", None, icons::folder_plus, || {
            Message::Sidebar(SidebarMsg::CreateCollectionOpened)
        }),
        "new collection",
    ),
    command("New Environment", None, icons::environments, || {
        Message::Sidebar(SidebarMsg::EnvironmentCreated)
    }),
    command("Open Request Chain", None, icons::play, || {
        Message::Productivity(ProductivityMsg::Opened)
    }),
    command("Show Collections", None, icons::collections, || {
        Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Collections))
    }),
    command("Show History", None, icons::history, || {
        Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::History))
    }),
    command("Show Environments", None, icons::environments, || {
        Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Environments))
    }),
    command("Show Source Control", None, icons::git_branch, || {
        Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Git))
    }),
    command("Git Init Collection Repo", None, icons::git_branch, || {
        Message::Workspace(WorkspaceMsg::GitInit)
    }),
    command("Git Init Workspace Repo", None, icons::git_branch, || {
        Message::Workspace(WorkspaceMsg::GitInitWorkspace)
    }),
    command("Git Commit Collection", None, icons::git_branch, || {
        Message::Workspace(WorkspaceMsg::GitCommit)
    }),
    command("Git Pull Collection", None, icons::git_branch, || {
        Message::Workspace(WorkspaceMsg::GitPull)
    }),
    command("Git Push Collection", None, icons::git_branch, || {
        Message::Workspace(WorkspaceMsg::GitPush)
    }),
    command(
        "Git Resolve Merge Conflicts",
        None,
        icons::git_branch,
        || Message::Workspace(WorkspaceMsg::ConflictsOpened),
    ),
    command(
        "Search And Replace In Collections",
        None,
        icons::search,
        || Message::GlobalSearch(crate::message::GlobalSearchMsg::Open),
    ),
    command("Open Cookie Jar Settings", None, icons::globe, || {
        Message::Settings(SettingsMsg::PageSelected(
            crate::ui::settings::Page::Cookies,
        ))
    }),
    command("Open Settings", None, icons::settings, || {
        Message::Settings(SettingsMsg::PageSelected(
            crate::ui::settings::Page::General,
        ))
    }),
    command("Open AI / MCP Settings", None, icons::braces, || {
        Message::Settings(SettingsMsg::PageSelected(crate::ui::settings::Page::Mcp))
    }),
    command_icon("Open Extensions", None, CommandIcon::Extensions, || {
        Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Extensions))
    }),
    command("Toggle Sidebar", None, icons::arrow_left, || {
        Message::Sidebar(SidebarMsg::ToggleCollapsed)
    }),
    command("Toggle Split Direction", None, icons::braces, || {
        Message::Settings(SettingsMsg::LayoutDirectionToggled)
    }),
    command("Zoom In", Some("zoom_in"), icons::plus, || {
        Message::Layout(LayoutMsg::ZoomIn)
    }),
    command("Zoom Out", Some("zoom_out"), icons::arrow_down, || {
        Message::Layout(LayoutMsg::ZoomOut)
    }),
    command("Reset Zoom", Some("zoom_reset"), icons::refresh, || {
        Message::Layout(LayoutMsg::ZoomReset)
    }),
    suggested(command("Developer Tools", None, icons::braces, || {
        Message::Tools(ToolsMsg::Opened {
            tab: ToolsTab::Jwt,
            collection_id: None,
        })
    })),
    command("JWT Decoder", None, icons::lock, || {
        Message::Tools(ToolsMsg::Opened {
            tab: ToolsTab::Jwt,
            collection_id: None,
        })
    }),
    command("Base64 Encode Decode", None, icons::braces, || {
        Message::Tools(ToolsMsg::Opened {
            tab: ToolsTab::Base64,
            collection_id: None,
        })
    }),
    command("Timestamp Converter", None, icons::timer, || {
        Message::Tools(ToolsMsg::Opened {
            tab: ToolsTab::Timestamp,
            collection_id: None,
        })
    }),
    command("UUID Generator", None, icons::refresh, || {
        Message::Tools(ToolsMsg::Opened {
            tab: ToolsTab::Uuid,
            collection_id: None,
        })
    }),
    command(
        "Generate OpenAPI From Collection",
        None,
        icons::export,
        || {
            Message::Tools(ToolsMsg::Opened {
                tab: ToolsTab::OpenApi,
                collection_id: None,
            })
        },
    ),
    command("GraphQL Schema Explorer", None, icons::search, || {
        Message::Tools(ToolsMsg::Opened {
            tab: ToolsTab::GraphQl,
            collection_id: None,
        })
    }),
    // Every Settings page and layout toggle reachable by keyboard,
    // not only the ones with a rail/gear button.
    command("Open Appearance Settings", None, icons::palette, || {
        Message::Settings(SettingsMsg::PageSelected(
            crate::ui::settings::Page::Appearance,
        ))
    }),
    command(
        "Open Network And TLS Settings",
        None,
        icons::network,
        || {
            Message::Settings(SettingsMsg::PageSelected(
                crate::ui::settings::Page::Network,
            ))
        },
    ),
    command(
        "Open Keyboard Shortcuts Settings",
        None,
        icons::keyboard,
        || {
            Message::Settings(SettingsMsg::PageSelected(
                crate::ui::settings::Page::Shortcuts,
            ))
        },
    ),
    command("Open Git Settings", None, icons::git_branch, || {
        Message::Settings(SettingsMsg::PageSelected(crate::ui::settings::Page::Git))
    }),
    keywords(
        command("Toggle Reduce Motion", None, icons::settings, || {
            Message::Settings(SettingsMsg::ReducedMotionToggled)
        }),
        "animation motion accessibility",
    ),
    command(
        "Toggle Extension Sidebar Dock",
        None,
        icons::arrow_right,
        || Message::Layout(LayoutMsg::ToggleExtDock(true)),
    ),
    command(
        "Toggle Extension Bottom Panel",
        None,
        icons::arrow_down,
        || Message::Layout(LayoutMsg::ToggleExtDock(false)),
    ),
    command(
        "Reopen Closed Tab",
        Some("reopen_closed_tab"),
        icons::refresh,
        || Message::Request(RequestMsg::ReopenClosedTab),
    ),
    command(
        "Focus Next Field",
        Some("focus_next_field"),
        icons::arrow_right,
        || Message::App(AppMsg::FocusNextField),
    ),
    command(
        "Focus Previous Field",
        Some("focus_previous_field"),
        icons::arrow_left,
        || Message::App(AppMsg::FocusPreviousField),
    ),
];

#[cfg(test)]
mod tests {
    use super::COMMANDS;

    /// Distinct, Title Case labels: duplicates would be two identical rows,
    /// and the list is matched by substring.
    #[test]
    fn command_labels_are_unique_and_title_case() {
        let mut labels: Vec<&str> = COMMANDS.iter().map(|c| c.label).collect();
        for label in &labels {
            for word in label.split([' ', '-']) {
                let Some(first) = word.chars().next() else {
                    continue;
                };
                let brand = word.chars().skip(1).any(char::is_uppercase);
                assert!(
                    !first.is_alphabetic() || first.is_uppercase() || brand || word == "as",
                    "{label:?} is not Title Case"
                );
            }
        }
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), COMMANDS.len(), "duplicate command label");
    }
}
