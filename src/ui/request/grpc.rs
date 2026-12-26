use iced::{
    Alignment, Element, Length,
    widget::{Space, column, container, pick_list, row, text, text_input},
};

use crate::{
    message::{GrpcMsg, Message},
    services::grpc as grpc_service,
    state::tabs::RequestTabState,
    ui::{
        components::{
            button::{Size, Variant, button},
            card, hairline,
        },
        styles,
        theme::{MONO, Palette, TEXT_CAPTION, TEXT_MD, TEXT_SM},
    },
};

/// Response text past this is cut in the pane (with a note); the full JSON
/// stays in the tab state.
const RESPONSE_PREVIEW_BYTES: usize = 64 * 1024;

/// The gRPC tab's whole main area, under the URL bar like the WebSocket
/// feed: one toolbar (service and method pickers, Discover, Call), then a
/// bordered Request JSON panel and a bordered Response panel sharing the
/// remaining height. No HTTP request tabs or second response pane below —
/// a gRPC tab is not an HTTP request. Streaming methods are marked in
/// the picker and run live: messages append to the response panel, and
/// while a client/bidirectional stream is open Send feeds the editor's
/// messages again and Half-close ends the request side.
pub fn view(tab: &RequestTabState) -> Element<'_, Message> {
    let grpc = &tab.grpc;
    let tokens = Palette::tokens();
    let busy = grpc.discovering || grpc.calling;
    let has_selection = grpc.selected_service.is_some() && grpc.selected_method.is_some();

    // ── Toolbar: pickers, Discover, Call ───────────────────────────────────
    let service_names: Vec<String> = grpc.services.iter().map(|s| s.name.clone()).collect();
    let service_picker = pick_list(
        service_names,
        grpc.selected_service.clone(),
        |name: String| Message::Grpc(GrpcMsg::ServiceSelected(name)),
    )
    .placeholder(crate::i18n::tr("Pick a service"))
    .text_size(TEXT_SM)
    .padding([7, 10])
    .style(styles::pick_list)
    .width(Length::Fill);

    let method_labels: Vec<String> = grpc.selected_service_info().map_or_else(Vec::new, |s| {
        s.methods.iter().map(grpc_service::method_label).collect()
    });
    let selected_label = grpc.selected_method_info().map(grpc_service::method_label);
    let method_picker = pick_list(method_labels, selected_label, |label: String| {
        Message::Grpc(GrpcMsg::MethodSelected(label))
    })
    .placeholder(crate::i18n::tr("Pick a method"))
    .text_size(TEXT_SM)
    .padding([7, 10])
    .style(styles::pick_list)
    .width(Length::Fill);

    let discover_label = if grpc.discovering {
        "Discovering…"
    } else {
        "Discover"
    };
    let discover_btn = button(tokens, discover_label, Variant::Secondary, Size::Large)
        .on_press_maybe((!busy).then_some(Message::Grpc(GrpcMsg::Discover)));
    let call_label = if grpc.calling { "Calling…" } else { "Call" };
    // A selected streaming method stays callable-looking on purpose: Call
    // refuses it with an explanation rather than silently doing nothing.
    let call_btn = button(tokens, call_label, Variant::Primary, Size::Large)
        .on_press_maybe((has_selection && !busy).then_some(Message::Grpc(GrpcMsg::Call)));

    let mut toolbar = row![
        labelled("Service", service_picker.into()),
        labelled("Method", method_picker.into()),
        // Buttons sit on the pickers' baseline, under their labels.
        column![Space::new().height(TEXT_CAPTION + 4.0), discover_btn].spacing(0),
        column![Space::new().height(TEXT_CAPTION + 4.0), call_btn].spacing(0),
    ]
    .spacing(10)
    .align_y(Alignment::Start);
    if grpc.calling && grpc.stream_handle.is_some() {
        toolbar = toolbar
            .push(
                column![
                    Space::new().height(TEXT_CAPTION + 4.0),
                    button(tokens, "Send", Variant::Secondary, Size::Large)
                        .on_press(Message::Grpc(GrpcMsg::SendStreamMessage)),
                ]
                .spacing(0),
            )
            .push(
                column![
                    Space::new().height(TEXT_CAPTION + 4.0),
                    button(tokens, "Half-close", Variant::Secondary, Size::Large)
                        .on_press(Message::Grpc(GrpcMsg::HalfCloseStream)),
                ]
                .spacing(0),
            );
    }
    if busy {
        toolbar = toolbar.push(
            column![
                Space::new().height(TEXT_CAPTION + 4.0),
                button(tokens, "Cancel", Variant::Secondary, Size::Large)
                    .on_press(Message::Grpc(GrpcMsg::Cancel)),
            ]
            .spacing(0),
        );
    }

    // ── Status / live error banner ─────────────────────────────────────────
    let mut status_col = column![].spacing(6);
    if let Some(error) = &grpc.error {
        status_col = status_col.push(error_banner(tokens, error));
    }
    if let Some(val_err) = &grpc.validation_error {
        status_col = status_col.push(error_banner(tokens, val_err));
    }
    if grpc.error.is_none() && grpc.validation_error.is_none() {
        let (status, status_color) = if grpc.discovering {
            (
                "Discovering services from the endpoint…".to_owned(),
                Palette::text_muted(),
            )
        } else if grpc.calling {
            (
                if grpc.stream_handle.is_some() || grpc.stream_messages > 0 {
                    format!(
                        "Streaming… {} response message(s) so far",
                        grpc.stream_messages
                    )
                } else {
                    "Calling the method…".to_owned()
                },
                Palette::text_muted(),
            )
        } else if let Some(method) = grpc.selected_method_info() {
            if grpc_service::is_streaming(method) {
                (
                    format!(
                        "{} → {} · streaming (editor: one object, a JSON array, or one object per line)",
                        method.input_type, method.output_type
                    ),
                    Palette::text_subtle(),
                )
            } else {
                (
                    format!("{} → {}", method.input_type, method.output_type),
                    Palette::text_subtle(),
                )
            }
        } else if grpc.services.is_empty() {
            (
                "Discover reads the services this endpoint offers (reflection), or the local schema below.".to_owned(),
                Palette::text_subtle(),
            )
        } else {
            (
                format!(
                    "{} services found — pick a service and a method, then Call.",
                    grpc.services.len()
                ),
                Palette::text_subtle(),
            )
        };
        status_col = status_col.push(
            text(status)
                .size(TEXT_CAPTION)
                .color(status_color)
                .width(Length::Fill),
        );
    }
    let status_line: Element<Message> = status_col.into();

    // ── Request JSON panel ─────────────────────────────────────────────────
    let editor: Element<Message> = grpc
        .request_editor
        .view()
        .map(|m| Message::Grpc(GrpcMsg::RequestEdited(m)));
    // The editor paints its own canvas background edge to edge, so it sits
    // inset in the panel: the surface frame around it is the boundary.
    let request_panel = panel(
        "Request JSON",
        container(editor)
            .padding(6)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .height(Length::FillPortion(2));

    // ── Response panel (with status, duration, size & metadata) ───────────
    let mut meta_bar = row![].spacing(10).align_y(Alignment::Center);
    if let Some(status) = &grpc.last_status {
        let ok = status.starts_with('0');
        let color = if ok {
            tokens.status.success
        } else {
            tokens.error_fill
        };
        meta_bar = meta_bar.push(
            container(
                text(status.clone())
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(color),
            )
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(if ok {
                    iced::Color { a: 0.14, ..color }
                } else {
                    tokens.error_soft
                })),
                border: iced::Border {
                    color: iced::Color { a: 0.4, ..color },
                    width: 1.0,
                    radius: 999.0.into(),
                },
                ..Default::default()
            }),
        );
    }
    if let Some(ms) = grpc.last_duration_ms {
        meta_bar = meta_bar.push(
            text(format!("{ms} ms"))
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(tokens.text_muted),
        );
    }
    if !grpc.response_json.is_empty() {
        meta_bar = meta_bar.push(
            text(nyawit_core::text::human_size(grpc.response_json.len()))
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(tokens.text_muted),
        );
    }
    if !grpc.last_metadata.is_empty() {
        meta_bar = meta_bar.push(
            text(format!("{} metadata", grpc.last_metadata.len()))
                .size(TEXT_CAPTION)
                .color(tokens.text_subtle),
        );
    }
    let has_meta = grpc.last_status.is_some()
        || grpc.last_duration_ms.is_some()
        || !grpc.last_metadata.is_empty();

    let response_body: Element<Message> =
        if grpc.response_json.is_empty() && grpc.last_metadata.is_empty() {
            container(
                text("No response yet — Discover, pick a method, then Call.")
                    .size(TEXT_SM)
                    .color(Palette::text_subtle()),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            let mut resp_col = column![].spacing(8);
            if has_meta {
                resp_col = resp_col
                    .push(container(meta_bar).padding([6, 12]))
                    .push(hairline(tokens));
            }
            if !grpc.response_json.is_empty() {
                let pretty = pretty_json(&grpc.response_json);
                let head = nyawit_core::text::head_capped(&pretty, RESPONSE_PREVIEW_BYTES);
                let shown = if head.len() < pretty.len() {
                    format!(
                        "{head}\n… ({} total, showing a preview)",
                        nyawit_core::text::human_size(pretty.len())
                    )
                } else {
                    head.to_owned()
                };
                resp_col = resp_col.push(
                    container(
                        text(shown)
                            .size(TEXT_MD)
                            .font(MONO)
                            .color(Palette::text())
                            .width(Length::Fill),
                    )
                    .padding([4, 12]),
                );
            }
            if !grpc.last_metadata.is_empty() {
                let mut meta_rows = column![
                    text("Response Metadata")
                        .size(TEXT_CAPTION)
                        .color(tokens.text_muted),
                ]
                .spacing(2);
                for (k, v) in &grpc.last_metadata {
                    meta_rows = meta_rows.push(
                        row![
                            text(k.clone())
                                .size(TEXT_CAPTION)
                                .font(MONO)
                                .color(tokens.accent_text),
                            text(": ").size(TEXT_CAPTION).color(tokens.text_subtle),
                            text(v.clone())
                                .size(TEXT_CAPTION)
                                .font(MONO)
                                .color(tokens.text),
                        ]
                        .spacing(2),
                    );
                }
                resp_col = resp_col
                    .push(hairline(tokens))
                    .push(container(meta_rows).padding([6, 12]));
            }
            crate::ui::components::scroll::vertical(tokens, resp_col)
                .height(Length::Fill)
                .into()
        };
    let copy_response = (!grpc.response_json.is_empty()).then(|| {
        button(tokens, "Copy", Variant::Secondary, Size::Compact).on_press(Message::Request(
            crate::message::RequestMsg::CopyText(pretty_json(&grpc.response_json)),
        ))
    });
    let response_panel =
        panel_with_action("Response", copy_response.map(Into::into), response_body)
            .height(Length::FillPortion(3));

    let schema_row = row![
        text("Local schema")
            .size(TEXT_CAPTION)
            .color(Palette::text_muted()),
        text_input(
            "Optional: path/to/service.proto (several separated by ;) or a descriptor set — empty uses reflection",
            &grpc.schema_path,
        )
        .on_input(|path| Message::Grpc(GrpcMsg::SchemaPathChanged(path)))
        .size(TEXT_SM)
        .padding([7, 10])
        .width(Length::Fill),
        button(tokens, "Browse…", Variant::Secondary, Size::Regular)
            .on_press(Message::Grpc(GrpcMsg::BrowseSchema)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let limits_row = row![
        text("Max message (MiB)")
            .size(TEXT_CAPTION)
            .color(Palette::text_muted()),
        text_input("default 4", &grpc.max_message_mb)
            .on_input(|value| Message::Grpc(GrpcMsg::MaxMessageMbChanged(value)))
            .size(TEXT_SM)
            .padding([7, 10])
            .width(Length::Fixed(110.0)),
        button(
            tokens,
            if grpc.gzip { "Gzip ✓" } else { "Gzip" },
            Variant::Secondary,
            Size::Regular,
        )
        .on_press(Message::Grpc(GrpcMsg::GzipToggled)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    container(
        column![
            toolbar,
            schema_row,
            limits_row,
            status_line,
            request_panel,
            response_panel
        ]
        .spacing(10)
        .padding([12, 16])
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Prominent error banner for gRPC validation and call failures.
fn error_banner<'a>(
    tokens: &'static crate::ui::theme::Tokens,
    message: &str,
) -> Element<'a, Message> {
    crate::ui::components::banner::banner(
        tokens,
        crate::ui::components::banner::BannerTone::Error,
        message.to_owned(),
        Vec::new(),
    )
}

/// A picker with its caption above it, filling its toolbar share.
fn labelled<'a>(label: &'a str, picker: Element<'a, Message>) -> iced::widget::Column<'a, Message> {
    column![
        text(label).size(TEXT_CAPTION).color(Palette::text_muted()),
        picker,
    ]
    .spacing(4)
    .width(Length::Fill)
}

/// A bordered panel with a titled header, in the app theme: the boundary
/// is always visible, so an empty editor or response still reads as a
/// place, not as blank window.
fn panel<'a>(
    title: &'a str,
    body: impl Into<Element<'a, Message>>,
) -> container::Container<'a, Message> {
    panel_with_action(title, None, body)
}

fn panel_with_action<'a>(
    title: &'a str,
    action: Option<Element<'a, Message>>,
    body: impl Into<Element<'a, Message>>,
) -> container::Container<'a, Message> {
    let tokens = Palette::tokens();
    let mut header = row![text(title).size(TEXT_SM).color(Palette::text_muted())]
        .align_y(Alignment::Center)
        .width(Length::Fill);
    header = header.push(Space::new().width(Length::Fill));
    if let Some(action) = action {
        header = header.push(action);
    }
    container(
        column![
            container(header).padding([6, 12]).width(Length::Fill),
            hairline(tokens),
            container(body.into())
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .clip(true)
    .style(move |_| card::style(tokens))
}

/// The response pretty-printed when it parses as JSON, verbatim otherwise.
fn pretty_json(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json)
        .and_then(|value| serde_json::to_string_pretty(&value))
        .unwrap_or_else(|_| json.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_json_is_pretty_printed_and_other_text_passes_through() {
        assert_eq!(pretty_json("{\"a\":1}"), "{\n  \"a\": 1\n}");
        assert_eq!(pretty_json("not json"), "not json");
        assert_eq!(pretty_json("{}"), "{}");
    }
}
