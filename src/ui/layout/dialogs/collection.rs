//! Bruno's collection dialogs: Create/Clone Collection, New
//! App/Script/Folder, Share, Remove, Move into Workspace, Info,
//! Connect to OpenAPI Spec, and the collection Settings view.

use iced::widget::{Space, column, container, row, text, text_editor};
use iced::{Alignment, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{Message, SidebarMsg};
use crate::state::sidebar::{NewFileKind, SettingsTab, ShareFormat, ShareTab};
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{Surface, field, scroll};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, LINE_MD, MONO, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM, Tokens,
    UI_FONT_MEDIUM, line,
};

use super::locations::{name_field, translated_label};
use super::{Dialog, MEDIUM, WIDE, cancel, confirm, danger, note, paragraph, title};

fn side(msg: SidebarMsg) -> Message {
    Message::Sidebar(msg)
}

fn label(t: &'static Tokens, s: &str) -> Element<'static, Message> {
    translated_label(t, s.to_owned())
}

fn link_button(t: &'static Tokens, s: &str, msg: Message) -> Element<'static, Message> {
    button_on(
        t,
        Surface::Raised,
        s.to_owned(),
        Variant::Ghost,
        Size::Compact,
    )
    .on_press(msg)
    .into()
}

pub(super) fn create_collection_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.sidebar.create_collection else {
        return Space::new().into();
    };
    let clone = dialog.clone_of.is_some();
    let mut body = column![
        label(t, "Name"),
        name_field(t, "", &dialog.name)
            .on_input(|s| side(SidebarMsg::CreateCollectionNameChanged(s)))
            .on_submit(side(SidebarMsg::CreateCollectionConfirmed)),
    ];
    if dialog.name_error {
        body = body.push(note(
            "Collection name is required",
            t.on_raised.status.error,
        ));
    }
    body = body
        .push(Space::new().height(SPACE_LG))
        .push(label(t, "Location"))
        .push(
            name_field(t, "", &dialog.location)
                .on_input(|s| side(SidebarMsg::CreateCollectionLocationChanged(s))),
        )
        .push(link_button(
            t,
            "Browse",
            side(SidebarMsg::CreateCollectionBrowse),
        ));
    if !dialog.name.trim().is_empty() {
        body = body
            .push(Space::new().height(SPACE_LG))
            .push(label(t, "Folder Name"));
        if dialog.folder_editing {
            body = body.push(
                name_field(t, "", &dialog.folder_name)
                    .on_input(|s| side(SidebarMsg::CreateCollectionFolderNameChanged(s)))
                    .on_submit(side(SidebarMsg::CreateCollectionConfirmed)),
            );
        } else {
            body = body.push(
                row![
                    icons::example().size(SPACE_LG).color(t.status.warning),
                    text(dialog.folder_name.clone())
                        .size(TEXT_MD)
                        .font(MONO)
                        .color(t.status.warning),
                    Space::new().width(Length::Fill),
                    icon_button(t, icons::edit(), IconSize::Small)
                        .on_press(side(SidebarMsg::CreateCollectionFolderEditToggled)),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            );
        }
        if dialog.folder_edited {
            body = body.push(link_button(
                t,
                "Reset folder name",
                side(SidebarMsg::CreateCollectionFolderReset),
            ));
        }
    }
    if let Some(error) = &dialog.error {
        body = body.push(note(error.clone(), t.on_raised.status.error));
    }
    let mut footer: Vec<Element<'_, Message>> = Vec::new();
    if !clone {
        if dialog.advanced {
            body = body
                .push(Space::new().height(SPACE_LG))
                .push(label(t, "File Format"));
            for format in [
                nyawit_store::collection_folder::CollectionFileFormat::OpenCollection,
                nyawit_store::collection_folder::CollectionFileFormat::Bru,
            ] {
                let mark = if dialog.format == format {
                    "● "
                } else {
                    "○ "
                };
                body = body.push(link_button(
                    t,
                    &format!("{mark}{}", format.label()),
                    side(SidebarMsg::CreateCollectionFormatChanged(format)),
                ));
            }
        }
        footer.push(link_button(
            t,
            if dialog.advanced {
                "Options ▴"
            } else {
                "Options ▾"
            },
            side(SidebarMsg::CreateCollectionOptionsToggled),
        ));
        footer.push(Space::new().width(Length::Fill).into());
    }
    footer.push(cancel(
        t,
        "Cancel",
        side(SidebarMsg::CreateCollectionCancelled),
    ));
    footer.push(confirm(
        t,
        "Create",
        side(SidebarMsg::CreateCollectionConfirmed),
    ));
    Dialog {
        width: MEDIUM,
        title: title(
            t,
            if clone {
                "Clone Collection"
            } else {
                "Create Collection"
            },
        ),
        subtitle: None,
        body: body.into(),
        footer,
        dismiss: side(SidebarMsg::CreateCollectionCancelled),
    }
    .view(t)
}

pub(super) fn new_file_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.sidebar.new_file else {
        return Space::new().into();
    };
    let (heading, field_label, note_text) = match dialog.kind {
        NewFileKind::App => {
            let collection = state
                .collections
                .iter()
                .find(|c| {
                    state
                        .sidebar
                        .collection_files
                        .iter()
                        .any(|f| f.collection_id == c.id)
                        || c.id == dialog.parent_id
                })
                .map_or("", |c| c.name.as_str());
            (
                "New App",
                "Name",
                format!("Creates a standalone app file in collection \"{collection}\"."),
            )
        }
        NewFileKind::Js => ("New Script", "Filename", String::new()),
        NewFileKind::Folder => ("New Folder", "Folder Name", String::new()),
    };
    let mut body = column![
        label(t, field_label),
        row![
            name_field(t, "", &dialog.name)
                .on_input(|s| side(SidebarMsg::NewFileNameChanged(s)))
                .on_submit(side(SidebarMsg::NewFileConfirmed))
                .width(Length::Fill),
            if dialog.kind == NewFileKind::Js {
                text(".js").size(TEXT_MD).color(t.on_raised.text_muted)
            } else {
                text("")
            },
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    ];
    if !note_text.is_empty() {
        body = body.push(note(note_text, t.on_raised.text_muted));
    }
    if let Some(error) = &dialog.error {
        body = body.push(note(error.clone(), t.on_raised.status.error));
    }
    Dialog {
        width: MEDIUM,
        title: title(t, heading),
        subtitle: None,
        body: body.into(),
        footer: vec![
            cancel(t, "Cancel", side(SidebarMsg::NewFileCancelled)),
            confirm(t, "Create", side(SidebarMsg::NewFileConfirmed)),
        ],
        dismiss: side(SidebarMsg::NewFileCancelled),
    }
    .view(t)
}

pub(super) fn share_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(share) = &state.sidebar.share_collection else {
        return Space::new().into();
    };
    let mut tabs = row![].spacing(SPACE_MD);
    for (tab, name) in [
        (ShareTab::Git, "Git"),
        (ShareTab::Export, "Export"),
        (ShareTab::Embed, "Embed"),
    ] {
        let label = if share.tab == tab {
            format!("● {name}")
        } else {
            name.to_owned()
        };
        tabs = tabs.push(link_button(
            t,
            &label,
            side(SidebarMsg::ShareTabChanged(tab)),
        ));
    }
    let mut body = column![tabs, Space::new().height(SPACE_LG)];
    let mut footer: Vec<Element<'_, Message>> = Vec::new();
    match share.tab {
        ShareTab::Git => {
            body = body
                .push(paragraph(
                    t,
                    "Bruno collections are plain-text files, made to be shared through version control.",
                ))
                .push(Space::new().height(SPACE_MD))
                .push(label(t, "WHY GIT?"))
                .push(paragraph(
                    t,
                    "• Collaborate with your team\n• Track every change\n• Review requests like code",
                ))
                .push(Space::new().height(SPACE_LG));
            footer.push(confirm(
                t,
                "Initialize Git Repository",
                side(SidebarMsg::ShareGitInit),
            ));
            body = body.push(note(
                "Then push to GitHub, GitLab or Bitbucket and share the repository URL.",
                t.on_raised.text_muted,
            ));
        }
        ShareTab::Export => {
            for (format, name, badge) in [
                (ShareFormat::Zip, "Bruno Collection (ZIP)", "Recommended"),
                (ShareFormat::SingleYaml, "Single File (YAML)", ""),
            ] {
                let mark = if share.format == format {
                    "● "
                } else {
                    "○ "
                };
                body = body.push(link_button(
                    t,
                    &format!("{mark}{name}  {badge}"),
                    side(SidebarMsg::ShareFormatChanged(format)),
                ));
            }
            body = body
                .push(Space::new().height(SPACE_MD))
                .push(label(t, "Other Formats"));
            for (format, name) in [
                (ShareFormat::Postman, "Postman"),
                (ShareFormat::OpenApi, "OpenAPI Specification"),
            ] {
                let mark = if share.format == format {
                    "● "
                } else {
                    "○ "
                };
                body = body.push(link_button(
                    t,
                    &format!("{mark}{name}"),
                    side(SidebarMsg::ShareFormatChanged(format)),
                ));
            }
            footer.push(cancel(t, "Cancel", side(SidebarMsg::ShareClosed)));
            footer.push(confirm(t, "Proceed", side(SidebarMsg::ShareProceed)));
        }
        ShareTab::Embed => {
            body = body.push(paragraph(
                t,
                "Add a \"Fetch in Bruno\" button to your README or website so anyone can open this collection in Bruno.",
            ));
            let root = state.folder_collections.get(&share.collection_id);
            let has_remote = root
                .and_then(|root| crate::services::vcs::remote_url(root))
                .is_some();
            if has_remote {
                footer.push(confirm(
                    t,
                    "Copy Embed Code",
                    side(SidebarMsg::ShareEmbedCopy),
                ));
            } else {
                body = body.push(note(
                    "Creating an embedded 'Fetch in Bruno' button requires a synchronized local and remote Git repository",
                    t.on_raised.status.error,
                ));
            }
            footer.push(cancel(t, "Close", side(SidebarMsg::ShareClosed)));
        }
    }
    Dialog {
        width: MEDIUM,
        title: title(t, "Share Collection"),
        subtitle: None,
        body: body.into(),
        footer,
        dismiss: side(SidebarMsg::ShareClosed),
    }
    .view(t)
}

pub(super) fn remove_collection_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(remove) = &state.sidebar.remove_collection else {
        return Space::new().into();
    };
    let body = column![
        paragraph(
            t,
            format!(
                "Are you sure you want to close the collection \"{}\" in Bruno?",
                remove.name
            ),
        ),
        Space::new().height(SPACE_MD),
        text(remove.path.display().to_string())
            .size(TEXT_SM)
            .font(MONO)
            .color(t.on_raised.text_muted),
        note(
            "The collection files will remain on your filesystem and can be opened again later.",
            t.on_raised.text_muted,
        ),
    ];
    Dialog {
        width: MEDIUM,
        title: title(t, "Remove Collection"),
        subtitle: None,
        body: body.into(),
        footer: vec![
            cancel(t, "Cancel", side(SidebarMsg::RemoveCollectionCancelled)),
            danger(t, "Remove", side(SidebarMsg::RemoveCollectionConfirmed)),
        ],
        dismiss: side(SidebarMsg::RemoveCollectionCancelled),
    }
    .view(t)
}

