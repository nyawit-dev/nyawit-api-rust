//! The app's dialogs on one raised shell: title row, body, right-aligned
//! footer. Esc and a click on the scrim dismiss them.

use iced::widget::{Space, checkbox, column, container, pick_list, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{
    AppMsg, ClashChoice, GitMsg, ImportMsg, Message, RequestMsg, ResponseMsg, SidebarMsg, UrlMsg,
};
use crate::state::sidebar::Clash;
use crate::ui::components::Surface;
use crate::ui::components::button::{Size, Variant, button_on, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::kbd::{KeyCap, kbd};
use crate::ui::components::menu::panel_style;
use crate::ui::components::{scroll, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, HAIRLINE, ICON_MD, LINE_LG, LINE_MD, LINE_SM, MONO, RADIUS_SM, SPACE_2XL, SPACE_LG,
    SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT_MEDIUM, line,
};

mod bru_migration;
mod collab;
pub(crate) mod collection;
mod locations;
mod runner;
mod scenario;
mod source;
mod tools;
mod workspaces;

pub(super) use bru_migration::bru_migration_dialog;
pub(super) use collab::collab_dialog;
pub(super) use locations::{folder_dialog, save_dialog};
pub(super) use source::refresh_dialog;
pub(super) use tools::tools_dialog;
pub(super) use workspaces::workspace_dialog;

const NARROW: f32 = 420.0;
const MEDIUM: f32 = 480.0;
const WIDE: f32 = 560.0;
const COMMAND_HEIGHT: f32 = 320.0;
const CODEGEN_WIDTH: f32 = 800.0;
const OPTION_ROW: f32 = 52.0;
/// The free height above and below a dialog, 11 to 17: the mockup's Save
/// dialog sits 176 px down a 900 px window.
const ABOVE: u16 = 11;
const BELOW: u16 = 17;

/// The shared dialog shell.
struct Dialog<'a> {
    width: f32,
    title: Element<'a, Message>,
    subtitle: Option<Element<'a, Message>>,
    body: Element<'a, Message>,
    footer: Vec<Element<'a, Message>>,
    dismiss: Message,
}

impl<'a> Dialog<'a> {
    fn view(self, t: &'a Tokens) -> Element<'a, Message> {
        let close = icon_button(t, icons::close(), IconSize::Medium).on_press(self.dismiss.clone());
        let mut head = column![
            row![
                self.title,
                Space::new().width(Length::Fill),
                tooltip::tooltip(
                    t,
                    close,
                    t!("dialog.close").to_string(),
                    crate::ui::settings::shortcuts::active_display("close_dialog")
                )
            ]
            .align_y(Alignment::Center)
        ];
        if let Some(subtitle) = self.subtitle {
            head = head.push(subtitle);
        }
        let mut content = column![head, Space::new().height(SPACE_XL), self.body];
        if !self.footer.is_empty() {
            content = content.push(Space::new().height(SPACE_2XL)).push(
                row![Space::new().width(Length::Fill)]
                    .extend(self.footer)
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
            );
        }
        // Clamp to the viewport: a fixed 800 px codegen dialog must
        // shrink inside a narrow window, not overflow it. The row
        // below pads the card off the window edges.
        let card = container(content)
            .width(Length::Fill)
            .max_width(self.width)
            .padding(Padding {
                top: SPACE_XL + SPACE_XS + HAIRLINE,
                right: SPACE_2XL + HAIRLINE,
                bottom: SPACE_2XL + HAIRLINE,
                left: SPACE_2XL + HAIRLINE,
            })
            .style(move |_| panel_style(t));
        crate::ui::widgets::overlay::modal_layer(card, self.dismiss, move |card| {
            container(column![
                Space::new().height(Length::FillPortion(ABOVE)),
                row![
                    Space::new().width(Length::Fill),
                    container(card).padding([0.0, SPACE_XL]),
                    Space::new().width(Length::Fill)
                ],
                Space::new().height(Length::FillPortion(BELOW)),
            ])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.scrim)),
                ..Default::default()
            })
            .into()
        })
    }
}

