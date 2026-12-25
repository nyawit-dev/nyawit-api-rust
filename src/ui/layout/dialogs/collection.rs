//! Bruno's collection dialogs: Create/Clone Collection, New
//! App/Script/Folder, Share, Remove, Move into Workspace, Info,
//! Connect to OpenAPI Spec, and the collection Settings view.

use iced::widget::{Space, column, container, row, text, text_editor};
use iced::{Alignment, Element, Length, Padding};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{Message, SidebarMsg};
use crate::state::sidebar::{
    NewFileKind, SettingsRowKind, SettingsTab, ShareFormat, ShareTab,
    create_collection_folder_input_id, create_collection_name_input_id,
};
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
    translated_label(t, crate::i18n::tr_owned(s))
}

fn link_button(t: &'static Tokens, s: &str, msg: Message) -> Element<'static, Message> {
    button_on(
        t,
        Surface::Raised,
        crate::i18n::tr_owned(s),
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
            .id(create_collection_name_input_id())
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
    // Always shown, even before a name is typed: appearing on the
    // first keystroke grew the dialog and moved the footer buttons
    // under the user's cursor.
    body = body
        .push(Space::new().height(SPACE_LG))
        .push(label(t, "Folder Name"));
    if dialog.folder_editing {
        body = body.push(
            name_field(t, "", &dialog.folder_name)
                .id(create_collection_folder_input_id())
                .on_input(|s| side(SidebarMsg::CreateCollectionFolderNameChanged(s)))
                .on_submit(side(SidebarMsg::CreateCollectionConfirmed)),
        );
    } else {
        let folder = if dialog.folder_name.trim().is_empty() {
            "\u{2014}".to_owned()
        } else {
            dialog.folder_name.clone()
        };
        body = body.push(
            row![
                icons::example().size(SPACE_LG).color(t.status.warning),
                text(folder)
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
                crate::i18n::tr_format(
                    "Creates a standalone app file in collection \"{collection}\".",
                    &[("collection", collection.to_owned())],
                ),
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
            format!("● {}", crate::i18n::tr_owned(name))
        } else {
            crate::i18n::tr_owned(name)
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
                    &format!(
                        "{mark}{}  {}",
                        crate::i18n::tr_owned(name),
                        crate::i18n::tr_owned(badge)
                    ),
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
                    &format!("{mark}{}", crate::i18n::tr_owned(name)),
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
            crate::i18n::tr_format(
                "Are you sure you want to close the collection \"{name}\" in Nyawit API?",
                &[("name", remove.name.clone())],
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
            crate::i18n::tr_format(
                "Move \"{name}\" into the \"{workspace}\" workspace?",
                &[
                    ("name", mv.name.clone()),
                    ("workspace", mv.workspace_name.clone())
                ],
            ),
        ),
        Space::new().height(SPACE_MD),
        text(crate::i18n::tr_format(
            "From: {path}",
            &[("path", mv.path.display().to_string())]
        ))
        .size(TEXT_SM)
        .font(MONO)
        .color(t.on_raised.text_muted),
        text(crate::i18n::tr_format(
            "Destination: {path}",
            &[("path", mv.destination.display().to_string())]
        ))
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

fn settings_field<'a>(
    t: &'static Tokens,
    label_text: &str,
    placeholder: &str,
    value: &'a str,
    field: &'static str,
) -> Element<'a, Message> {
    column![
        label(t, label_text),
        name_field(t, placeholder, value)
            .on_input(move |v| side(SidebarMsg::SettingsFieldChanged(field.to_owned(), v))),
        Space::new().height(SPACE_MD),
    ]
    .into()
}

fn row_editor<'a>(
    t: &'static Tokens,
    kind: SettingsRowKind,
    rows: Vec<Vec<&'a str>>,
    placeholders: &[&str],
    enabled: Option<Vec<bool>>,
    add_label: String,
) -> Element<'a, Message> {
    let mut body = column![].spacing(SPACE_XS);
    for (index, parts) in rows.iter().enumerate() {
        let mut line = row![].spacing(SPACE_MD).align_y(Alignment::Center);
        if let Some(flags) = &enabled {
            let on = flags.get(index).copied().unwrap_or(true);
            line = line.push(link_button(
                t,
                if on { "●" } else { "○" },
                side(SidebarMsg::SettingsRowToggled(kind, index)),
            ));
        }
        for (part, value) in parts.iter().enumerate() {
            let placeholder = placeholders.get(part).copied().unwrap_or("");
            line = line.push(
                name_field(t, placeholder, value)
                    .on_input(move |v| side(SidebarMsg::SettingsRowChanged(kind, index, part, v)))
                    .width(Length::Fill),
            );
        }
        line = line.push(link_button(
            t,
            "×",
            side(SidebarMsg::SettingsRowRemoved(kind, index)),
        ));
        body = body.push(line);
    }
    body.push(link_button(
        t,
        &add_label,
        side(SidebarMsg::SettingsRowAdded(kind)),
    ))
    .into()
}

fn choice_row<'a>(
    t: &'static Tokens,
    options: &[(&str, &str)],
    current: &str,
    field: &'static str,
) -> Element<'a, Message> {
    let mut line = row![].spacing(SPACE_XS);
    for (value, text_label) in options {
        let mark = if *value == current { "● " } else { "" };
        line = line.push(link_button(
            t,
            &format!("{mark}{}", crate::i18n::tr_owned(text_label)),
            side(SidebarMsg::SettingsFieldChanged(
                field.to_owned(),
                (*value).to_owned(),
            )),
        ));
    }
    line.into()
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
            &format!("{mark}{}", crate::i18n::tr_owned(tab.label())),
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
                text(crate::i18n::tr("Not Set"))
                    .size(TEXT_MD)
                    .color(t.on_raised.text_muted),
                Space::new().height(SPACE_MD),
                text(crate::i18n::tr_format(
                    "Environments: {environments}    Requests: {requests}",
                    &[
                        ("environments", environments.to_string()),
                        ("requests", requests.to_string()),
                    ],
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
                    .placeholder(crate::i18n::tr("Markdown documentation…"))
                    .on_action(|a| side(SidebarMsg::SettingsDocsChanged(a)))
                    .height(160.0)
                    .padding(SPACE_MD)
                    .style(move |_, s| editor_style(t, s)),
            ]
            .into()
        }
        SettingsTab::Headers => column![
            paragraph(t, t!("collection.settings.headers_hint").to_string()),
            Space::new().height(SPACE_MD),
            row_editor(
                t,
                SettingsRowKind::Headers,
                settings
                    .defaults
                    .headers
                    .iter()
                    .map(|h| vec![h.key.as_str(), h.value.as_str()])
                    .collect(),
                &["Header", "Value"],
                Some(
                    settings
                        .defaults
                        .headers
                        .iter()
                        .map(|h| h.enabled)
                        .collect()
                ),
                t!("collection.settings.add_header").to_string(),
            ),
        ]
        .into(),
        SettingsTab::Vars => column![
            paragraph(t, t!("collection.settings.vars_hint").to_string()),
            Space::new().height(SPACE_MD),
            row_editor(
                t,
                SettingsRowKind::Vars,
                settings
                    .var_rows
                    .iter()
                    .map(|(n, v, d)| vec![n.as_str(), v.as_str(), d.as_str()])
                    .collect(),
                &["Variable", "Value", "Description"],
                None,
                t!("collection.settings.add_variable").to_string(),
            ),
        ]
        .into(),
        SettingsTab::Auth => {
            use nyawit_core::domain::request::AuthType;
            let auth = &settings.defaults.auth;
            let kinds: [(&str, &str); 11] = [
                ("none", "None"),
                ("bearer", "Bearer"),
                ("basic", "Basic"),
                ("apikey", "API Key"),
                ("oauth2", "OAuth 2.0"),
                ("digest", "Digest"),
                ("ntlm", "NTLM"),
                ("awsv4", "AWS SigV4"),
                ("oauth1", "OAuth 1.0"),
                ("jwt", "JWT"),
                ("cookie", "Cookie"),
            ];
            let current = match auth.auth_type {
                AuthType::None => "none",
                AuthType::Bearer => "bearer",
                AuthType::Basic => "basic",
                AuthType::ApiKey => "apikey",
                AuthType::OAuth2 => "oauth2",
                AuthType::Digest => "digest",
                AuthType::Ntlm => "ntlm",
                AuthType::AwsV4 => "awsv4",
                AuthType::OAuth1 => "oauth1",
                AuthType::JwtUser => "jwt",
                AuthType::Cookie => "cookie",
            };
            let mut picker = row![].spacing(SPACE_XS);
            for (value, text_label) in kinds {
                let mark = if value == current { "● " } else { "" };
                picker = picker.push(link_button(
                    t,
                    &format!("{mark}{}", crate::i18n::tr_owned(text_label)),
                    side(SidebarMsg::SettingsAuthTypeChanged(value.to_owned())),
                ));
            }
            let mut body = column![
                paragraph(t, t!("collection.settings.auth_hint").to_string()),
                Space::new().height(SPACE_MD),
                picker,
                Space::new().height(SPACE_LG),
            ];
            let fields: Vec<(&str, &str, &str, &'static str)> = match auth.auth_type {
                AuthType::None => Vec::new(),
                AuthType::Bearer => {
                    vec![("Token", "{{token}}", &auth.bearer_token, "bearer_token")]
                }
                AuthType::Basic => vec![
                    ("Username", "", &auth.basic_user, "basic_user"),
                    ("Password", "{{password}}", &auth.basic_pass, "basic_pass"),
                ],
                AuthType::ApiKey => vec![
                    ("Key", "X-Api-Key", &auth.api_key_name, "api_key_name"),
                    ("Value", "{{apiKey}}", &auth.api_key_value, "api_key_value"),
                ],
                AuthType::Cookie => vec![(
                    "Cookies",
                    "session={{session}}",
                    &auth.cookie_string,
                    "cookie_string",
                )],
                AuthType::JwtUser => vec![
                    ("Secret", "{{jwtSecret}}", &auth.jwt_secret, "jwt_secret"),
                    ("Subject", "", &auth.jwt_subject, "jwt_subject"),
                    ("Algorithm", "HS256", &auth.jwt_algo, "jwt_algo"),
                ],
                AuthType::OAuth2 => vec![
                    (
                        "Token URL",
                        "https://…/oauth/token",
                        &auth.oauth_token_url,
                        "oauth_token_url",
                    ),
                    (
                        "Authorization URL",
                        "https://…/oauth/authorize",
                        &auth.oauth_auth_url,
                        "oauth_auth_url",
                    ),
                    ("Client ID", "", &auth.oauth_client_id, "oauth_client_id"),
                    (
                        "Client Secret",
                        "{{clientSecret}}",
                        &auth.oauth_client_secret,
                        "oauth_client_secret",
                    ),
                    ("Scopes", "", &auth.oauth_scopes, "oauth_scopes"),
                    (
                        "Grant",
                        "client_credentials",
                        &auth.oauth_grant,
                        "oauth_grant",
                    ),
                    (
                        "Access Token",
                        "{{accessToken}}",
                        &auth.oauth_access_token,
                        "oauth_access_token",
                    ),
                    (
                        "Refresh Token",
                        "{{refreshToken}}",
                        &auth.oauth_refresh_token,
                        "oauth_refresh_token",
                    ),
                ],
                AuthType::Digest => vec![
                    ("Username", "", &auth.digest_user, "digest_user"),
                    ("Password", "{{password}}", &auth.digest_pass, "digest_pass"),
                ],
                AuthType::Ntlm => vec![
                    ("Username", "", &auth.ntlm_user, "ntlm_user"),
                    ("Password", "{{password}}", &auth.ntlm_pass, "ntlm_pass"),
                    ("Domain", "", &auth.ntlm_domain, "ntlm_domain"),
                ],
                AuthType::AwsV4 => vec![
                    (
                        "Access Key ID",
                        "",
                        &auth.aws_access_key_id,
                        "aws_access_key_id",
                    ),
                    (
                        "Secret Access Key",
                        "{{awsSecret}}",
                        &auth.aws_secret_access_key,
                        "aws_secret_access_key",
                    ),
                    (
                        "Session Token",
                        "",
                        &auth.aws_session_token,
                        "aws_session_token",
                    ),
                    ("Service", "execute-api", &auth.aws_service, "aws_service"),
                    ("Region", "us-east-1", &auth.aws_region, "aws_region"),
                    ("Profile", "", &auth.aws_profile_name, "aws_profile_name"),
                ],
                AuthType::OAuth1 => vec![
                    (
                        "Consumer Key",
                        "",
                        &auth.oauth1_consumer_key,
                        "oauth1_consumer_key",
                    ),
                    (
                        "Consumer Secret",
                        "{{consumerSecret}}",
                        &auth.oauth1_consumer_secret,
                        "oauth1_consumer_secret",
                    ),
                    (
                        "Access Token",
                        "",
                        &auth.oauth1_access_token,
                        "oauth1_access_token",
                    ),
                    (
                        "Access Token Secret",
                        "{{tokenSecret}}",
                        &auth.oauth1_access_token_secret,
                        "oauth1_access_token_secret",
                    ),
                    (
                        "Callback URL",
                        "",
                        &auth.oauth1_callback_url,
                        "oauth1_callback_url",
                    ),
                    (
                        "Signature Method",
                        "HMAC-SHA1",
                        &auth.oauth1_signature_method,
                        "oauth1_signature_method",
                    ),
                ],
            };
            for (label_text, placeholder, value, field) in fields {
                body = body.push(settings_field(t, label_text, placeholder, value, field));
            }
            if auth.auth_type == AuthType::ApiKey {
                body = body.push(label(t, "Placement")).push(choice_row(
                    t,
                    &[("header", "Header"), ("query", "Query")],
                    match auth.api_key_location {
                        nyawit_core::domain::request::ApiKeyLocation::Query => "query",
                        nyawit_core::domain::request::ApiKeyLocation::Header => "header",
                    },
                    "api_key_location",
                ));
            }
            body.into()
        }
        SettingsTab::Script => column![
            paragraph(t, t!("collection.settings.script_hint").to_string()),
            Space::new().height(SPACE_MD),
            label(t, "Pre-request"),
            text_editor(&settings.pre_editor)
                .placeholder("// runs before every request")
                .on_action(|a| side(SidebarMsg::SettingsScriptChanged(false, a)))
                .height(180.0)
                .padding(SPACE_MD)
                .font(MONO)
                .style(move |_, s| editor_style(t, s)),
        ]
        .into(),
        SettingsTab::Tests => column![
            paragraph(t, t!("collection.settings.tests_hint").to_string()),
            Space::new().height(SPACE_MD),
            label(t, "Test script"),
            text_editor(&settings.test_editor)
                .placeholder("test('status is 200', () => expect(res.status).to.equal(200));")
                .on_action(|a| side(SidebarMsg::SettingsScriptChanged(true, a)))
                .height(150.0)
                .padding(SPACE_MD)
                .font(MONO)
                .style(move |_, s| editor_style(t, s)),
            Space::new().height(SPACE_LG),
            label(t, "Assertions"),
            row_editor(
                t,
                SettingsRowKind::Assertions,
                settings
                    .defaults
                    .assertions
                    .iter()
                    .map(|a| vec![a.expression.as_str(), a.operator.as_str(), a.value.as_str()])
                    .collect(),
                &["res.status", "eq", "200"],
                Some(
                    settings
                        .defaults
                        .assertions
                        .iter()
                        .map(|a| a.enabled)
                        .collect()
                ),
                t!("collection.settings.add_assertion").to_string(),
            ),
        ]
        .into(),
        SettingsTab::Presets => column![
            paragraph(t, t!("collection.settings.presets_hint").to_string()),
            Space::new().height(SPACE_MD),
            label(t, "Method"),
            choice_row(
                t,
                &[
                    ("", "Default"),
                    ("GET", "GET"),
                    ("POST", "POST"),
                    ("PUT", "PUT"),
                    ("PATCH", "PATCH"),
                    ("DELETE", "DELETE")
                ],
                &settings.defaults.preset_method,
                "preset_method",
            ),
            Space::new().height(SPACE_MD),
            settings_field(
                t,
                "URL",
                "{{baseUrl}}/",
                &settings.defaults.preset_url,
                "preset_url"
            ),
            label(t, "Body type"),
            choice_row(
                t,
                &[
                    ("", "Default"),
                    ("json", "JSON"),
                    ("text", "Text"),
                    ("form-data", "Form"),
                    ("graphql", "GraphQL")
                ],
                &settings.defaults.preset_body_type,
                "preset_body_type",
            ),
        ]
        .into(),
        SettingsTab::Proxy => column![
            paragraph(t, t!("collection.settings.proxy_hint").to_string()),
            Space::new().height(SPACE_MD),
            choice_row(
                t,
                &[
                    ("", "Inherit"),
                    ("direct", "Direct"),
                    ("proxy", "Proxy"),
                    ("pac", "PAC")
                ],
                &settings.defaults.proxy_mode,
                "proxy_mode",
            ),
            Space::new().height(SPACE_MD),
            settings_field(
                t,
                if settings.defaults.proxy_mode == "pac" {
                    "PAC URL"
                } else {
                    "Proxy URL"
                },
                "http://proxy.corp:8080",
                &settings.defaults.proxy_url,
                "proxy_url",
            ),
            settings_field(
                t,
                "No proxy",
                "localhost,*.corp",
                &settings.defaults.proxy_no_proxy,
                "proxy_no_proxy"
            ),
        ]
        .into(),
        SettingsTab::ClientCertificates => column![
            paragraph(t, t!("collection.settings.certs_hint").to_string()),
            Space::new().height(SPACE_MD),
            settings_field(
                t,
                "Client certificate (PEM)",
                "certs/client.pem",
                &settings.defaults.client_cert_path,
                "client_cert_path"
            ),
            settings_field(
                t,
                "Client key (PEM)",
                "certs/client.key",
                &settings.defaults.client_key_path,
                "client_key_path"
            ),
            settings_field(
                t,
                "CA certificate (PEM)",
                "certs/ca.pem",
                &settings.defaults.ca_cert_path,
                "ca_cert_path"
            ),
        ]
        .into(),
        SettingsTab::Secrets => column![
            paragraph(t, t!("collection.settings.secrets_hint").to_string()),
            Space::new().height(SPACE_MD),
            row_editor(
                t,
                SettingsRowKind::Secrets,
                settings
                    .secret_rows
                    .iter()
                    .map(|(n, v)| vec![n.as_str(), v.as_str()])
                    .collect(),
                &["Variable", "Value (stored locally only)"],
                None,
                t!("collection.settings.add_secret").to_string(),
            ),
        ]
        .into(),
        SettingsTab::Protobuf => column![
            paragraph(t, t!("collection.settings.protobuf_hint").to_string()),
            Space::new().height(SPACE_MD),
            label(t, "Proto files"),
            row_editor(
                t,
                SettingsRowKind::ProtoFiles,
                settings
                    .defaults
                    .proto_files
                    .iter()
                    .map(|f| vec![f.as_str()])
                    .collect(),
                &["proto/greeter.proto"],
                None,
                t!("collection.settings.add_proto").to_string(),
            ),
            Space::new().height(SPACE_LG),
            label(t, "Import directories"),
            row_editor(
                t,
                SettingsRowKind::ProtoDirs,
                settings
                    .defaults
                    .proto_import_dirs
                    .iter()
                    .map(|d| vec![d.as_str()])
                    .collect(),
                &["proto/"],
                None,
                t!("collection.settings.add_proto_dir").to_string(),
            ),
        ]
        .into(),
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
                text(crate::i18n::tr("No app yet"))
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
