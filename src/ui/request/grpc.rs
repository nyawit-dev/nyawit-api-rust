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

    // ── Status line: where the user is in the flow ─────────────────────────
    let (status, status_color) = if let Some(error) = &grpc.error {
        (error.clone(), Palette::error())
    } else if grpc.discovering {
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
    let status_line = text(status)
        .size(TEXT_CAPTION)
        .color(status_color)
        .width(Length::Fill);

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

    // ── Response panel ─────────────────────────────────────────────────────
    let response_body: Element<Message> = if grpc.response_json.is_empty() {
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
        crate::ui::components::scroll::vertical(
            tokens,
            container(
                text(shown)
                    .size(TEXT_MD)
                    .font(MONO)
                    .color(Palette::text())
                    .width(Length::Fill),
            )
            .padding([10, 12]),
        )
        .height(Length::Fill)
        .into()
    };
    let response_panel = panel("Response", response_body).height(Length::FillPortion(3));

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
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    container(
        column![
            toolbar,
            schema_row,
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
    let tokens = Palette::tokens();
    container(
        column![
            container(text(title).size(TEXT_SM).color(Palette::text_muted()))
                .padding([8, 12])
                .width(Length::Fill),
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