fn title<'a>(t: &'a Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(crate::i18n::tr_owned(&s.into()))
        .size(TEXT_XL)
        .line_height(line(LINE_LG))
        .font(UI_FONT_MEDIUM)
        .color(t.text)
        .into()
}

fn paragraph<'a>(t: &'a Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(crate::i18n::tr_owned(&s.into()))
        .size(TEXT_MD)
        .line_height(line(LINE_MD))
        .color(t.on_raised.text_muted)
        .into()
}

// (The former `label` helper here was removed when every caller moved to
// the localized `translated_label` in `locations.rs`.)

/// A line of small text under a field: a hint, or what went wrong.
fn note<'a>(s: impl Into<String>, color: Color) -> Element<'a, Message> {
    container(
        text(crate::i18n::tr_owned(&s.into()))
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .color(color),
    )
    .padding(Padding {
        top: SPACE_XS + 2.0,
        ..Padding::ZERO
    })
    .into()
}

fn cancel<'a>(t: &'a Tokens, label: impl Into<String>, message: Message) -> Element<'a, Message> {
    button_on(t, Surface::Raised, label, Variant::Secondary, Size::Large)
        .on_press(message)
        .into()
}

/// The primary action; disabled while `message` is `None`.
fn confirm<'a>(
    t: &'a Tokens,
    label: impl Into<String>,
    message: impl Into<Option<Message>>,
) -> Element<'a, Message> {
    button_on(t, Surface::Raised, label, Variant::Primary, Size::Large)
        .on_press_maybe(message.into())
        .into()
}

/// The confirming action of a destructive dialog.
fn danger<'a>(t: &'a Tokens, label: impl Into<String>, message: Message) -> Element<'a, Message> {
    button_on(t, Surface::Raised, label, Variant::Danger, Size::Large)
        .on_press(message)
        .into()
}

fn panel<'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, Message>>,
) -> container::Container<'a, Message> {
    container(content)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.on_raised.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
}

pub(super) fn export_dialog(state: &AppState) -> Element<'_, Message> {
    // The runner dialog rides this modal slot for rendering: its state
    // lives in `AppState::runner_dialog` and `RunnerMsg::Opened` sets
    // `export_dialog_collection` to its collection id so this branch is
    // reached. When it is open it wins over the export choices below,
    // which a runner dialog never sits under.
    if state.scenario_dialog.is_some() {
        return scenario::scenario_dialog(state);
    }
    if state.runner_dialog.is_some() {
        return runner::runner_dialog(state);
    }
    let t = state.tokens();
    let id = state.export_dialog_collection.clone().unwrap_or_default();
    let name = state
        .collections
        .iter()
        .find(|c| c.id == id)
        .map_or("", |c| c.name.as_str());
    let mut body = column![
        option(
            t,
            icons::export(),
            "Postman collection v2.1",
            t!("dialog.export_postman_desc").to_string(),
            None,
            Message::Import(ImportMsg::ExportCollection(id.clone())),
        ),
        option(
            t,
            icons::export(),
            "Bruno OpenCollection (.yml)",
            t!("dialog.export_bruno_yaml_desc").to_string(),
            None,
            Message::Import(ImportMsg::ExportCollectionBrunoYaml(id.clone())),
        ),
        option(
            t,
            icons::folder(),
            "Nyawit project folder",
            "Project tree, written into the folder you pick; matching files are overwritten",
            None,
            Message::Import(ImportMsg::ExportCollectionProject(id.clone())),
        ),
        option(
            t,
            icons::braces(),
            "Nyawit API YAML",
            t!("dialog.export_nyawit_desc").to_string(),
            None,
            Message::Import(ImportMsg::ExportCollectionNyawit(id.clone())),
        ),
    ];
    for (ext_id, ext_name) in state.active_exporter_choices() {
        body = body.push(option(
            t,
            icons::export(),
            format!("{ext_name} (ext)"),
            format!("Export via extension {ext_id}"),
            None,
            Message::Import(ImportMsg::ExportWithExtension {
                collection_id: id.clone(),
                extension_id: ext_id,
            }),
        ));
    }
    let body = body
        .push(Space::new().height(SPACE_XL))
        .push(crate::ui::settings::setting_row(
            t,
            t!("dialog.include_secrets").to_string(),
            t!("dialog.include_secrets_desc").to_string(),
            crate::ui::settings::switch(
                t,
                state.sidebar.export_include_secrets,
                Message::Import(ImportMsg::ExportIncludeSecretsToggled),
            ),
        ));
    Dialog {
        width: MEDIUM,
        title: title(t, format!("Export “{name}”")),
        subtitle: Some(paragraph(t, t!("dialog.export_subtitle").to_string())),
        body: body.into(),
        footer: vec![cancel(
            t,
            t!("dialog.cancel").to_string(),
            Message::Import(ImportMsg::CloseExportDialog),
        )],
        dismiss: Message::Import(ImportMsg::CloseExportDialog),
    }
    .view(t)
}