pub(super) fn move_workspace_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(mv) = &state.sidebar.move_workspace else {
        return Space::new().into();
    };
    let body = column![
        paragraph(
            t,
            format!(
                "Move \"{}\" into the \"{}\" workspace?",
                mv.name, mv.workspace_name
            ),
        ),
        Space::new().height(SPACE_MD),
        text(format!("From: {}", mv.path.display()))
            .size(TEXT_SM)
            .font(MONO)
            .color(t.on_raised.text_muted),
        text(format!("Destination: {}", mv.destination.display()))
            .size(TEXT_SM)
            .font(MONO)
            .color(t.on_raised.text_muted),
        note(
            "The collection will be reloaded from the new location and any open request tabs will be closed.",
            t.on_raised.text_muted,
        ),
    ];
    Dialog {
        width: MEDIUM,
        title: title(t, "Move into Workspace"),
        subtitle: None,
        body: body.into(),
        footer: vec![
            cancel(t, "Cancel", side(SidebarMsg::MoveWorkspaceCancelled)),
            confirm(t, "Move", side(SidebarMsg::MoveWorkspaceConfirmed)),
        ],
        dismiss: side(SidebarMsg::MoveWorkspaceCancelled),
    }
    .view(t)
}

pub(super) fn info_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(info) = &state.sidebar.info_dialog else {
        return Space::new().into();
    };
    let mut body = column![].spacing(SPACE_XS);
    for (key, value) in &info.lines {
        body = body.push(
            row![
                text(key.clone())
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.on_raised.text_muted)
                    .width(140.0),
                text(value.clone()).size(TEXT_SM).font(MONO).color(t.text),
            ]
            .spacing(SPACE_MD),
        );
    }
    Dialog {
        width: MEDIUM,
        title: title(t, info.title.clone()),
        subtitle: None,
        body: body.into(),
        footer: vec![cancel(t, "Close", side(SidebarMsg::InfoClosed))],
        dismiss: side(SidebarMsg::InfoClosed),
    }
    .view(t)
}

