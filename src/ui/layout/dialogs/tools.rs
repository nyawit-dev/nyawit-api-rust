//! The developer-tools dialog: JWT, Base64, timestamp, UUID, OpenAPI
//! generation and the GraphQL schema explorer on one tabbed card.

use iced::widget::{Space, checkbox, column, container, pick_list, row, text};
use iced::{Alignment, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{Message, ToolsMsg};
use crate::state::tools::{Base64Mode, ToolsDialog, ToolsTab};
use crate::ui::components::Surface;
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::components::scroll;
use crate::ui::theme::{MONO, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM, Tokens};

use super::locations::{name_field, translated_label};
use super::{Dialog, note, panel, paragraph, title};

const WIDTH: f32 = 860.0;
const BODY_HEIGHT: f32 = 430.0;

fn send(msg: ToolsMsg) -> Message {
    Message::Tools(msg)
}

fn label(t: &'static Tokens, s: &str) -> Element<'static, Message> {
    translated_label(t, s.to_owned())
}

fn pill(
    t: &'static Tokens,
    text_label: &str,
    active: bool,
    msg: Message,
) -> Element<'static, Message> {
    button_on(
        t,
        Surface::Raised,
        text_label.to_owned(),
        if active {
            Variant::Secondary
        } else {
            Variant::Ghost
        },
        Size::Regular,
    )
    .on_press(msg)
    .into()
}

fn copy_button(t: &'static Tokens, content: &str) -> Element<'static, Message> {
    button_on(t, Surface::Raised, "Copy", Variant::Ghost, Size::Compact)
        .on_press_maybe((!content.is_empty()).then(|| send(ToolsMsg::Copy(content.to_owned()))))
        .into()
}

/// A mono output block with its copy button, capped so a huge preview
/// never shapes megabytes (Copy still takes the whole text).
fn output(t: &'static Tokens, content: &str, height: f32) -> Element<'static, Message> {
    let head = crate::services::format::head_capped(content, crate::consts::EXPORT_PREVIEW_BYTES);
    let shown = scroll::both(
        t,
        container(text(head.to_owned()).font(MONO).size(TEXT_SM).color(t.text))
            .padding([SPACE_MD, SPACE_LG]),
    )
    .width(Length::Fill)
    .height(height);
    panel(
        t,
        column![
            row![Space::new().width(Length::Fill), copy_button(t, content)]
                .padding(Padding {
                    top: SPACE_XS,
                    right: SPACE_XS,
                    ..Padding::ZERO
                })
                .align_y(Alignment::Center),
            shown,
        ],
    )
    .into()
}

fn error_note(t: &'static Tokens, error: Option<&String>) -> Element<'static, Message> {
    match error {
        Some(error) => note(error.clone(), t.on_raised.status.error),
        None => Space::new().height(0).into(),
    }
}

pub(crate) fn tools_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.tools_dialog else {
        return Space::new().into();
    };
    let mut tabs = row![].spacing(SPACE_XS);
    for tab in ToolsTab::ALL {
        tabs = tabs.push(pill(
            t,
            tab.label(),
            dialog.tab == tab,
            send(ToolsMsg::TabSelected(tab)),
        ));
    }
    let body: Element<Message> = match dialog.tab {
        ToolsTab::Jwt => jwt_tab(t, dialog),
        ToolsTab::Base64 => base64_tab(t, dialog),
        ToolsTab::Timestamp => timestamp_tab(t, dialog),
        ToolsTab::Uuid => uuid_tab(t, dialog),
        ToolsTab::OpenApi => openapi_tab(state, t, dialog),
        ToolsTab::GraphQl => graphql_tab(state, t, dialog),
    };
    Dialog {
        width: WIDTH,
        title: title(t, "Developer Tools"),
        subtitle: None,
        body: column![tabs, Space::new().height(SPACE_LG), body].into(),
        footer: vec![],
        dismiss: send(ToolsMsg::Closed),
    }
    .view(t)
}

fn jwt_tab<'a>(t: &'static Tokens, dialog: &'a ToolsDialog) -> Element<'a, Message> {
    column![
        label(t, "Token"),
        name_field(
            t,
            "eyJhbGciOi… (a leading Bearer is fine)",
            &dialog.jwt_input
        )
        .on_input(|s| send(ToolsMsg::JwtInputChanged(s))),
        error_note(t, dialog.jwt_error.as_ref()),
        Space::new().height(SPACE_MD),
        label(t, "Secret (optional, verifies HS256/384/512)"),
        name_field(t, "Shared secret", &dialog.jwt_secret)
            .secure(true)
            .on_input(|s| send(ToolsMsg::JwtSecretChanged(s))),
        Space::new().height(SPACE_LG),
        output(t, &dialog.jwt_output, 240.0),
    ]
    .height(BODY_HEIGHT)
    .into()
}

fn base64_tab<'a>(t: &'static Tokens, dialog: &'a ToolsDialog) -> Element<'a, Message> {
    let controls = row![
        pill(
            t,
            "Encode",
            dialog.base64_mode == Base64Mode::Encode,
            send(ToolsMsg::Base64ModeChanged(Base64Mode::Encode)),
        ),
        pill(
            t,
            "Decode",
            dialog.base64_mode == Base64Mode::Decode,
            send(ToolsMsg::Base64ModeChanged(Base64Mode::Decode)),
        ),
        Space::new().width(SPACE_LG),
        checkbox(dialog.base64_url_safe)
            .label("URL-safe")
            .on_toggle(|v| send(ToolsMsg::Base64UrlSafeToggled(v)))
            .size(14)
            .text_size(TEXT_SM),
        Space::new().width(Length::Fill),
        pill(t, "Swap ⇅", false, send(ToolsMsg::Base64Swapped)),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    column![
        controls,
        Space::new().height(SPACE_LG),
        label(t, "Input"),
        name_field(t, "Text or Base64", &dialog.base64_input)
            .on_input(|s| send(ToolsMsg::Base64InputChanged(s))),
        error_note(t, dialog.base64_error.as_ref()),
        Space::new().height(SPACE_LG),
        label(t, "Output"),
        output(t, &dialog.base64_output, 200.0),
    ]
    .height(BODY_HEIGHT)
    .into()
}

fn timestamp_tab<'a>(t: &'static Tokens, dialog: &'a ToolsDialog) -> Element<'a, Message> {
    column![
        row![
            column![
                label(t, "Unix timestamp or UTC date"),
                name_field(
                    t,
                    "1700000000 or 2026-12-23 07:42:57",
                    &dialog.timestamp_input
                )
                .on_input(|s| send(ToolsMsg::TimestampInputChanged(s))),
            ]
            .width(Length::Fill),
            Space::new().width(SPACE_MD),
            pill(t, "Now", false, send(ToolsMsg::TimestampNow)),
        ]
        .align_y(Alignment::End),
        error_note(t, dialog.timestamp_error.as_ref()),
        Space::new().height(SPACE_LG),
        output(t, &dialog.timestamp_output, 220.0),
        Space::new().height(SPACE_MD),
        paragraph(
            t,
            "Seconds, milliseconds, microseconds and nanoseconds are told apart by magnitude.",
        ),
    ]
    .height(BODY_HEIGHT)
    .into()
}

fn uuid_tab<'a>(t: &'static Tokens, dialog: &'a ToolsDialog) -> Element<'a, Message> {
    let mut generated = column![].spacing(SPACE_XS);
    for uuid in &dialog.uuid_generated {
        generated = generated.push(
            row![
                text(uuid.clone()).font(MONO).size(TEXT_MD).color(t.text),
                Space::new().width(Length::Fill),
                copy_button(t, uuid),
            ]
            .align_y(Alignment::Center),
        );
    }
    column![
        row![
            label(t, "Random UUID (v4)"),
            Space::new().width(Length::Fill),
            pill(t, "Generate", false, send(ToolsMsg::UuidGenerate)),
        ]
        .align_y(Alignment::Center),
        panel(t, container(generated).padding([SPACE_MD, SPACE_LG])),
        Space::new().height(SPACE_XL),
        label(t, "Inspect a UUID"),
        name_field(
            t,
            "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx",
            &dialog.uuid_input
        )
        .on_input(|s| send(ToolsMsg::UuidInputChanged(s))),
        Space::new().height(SPACE_MD),
        text(dialog.uuid_output.clone())
            .size(TEXT_MD)
            .color(t.on_raised.text_muted),
    ]
    .height(BODY_HEIGHT)
    .into()
}

fn openapi_tab<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    dialog: &'a ToolsDialog,
) -> Element<'a, Message> {
    let names: Vec<String> = state.collections.iter().map(|c| c.name.clone()).collect();
    let selected_name = dialog
        .openapi_collection
        .as_ref()
        .and_then(|id| state.collections.iter().find(|c| &c.id == id))
        .map(|c| c.name.clone());
    let collections: Vec<(String, String)> = state
        .collections
        .iter()
        .map(|c| (c.name.clone(), c.id.clone()))
        .collect();
    let picker = pick_list(names, selected_name, move |name: String| {
        let id = collections
            .iter()
            .find(|(n, _)| *n == name)
            .map_or_else(String::new, |(_, id)| id.clone());
        send(ToolsMsg::OpenApiCollectionSelected(id))
    })
    .text_size(TEXT_SM)
    .padding([5, 10])
    .style(crate::ui::styles::pick_list)
    .width(260);
    let controls = row![
        picker,
        Space::new().width(SPACE_MD),
        pill(
            t,
            "YAML",
            !dialog.openapi_json,
            send(ToolsMsg::OpenApiFormatChanged(false)),
        ),
        pill(
            t,
            "JSON",
            dialog.openapi_json,
            send(ToolsMsg::OpenApiFormatChanged(true)),
        ),
        Space::new().width(SPACE_MD),
        checkbox(dialog.openapi_include_secrets)
            .label("Include secrets")
            .on_toggle(|v| send(ToolsMsg::OpenApiSecretsToggled(v)))
            .size(14)
            .text_size(TEXT_SM),
        Space::new().width(Length::Fill),
        button_on(t, Surface::Raised, "Save…", Variant::Primary, Size::Regular).on_press_maybe(
            (!dialog.openapi_preview.is_empty()).then_some(send(ToolsMsg::OpenApiSave)),
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    column![
        controls,
        Space::new().height(SPACE_MD),
        text(dialog.openapi_summary.clone())
            .size(TEXT_SM)
            .color(t.on_raised.text_muted),
        Space::new().height(SPACE_MD),
        output(t, &dialog.openapi_preview, 300.0),
    ]
    .height(BODY_HEIGHT)
    .into()
}

fn graphql_tab<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    dialog: &'a ToolsDialog,
) -> Element<'a, Message> {
    let schema = crate::app::update::tools::effective_schema(state);
    let controls = row![
        pill(
            t,
            "Fetch from active tab",
            false,
            send(ToolsMsg::GqlFetchFromTab),
        ),
        pill(
            t,
            "Paste introspection JSON",
            false,
            send(ToolsMsg::GqlPasteFromClipboard),
        ),
        Space::new().width(Length::Fill),
        text(match &schema {
            Some(schema) => format!("{} types", schema.search_types("").len()),
            None => "No schema yet".to_owned(),
        })
        .size(TEXT_SM)
        .color(t.on_raised.text_muted),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    let Some(schema) = schema else {
        return column![
            controls,
            error_note(t, dialog.gql_error.as_ref()),
            Space::new().height(SPACE_XL),
            paragraph(
                t,
                "Open a GraphQL request and fetch its schema, or copy an introspection \
                 response and paste it here. Types, fields and arguments then browse \
                 like documentation, and a field click builds a starter selection.",
            ),
        ]
        .height(BODY_HEIGHT)
        .into();
    };
    let mut type_list = column![].spacing(2);
    for gql_type in schema.search_types(&dialog.gql_search) {
        let active = dialog.gql_selected_type.as_deref() == Some(gql_type.name.as_str());
        type_list = type_list.push(
            button_on(
                t,
                Surface::Raised,
                format!("{}  ·  {}", gql_type.name, gql_type.kind.to_lowercase()),
                if active {
                    Variant::Secondary
                } else {
                    Variant::Ghost
                },
                Size::Compact,
            )
            .on_press(send(ToolsMsg::GqlTypeSelected(gql_type.name.clone())))
            .width(Length::Fill),
        );
    }
    let left = column![
        name_field(t, "Search types or fields", &dialog.gql_search)
            .on_input(|s| send(ToolsMsg::GqlSearchChanged(s))),
        Space::new().height(SPACE_MD),
        scroll::vertical(t, type_list).height(Length::Fill),
    ]
    .width(280);
    let detail: Element<Message> = match dialog
        .gql_selected_type
        .as_ref()
        .and_then(|name| schema.type_named(name))
    {
        Some(gql_type) => {
            let mut rows = column![].spacing(SPACE_XS);
            if let Some(description) = &gql_type.description {
                rows = rows.push(paragraph(t, description.clone()));
            }
            for field in &gql_type.fields {
                let args = if field.args.is_empty() {
                    String::new()
                } else {
                    format!(
                        "({})",
                        field
                            .args
                            .iter()
                            .map(|a| format!("{}: {}", a.name, a.type_name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                rows = rows.push(
                    button_on(
                        t,
                        Surface::Raised,
                        format!("{}{args}: {}", field.name, field.type_name),
                        Variant::Ghost,
                        Size::Compact,
                    )
                    .on_press(send(ToolsMsg::GqlFieldSelected(field.name.clone())))
                    .width(Length::Fill),
                );
                if let Some(description) = &field.description {
                    rows = rows.push(
                        text(description.clone())
                            .size(TEXT_SM)
                            .color(t.on_raised.text_muted),
                    );
                }
            }
            for input in &gql_type.input_fields {
                rows = rows.push(
                    text(format!("{}: {}", input.name, input.type_name))
                        .font(MONO)
                        .size(TEXT_SM)
                        .color(t.text),
                );
            }
            if !gql_type.enum_values.is_empty() {
                rows = rows.push(
                    text(gql_type.enum_values.join("  ·  "))
                        .font(MONO)
                        .size(TEXT_SM)
                        .color(t.text),
                );
            }
            scroll::vertical(t, rows).height(Length::Fill).into()
        }
        None => paragraph(t, "Pick a type on the left."),
    };
    let mut body = column![
        controls,
        error_note(t, dialog.gql_error.as_ref()),
        Space::new().height(SPACE_MD),
        row![
            left,
            Space::new().width(SPACE_LG),
            container(detail).width(Length::Fill),
        ]
        .height(Length::Fill),
    ];
    if !dialog.gql_snippet.is_empty() {
        body = body.push(Space::new().height(SPACE_MD)).push(
            row![
                container(
                    text(dialog.gql_snippet.clone())
                        .font(MONO)
                        .size(TEXT_SM)
                        .color(t.text),
                )
                .width(Length::Fill),
                copy_button(t, &dialog.gql_snippet),
                Space::new().width(SPACE_MD),
                button_on(
                    t,
                    Surface::Raised,
                    "Insert into query",
                    Variant::Primary,
                    Size::Regular,
                )
                .on_press(send(ToolsMsg::GqlInsertSnippet)),
            ]
            .align_y(Alignment::Center),
        );
    }
    body.height(BODY_HEIGHT).into()
}