/// One choice in a dialog: an icon tile, a title and a line of detail.
fn option<'a>(
    t: &'a Tokens,
    icon: icons::Icon,
    title: impl text::IntoFragment<'a>,
    detail: impl text::IntoFragment<'a>,
    keys: Option<String>,
    on_press: Message,
) -> Element<'a, Message> {
    let tile = container(icon.size(ICON_MD).color(t.accent_text))
        .center_x(CONTROL_LG)
        .center_y(CONTROL_LG)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.on_raised.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });
    let mut content = row![
        tile,
        column![
            text(title).size(TEXT_MD).font(UI_FONT_MEDIUM).color(t.text),
            text(detail).size(TEXT_SM).color(t.on_raised.text_muted),
        ]
        .width(Length::Fill),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    if let Some(keys) = keys {
        content = content.push(kbd(t, KeyCap::Owned(keys), Surface::Raised));
    }
    iced::widget::button(container(content).center_y(Length::Fill))
        .on_press(on_press)
        .width(Length::Fill)
        .height(OPTION_ROW)
        .padding([0.0, SPACE_MD])
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: matches!(status, Status::Hovered | Status::Pressed)
                    .then_some(Background::Color(t.on_raised.hover)),
                text_color: t.text,
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .into()
}

pub(super) fn collection_location_dialog(state: &AppState) -> Element<'_, Message> {
    use crate::state::sidebar::CollectionLocationKind;
    let t = state.tokens();
    let Some(loc) = &state.sidebar.collection_location else {
        return Space::new().into();
    };
    let kind_label = match loc.kind {
        CollectionLocationKind::InsideWorkspace => {
            t!("dialog.collection_location_inside").to_string()
        }
        CollectionLocationKind::ExternalFolder => {
            t!("dialog.collection_location_external").to_string()
        }
    };
    let path_text = loc.path.display().to_string();
    let body = panel(
        t,
        container(text(path_text).font(MONO).size(TEXT_SM).color(t.text))
            .padding([SPACE_MD + 2.0, SPACE_LG])
            .width(Length::Fill),
    );
    let copy = button_with_icon(
        t,
        icons::copy(),
        t!("dialog.copy").to_string(),
        Variant::Secondary,
        Size::Large,
    )
    .on_press(Message::Sidebar(SidebarMsg::CopyCollectionLocation));
    let open = button_with_icon(
        t,
        icons::folder(),
        t!("dialog.open_folder").to_string(),
        Variant::Primary,
        Size::Large,
    )
    .on_press(Message::Sidebar(SidebarMsg::OpenCollectionLocationFolder));
    Dialog {
        width: MEDIUM,
        title: title(t, t!("dialog.collection_location_title").to_string()),
        subtitle: Some(paragraph(t, format!("{} · {kind_label}", loc.name))),
        body: body.into(),
        footer: vec![
            cancel(
                t,
                t!("dialog.close").to_string(),
                Message::Sidebar(SidebarMsg::CloseCollectionLocation),
            ),
            copy.into(),
            open.into(),
        ],
        dismiss: Message::Sidebar(SidebarMsg::CloseCollectionLocation),
    }
    .view(t)
}