pub(super) fn openapi_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.sidebar.openapi_dialog else {
        return Space::new().into();
    };
    let tabs = row![
        link_button(t, "Workspace", side(SidebarMsg::OpenApiTabChanged(false))),
        link_button(
            t,
            if dialog.by_url { "● URL" } else { "URL" },
            side(SidebarMsg::OpenApiTabChanged(true)),
        ),
        link_button(
            t,
            if dialog.by_url { "File" } else { "● File" },
            side(SidebarMsg::OpenApiTabChanged(false)),
        ),
    ]
    .spacing(SPACE_MD);
    let mut body = column![
        paragraph(
            t,
            "Sync this collection with an OpenAPI spec. New operations are added as requests; your tests, assertions and scripts are preserved.",
        ),
        Space::new().height(SPACE_LG),
        tabs,
        Space::new().height(SPACE_MD),
    ];
    if dialog.by_url {
        body = body.push(
            name_field(t, "https://example.com/openapi.yaml", &dialog.url)
                .on_input(|s| side(SidebarMsg::OpenApiUrlChanged(s)))
                .on_submit(side(SidebarMsg::OpenApiConnect)),
        );
    } else {
        body = body.push(paragraph(
            t,
            "Choose an OpenAPI or Swagger spec file (YAML or JSON) to connect.",
        ));
    }
    if let Some(error) = &dialog.error {
        body = body.push(note(error.clone(), t.on_raised.status.error));
    }
    Dialog {
        width: MEDIUM,
        title: title(t, "Connect to OpenAPI Spec"),
        subtitle: None,
        body: body.into(),
        footer: vec![
            cancel(t, "Cancel", side(SidebarMsg::OpenApiClosed)),
            confirm(t, "Connect", side(SidebarMsg::OpenApiConnect)),
        ],
        dismiss: side(SidebarMsg::OpenApiClosed),
    }
    .view(t)
}