pub(super) fn close_confirm_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    Dialog {
        width: NARROW,
        title: title(t, t!("dialog.discard_title").to_string()),
        subtitle: None,
        body: paragraph(t, t!("dialog.discard_body").to_string()),
        footer: vec![
            confirm(
                t,
                t!("dialog.save").to_string(),
                Message::Request(RequestMsg::SaveAndCloseTab),
            ),
            cancel(
                t,
                t!("dialog.cancel").to_string(),
                Message::Request(RequestMsg::CancelCloseTab),
            ),
            danger(
                t,
                t!("dialog.discard_changes").to_string(),
                Message::Request(RequestMsg::ConfirmCloseTab),
            ),
        ],
        dismiss: Message::Request(RequestMsg::CancelCloseTab),
    }
    .view(t)
}

/// Quitting with several dirty tabs: Save all / Discard all / Cancel,
/// as Bruno prompts when several requests are unsaved.
pub(super) fn quit_confirm_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    Dialog {
        width: NARROW,
        title: title(t, t!("dialog.quit_title").to_string()),
        subtitle: None,
        body: paragraph(t, t!("dialog.quit_body").to_string()),
        footer: vec![
            confirm(
                t,
                t!("dialog.save_all").to_string(),
                Message::App(AppMsg::QuitSaveAll),
            ),
            cancel(
                t,
                t!("dialog.cancel").to_string(),
                Message::App(AppMsg::QuitCancel),
            ),
            danger(
                t,
                t!("dialog.discard_all").to_string(),
                Message::App(AppMsg::QuitDiscardAll),
            ),
        ],
        dismiss: Message::App(AppMsg::QuitCancel),
    }
    .view(t)
}

pub(super) fn delete_confirm_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(pending) = &state.sidebar.confirm_delete else {
        return Space::new().into();
    };
    let side = Message::Sidebar;
    Dialog {
        width: NARROW,
        title: title(t, pending.question()),
        subtitle: None,
        body: paragraph(t, t!("dialog.delete_body").to_string()),
        footer: vec![
            cancel(
                t,
                t!("dialog.cancel").to_string(),
                side(SidebarMsg::DeleteCancelled),
            ),
            danger(
                t,
                t!("dialog.delete").to_string(),
                side(SidebarMsg::DeleteConfirmed),
            ),
        ],
        dismiss: side(SidebarMsg::DeleteCancelled),
    }
    .view(t)
}

pub(super) fn import_clash_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(pending) = &state.sidebar.import_clash else {
        return Space::new().into();
    };
    let answer = |choice| Message::Import(ImportMsg::ClashResolved(choice));
    let incoming = &pending.collection.collection.name;
    let copy = button_on(
        t,
        Surface::Raised,
        t!("dialog.import_as_copy").to_string(),
        Variant::Secondary,
        Size::Large,
    )
    .on_press(answer(ClashChoice::Copy));
    let (heading, body, mut footer): (String, String, Vec<Element<'_, Message>>) = match &pending
        .clash
    {
        Clash::Replaces { name, requests } => (
            format!("Replace '{name}'?"),
            format!(
                "'{incoming}' is a collection already here, holding {requests} request{}. Replace it, or import a copy with new ids and keep both.",
                if *requests == 1 { "" } else { "s" }
            ),
            vec![copy.into()],
        ),
    };
    footer.insert(
        0,
        cancel(t, t!("dialog.skip").to_string(), answer(ClashChoice::Skip)),
    );
    footer.push(match &pending.clash {
        Clash::Replaces { name, .. } => button_on(
            t,
            Surface::Raised,
            format!("Replace '{name}'"),
            Variant::Primary,
            Size::Large,
        )
        .on_press(answer(ClashChoice::Replace))
        .into(),
    });
    Dialog {
        width: WIDE,
        title: title(t, heading),
        subtitle: None,
        body: paragraph(t, body),
        footer,
        dismiss: answer(ClashChoice::Skip),
    }
    .view(t)
}

pub(super) fn restore_confirm_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let id = state.git_restore_confirm.clone().unwrap_or_default();
    let short: String = id.chars().take(7).collect();
    let heading = row![
        title(t, t!("dialog.restore_commit_prefix").to_string()),
        text(short).size(TEXT_XL).font(MONO).color(t.accent_text),
        title(t, "?"),
    ]
    .align_y(Alignment::Center);
    Dialog {
        width: NARROW,
        title: heading.into(),
        subtitle: None,
        body: paragraph(t, t!("dialog.restore_body").to_string()),
        footer: vec![
            cancel(
                t,
                t!("dialog.cancel").to_string(),
                Message::Git(GitMsg::CancelRestore),
            ),
            danger(
                t,
                t!("dialog.restore").to_string(),
                Message::Git(GitMsg::RestoreCommit(id)),
            ),
        ],
        dismiss: Message::Git(GitMsg::CancelRestore),
    }
    .view(t)
}

/// Bruno's Generate Code dialog: a language picker with variant
/// pills, the Interpolate Variables checkbox, and the snippet with a
/// copy button. No footer; the X (or Esc) closes it.
pub(super) fn codegen_modal(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.codegen_dialog else {
        return Space::new().into();
    };
    let command = dialog.command.as_str();
    // A plain text view shapes everything it shows: a huge export gets a
    // capped preview, while Copy still takes the whole snippet.
    let head = crate::services::format::head_capped(command, crate::consts::EXPORT_PREVIEW_BYTES);
    let ext_choices = state.active_codegen_choices();
    let mut languages: Vec<String> = nyawit_formats::codegen::CodeTarget::languages()
        .into_iter()
        .map(|(name, _)| name.to_owned())
        .collect();
    languages.extend(ext_choices.iter().map(|(_, label)| label.clone()));
    let selected_label = dialog
        .extension_id
        .as_deref()
        .and_then(|id| {
            ext_choices
                .iter()
                .find(|(choice_id, _)| choice_id == id)
                .map(|(_, label)| label.clone())
        })
        .unwrap_or_else(|| dialog.target.language().to_owned());
    let picker = pick_list(languages, Some(selected_label), |language: String| {
        Message::Request(RequestMsg::CodegenLanguageChanged(language))
    })
    .text_size(TEXT_SM)
    .padding([5, 10])
    .style(crate::ui::styles::pick_list)
    .width(180);
    let mut controls = row![picker].spacing(SPACE_MD).align_y(Alignment::Center);
    // Variant pills, only for built-in languages with more than one client.
    let variants = if dialog.extension_id.is_some() {
        &[][..]
    } else {
        nyawit_formats::codegen::CodeTarget::languages()
            .into_iter()
            .find(|(name, _)| *name == dialog.target.language())
            .map_or(&[][..], |(_, targets)| targets)
    };
    if variants.len() > 1 {
        for target in variants {
            let active = *target == dialog.target;
            let pill = button_on(
                t,
                Surface::Raised,
                target.variant(),
                if active {
                    Variant::Secondary
                } else {
                    Variant::Ghost
                },
                Size::Regular,
            )
            .on_press(Message::Request(RequestMsg::CodegenTargetChanged(*target)));
            controls = controls.push(pill);
        }
    }
    let interpolate = checkbox(!state.chrome.curl_keep_variables)
        .label(crate::i18n::tr("Interpolate Variables"))
        .on_toggle(|_| Message::Request(RequestMsg::CurlKeepVariablesToggled))
        .size(14)
        .spacing(SPACE_MD)
        .text_size(TEXT_SM)
        .style(move |_, status| {
            use iced::widget::checkbox::Status;
            let checked = matches!(
                status,
                Status::Active { is_checked: true }
                    | Status::Hovered { is_checked: true }
                    | Status::Disabled { is_checked: true }
            );
            iced::widget::checkbox::Style {
                background: Background::Color(if checked {
                    crate::ui::components::button::BRUNO_ORANGE
                } else {
                    t.surface
                }),
                icon_color: Color::WHITE,
                border: Border {
                    color: if checked {
                        crate::ui::components::button::BRUNO_ORANGE
                    } else {
                        t.border_strong
                    },
                    width: if checked { 0.0 } else { HAIRLINE },
                    radius: crate::ui::theme::RADIUS_XS.into(),
                },
                text_color: Some(t.text),
            }
        });
    controls = controls
        .push(Space::new().width(Length::Fill))
        .push(interpolate);
    let copy = tooltip(
        t,
        icon_button(t, icons::copy(), IconSize::Medium)
            .on_press(Message::Request(RequestMsg::CopyCurlToClipboard)),
        "Copy".to_owned(),
        None,
    );
    let shown = scroll::both(
        t,
        container(text(head).font(MONO).size(TEXT_SM).color(t.text))
            .padding([SPACE_MD + 2.0, SPACE_LG]),
    )
    .width(Length::Fill)
    .height(COMMAND_HEIGHT);
    let mut body = column![controls, Space::new().height(SPACE_LG)];
    if head.len() < command.len() {
        body = body.push(
            text(format!(
                "Showing {} of {}; Copy takes the full snippet.",
                nyawit_core::text::human_size(head.len()),
                nyawit_core::text::human_size(command.len()),
            ))
            .size(TEXT_SM)
            .color(t.on_raised.status.warning),
        );
        body = body.push(Space::new().height(SPACE_MD));
    }
    body = body.push(panel(
        t,
        column![
            row![Space::new().width(Length::Fill), copy]
                .padding(Padding {
                    top: SPACE_XS,
                    right: SPACE_XS,
                    ..Padding::ZERO
                })
                .align_y(Alignment::Center),
            shown,
        ],
    ));
    Dialog {
        width: CODEGEN_WIDTH,
        title: title(t, dialog.title.clone()),
        subtitle: None,
        body: body.into(),
        footer: vec![],
        dismiss: Message::Request(RequestMsg::CloseCurlModal),
    }
    .view(t)
}