pub(super) fn collection_settings_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(settings) = &state.sidebar.collection_settings else {
        return Space::new().into();
    };
    let collection = state
        .collections
        .iter()
        .find(|c| c.id == settings.collection_id);
    let group = settings
        .group_id
        .as_ref()
        .and_then(|id| state.groups.iter().find(|g| &g.id == id));
    let name = group.map_or_else(
        || collection.map_or("", |c| c.name.as_str()),
        |g| g.name.as_str(),
    );
    let mut tabs = column![].spacing(SPACE_XS);
    for tab in SettingsTab::ALL {
        let mark = if settings.tab == tab { "● " } else { "" };
        tabs = tabs.push(link_button(
            t,
            &format!("{mark}{}", tab.label()),
            side(SidebarMsg::SettingsTabChanged(tab)),
        ));
    }
    let content: Element<'_, Message> = match settings.tab {
        SettingsTab::Overview => {
            let location = state
                .folder_collections
                .get(&settings.collection_id)
                .map_or_else(String::new, |p| p.display().to_string());
            let requests = state
                .requests
                .get(&settings.collection_id)
                .map_or(0, Vec::len);
            let environments = state
                .scoped_environments(Some(&settings.collection_id))
                .len();
            column![
                label(t, "Name"),
                text(name.to_owned()).size(TEXT_MD).color(t.text),
                Space::new().height(SPACE_MD),
                label(t, "Location"),
                text(location)
                    .size(TEXT_SM)
                    .font(MONO)
                    .color(t.on_raised.text_muted),
                Space::new().height(SPACE_MD),
                label(t, "Version"),
                text("Not Set").size(TEXT_MD).color(t.on_raised.text_muted),
                Space::new().height(SPACE_MD),
                text(format!(
                    "Environments: {environments}    Requests: {requests}"
                ))
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
                Space::new().height(SPACE_LG),
                label(t, "Tags"),
                crate::ui::request::settings::tags_editor(
                    t,
                    "e.g. Production ready",
                    &settings.tags,
                    &settings.tag_input,
                    |value| side(SidebarMsg::SettingsTagInputChanged(value)),
                    side(SidebarMsg::SettingsTagAdded),
                    |index| side(SidebarMsg::SettingsTagRemoved(index)),
                ),
                Space::new().height(SPACE_MD),
                label(t, "Description"),
                name_field(t, "Short description", &settings.description)
                    .on_input(|value| side(SidebarMsg::SettingsDescriptionChanged(value))),
                Space::new().height(SPACE_MD),
                label(t, "Documentation"),
                text_editor(&settings.docs_editor)
                    .placeholder("Markdown documentation…")
                    .on_action(|a| side(SidebarMsg::SettingsDocsChanged(a)))
                    .height(160.0)
                    .padding(SPACE_MD)
                    .style(move |_, s| editor_style(t, s)),
            ]
            .into()
        }
        SettingsTab::Vars => {
            let mut vars = column![
                row![
                    text("Variable")
                        .size(TEXT_SM)
                        .font(UI_FONT_MEDIUM)
                        .width(180.0),
                    text("Value").size(TEXT_SM).font(UI_FONT_MEDIUM),
                ]
                .spacing(SPACE_MD),
            ]
            .spacing(SPACE_XS);
            if let Some(collection) = collection {
                for (key, value) in &collection.variables {
                    vars = vars.push(
                        row![
                            text(key.clone()).size(TEXT_SM).font(MONO).width(180.0),
                            text(value.clone()).size(TEXT_SM).font(MONO),
                        ]
                        .spacing(SPACE_MD),
                    );
                }
                if collection.variables.is_empty() {
                    vars = vars.push(paragraph(t, "No collection variables yet."));
                }
            }
            vars.into()
        }
        other => paragraph(
            t,
            format!(
                "{} settings are edited per request or environment in this build; collection-level {} inheritance is not applied yet.",
                other.label(),
                other.label().to_lowercase()
            ),
        ),
    };
    let body = row![
        container(tabs).width(190.0),
        container(scroll::vertical(t, content))
            .width(Length::Fill)
            .height(420.0),
    ]
    .spacing(SPACE_XL);
    Dialog {
        width: WIDE + 160.0,
        title: title(
            t,
            if settings.group_id.is_some() {
                "Folder"
            } else {
                "Collection"
            },
        ),
        subtitle: Some(paragraph(t, name.to_owned())),
        body: body.into(),
        footer: vec![
            cancel(t, "Close", side(SidebarMsg::SettingsClosed)),
            confirm(t, "Save", side(SidebarMsg::SettingsSaved)),
        ],
        dismiss: side(SidebarMsg::SettingsClosed),
    }
    .view(t)
}