pub(super) fn import_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let close = Message::Request(RequestMsg::CloseImportDialog);
    let mut footer = vec![cancel(t, t!("dialog.cancel").to_string(), close.clone())];
    let body: Element<'_, Message> = if state.importing {
        container(paragraph(t, t!("dialog.import_reading").to_string()))
            .height(OPTION_ROW)
            .center_y(OPTION_ROW)
            .into()
    } else {
        let form = &state.url_import;
        let fetch = (!form.url.trim().is_empty() && !form.fetching)
            .then(|| Message::Import(ImportMsg::Url(UrlMsg::Submitted)));
        footer.push(confirm(t, t!("dialog.import_url").to_string(), fetch));
        let import_key = crate::ui::settings::shortcuts::active_display("import_curl");
        let mut col = column![
            option(
                t,
                icons::clipboard_paste(),
                t!("dialog.import_paste_title").to_string(),
                t!("dialog.import_paste_desc").to_string(),
                import_key,
                Message::Request(RequestMsg::ImportFromClipboard),
            ),
            option(
                t,
                icons::curl(),
                t!("dialog.import_file_title").to_string(),
                t!("dialog.import_file_desc").to_string(),
                None,
                Message::Request(RequestMsg::ImportFromFile),
            ),
            option(
                t,
                icons::file_input(),
                t!("dialog.import_collection_title").to_string(),
                t!("dialog.import_collection_desc").to_string(),
                None,
                Message::Import(ImportMsg::ImportCollectionFile),
            ),
            option(
                t,
                icons::folder(),
                "Open project folder…",
                "A whole Nyawit project folder (nyawit.collection.yml, requests/, environments/)",
                None,
                Message::Import(ImportMsg::ImportCollectionFolder),
            ),
        ];
        for (ext_id, ext_name) in state.active_importer_choices() {
            col = col.push(option(
                t,
                icons::file_input(),
                format!("{ext_name} (ext)"),
                format!("Import via extension {ext_id}"),
                None,
                Message::Import(ImportMsg::ImportWithExtension(ext_id)),
            ));
        }
        col.push(Space::new().height(SPACE_XL))
            .push(source::url_form(state, t))
            .into()
    };
    Dialog {
        width: MEDIUM,
        title: title(t, t!("dialog.import_title").to_string()),
        subtitle: Some(paragraph(t, t!("dialog.import_subtitle").to_string())),
        body,
        footer,
        dismiss: close,
    }
    .view(t)
}

/// Bruno's example dialogs: Save Response as Example (name and
/// description, Create Example), Rename Example, and the Delete
/// Example confirmation. Editing the example itself is the example
/// tab's inline mode.
pub(super) fn example_dialog(state: &AppState) -> Element<'_, Message> {
    use crate::state::sidebar::ExampleDialogMode;
    let t = state.tokens();
    let Some(dialog) = &state.example_dialog else {
        return Space::new().into();
    };
    let send = Message::Response;
    let cancel_button = cancel(
        t,
        t!("dialog.cancel").to_string(),
        send(ResponseMsg::ExampleDialogClosed),
    );
    let bruno_confirm = |label: &str, message: Message| -> Element<'_, Message> {
        button_on(
            t,
            Surface::Raised,
            label.to_owned(),
            Variant::Bruno,
            Size::Large,
        )
        .on_press(message)
        .into()
    };
    let (title_text, body, footer): (String, Element<'_, Message>, Vec<Element<'_, Message>>) =
        match dialog.mode {
            ExampleDialogMode::Create => {
                let name = locations::name_field(t, "Example Name".to_owned(), &dialog.name)
                    .on_input(move |s| send(ResponseMsg::ExampleNameChanged(s)))
                    .on_submit(send(ResponseMsg::ExampleSaveConfirmed));
                let body = column![
                    locations::translated_label(t, "Example Name*".to_owned()),
                    name,
                    Space::new().height(SPACE_XL),
                    locations::translated_label(t, "Description".to_owned()),
                    locations::name_field(t, "Description".to_owned(), &dialog.description)
                        .on_input(move |s| send(ResponseMsg::ExampleDescriptionChanged(s))),
                ];
                (
                    "Save Response as Example".to_owned(),
                    body.into(),
                    vec![
                        cancel_button,
                        bruno_confirm("Create Example", send(ResponseMsg::ExampleSaveConfirmed)),
                    ],
                )
            }
            ExampleDialogMode::Rename => {
                let name = locations::name_field(t, "Example Name".to_owned(), &dialog.name)
                    .on_input(move |s| send(ResponseMsg::ExampleNameChanged(s)))
                    .on_submit(send(ResponseMsg::ExampleSaveConfirmed));
                let body = column![
                    locations::translated_label(t, "Example Name".to_owned()),
                    name,
                ];
                (
                    "Rename Example".to_owned(),
                    body.into(),
                    vec![
                        cancel_button,
                        bruno_confirm("Rename", send(ResponseMsg::ExampleSaveConfirmed)),
                    ],
                )
            }
            ExampleDialogMode::Delete => (
                "Delete Example".to_owned(),
                paragraph(
                    t,
                    format!(
                        "Are you sure you want to delete the example {}?",
                        dialog.name
                    ),
                ),
                vec![
                    cancel_button,
                    danger(t, "Delete".to_owned(), send(ResponseMsg::ExampleDeleted)),
                ],
            ),
        };
    Dialog {
        width: if dialog.mode == ExampleDialogMode::Create {
            WIDE
        } else {
            MEDIUM
        },
        title: title(t, title_text),
        subtitle: None,
        body,
        footer,
        dismiss: send(ResponseMsg::ExampleDialogClosed),
    }
    .view(t)
}