fn editor_style(t: &Tokens, status: text_editor::Status) -> text_editor::Style {
    let focused = matches!(status, text_editor::Status::Focused { .. });
    text_editor::Style {
        background: iced::Background::Color(t.surface),
        border: iced::Border {
            color: field::field_border(t, Surface::Raised, focused),
            width: 1.0,
            radius: 6.0.into(),
        },
        placeholder: t.on_raised.text_muted,
        value: t.text,
        selection: field::selection(t),
    }
}

/// The app / JS file editor in the main area: Bruno's Code view, with
/// an app's Preview beside it.
pub(crate) fn file_editor_view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(editor) = &state.sidebar.file_editor else {
        return Space::new().into();
    };
    let is_app = editor.kind == nyawit_store::collection_folder::CollectionFileKind::App;
    let mut head = row![
        text(editor.name.clone())
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        if editor.dirty() {
            text("●").size(TEXT_SM).color(t.status.warning)
        } else {
            text("")
        },
        Space::new().width(Length::Fill),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if is_app {
        head = head
            .push(link_button(
                t,
                if editor.preview { "Code" } else { "● Code" },
                side(SidebarMsg::FilePreviewToggled(false)),
            ))
            .push(link_button(
                t,
                if editor.preview {
                    "● Preview"
                } else {
                    "Preview"
                },
                side(SidebarMsg::FilePreviewToggled(true)),
            ));
    }
    head = head
        .push(
            button_on(t, Surface::Canvas, "Save", Variant::Primary, Size::Regular)
                .on_press(side(SidebarMsg::FileSaved)),
        )
        .push(
            icon_button(t, icons::close(), IconSize::Medium)
                .on_press(side(SidebarMsg::FileEditorClosed)),
        );
    let body: Element<'_, Message> = if is_app && editor.preview {
        if editor.content.trim().is_empty() {
            column![
                Space::new().height(SPACE_XL),
                text("No app yet")
                    .size(TEXT_MD)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
                paragraph(
                    t,
                    "Add HTML/JS in the Code view and save to render a custom UI for this app.",
                ),
                Space::new().height(SPACE_MD),
                button_on(
                    t,
                    Surface::Canvas,
                    "Add app code",
                    Variant::Primary,
                    Size::Regular
                )
                .on_press(side(SidebarMsg::FilePreviewToggled(false))),
            ]
            .spacing(SPACE_XS)
            .into()
        } else {
            column![
                paragraph(
                    t,
                    "The preview renders in your browser (this build has no embedded web view).",
                ),
                Space::new().height(SPACE_MD),
                button_on(
                    t,
                    Surface::Canvas,
                    "Preview in Browser",
                    Variant::Primary,
                    Size::Regular,
                )
                .on_press(side(SidebarMsg::FilePreviewInBrowser)),
            ]
            .into()
        }
    } else {
        text_editor(&editor.editor)
            .placeholder(if is_app {
                "<h1>Hello</h1>"
            } else {
                "// script"
            })
            .on_action(|a| side(SidebarMsg::FileContentChanged(a)))
            .height(Length::Fill)
            .padding(SPACE_MD)
            .font(MONO)
            .size(TEXT_MD)
            .line_height(line(LINE_MD))
            .style(move |_, s| editor_style(t, s))
            .into()
    };
    container(
        column![head, Space::new().height(SPACE_MD), body]
            .padding(Padding {
                top: SPACE_LG,
                right: SPACE_XL,
                bottom: SPACE_LG,
                left: SPACE_XL,
            })
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub(crate) fn collection_modal(state: &AppState) -> Option<Element<'_, Message>> {
    let sidebar = &state.sidebar;
    if sidebar.create_collection.is_some() {
        Some(create_collection_dialog(state))
    } else if sidebar.new_file.is_some() {
        Some(new_file_dialog(state))
    } else if sidebar.share_collection.is_some() {
        Some(share_dialog(state))
    } else if sidebar.remove_collection.is_some() {
        Some(remove_collection_dialog(state))
    } else if sidebar.move_workspace.is_some() {
        Some(move_workspace_dialog(state))
    } else if sidebar.info_dialog.is_some() {
        Some(info_dialog(state))
    } else if sidebar.openapi_dialog.is_some() {
        Some(openapi_dialog(state))
    } else if sidebar.collection_settings.is_some() {
        Some(collection_settings_dialog(state))
    } else {
        None
    }
}

const _: f32 = CONTROL_LG;
