use iced::{
    Alignment, Element, Length,
    widget::{column, container, pick_list, row, text},
};

use crate::{
    message::{GrpcMsg, Message},
    services::grpc as grpc_service,
    state::tabs::RequestTabState,
    ui::{
        components::button::{Size, Variant, button},
        styles,
        theme::{MONO, Palette, TEXT_CAPTION, TEXT_MD, TEXT_SM},
    },
};

/// Response text past this is cut in the pane (with a note); the full JSON
/// stays in the tab state.
const RESPONSE_PREVIEW_BYTES: usize = 64 * 1024;

/// The gRPC panel of a tab in gRPC mode, under the URL bar like the SSE
/// feed: the endpoint (from the tab URL, read-only), Discover, service and
/// method pickers, a JSON request editor, Call, and the response. Streaming
/// methods are listed (marked) but Call refuses them with an explanation.
pub fn view(tab: &RequestTabState) -> Element<'_, Message> {
    let grpc = &tab.grpc;
    let tokens = Palette::tokens();

    // ── Endpoint + Discover ────────────────────────────────────────────────
    let endpoint = if tab.url.trim().is_empty() {
        "grpc://host:port".to_owned()
    } else {
        tab.url.trim().to_owned()
    };
    let busy = grpc.discovering || grpc.calling;
    let discover_label = if grpc.discovering {
        "Discovering…"
    } else {
        "Discover"
    };
    let discover_btn = button(tokens, discover_label, Variant::Primary, Size::Hero)
        .on_press_maybe((!busy).then_some(Message::Grpc(GrpcMsg::Discover)));
    let mut top_row = row![
        text(endpoint)
            .size(TEXT_SM)
            .font(MONO)
            .color(Palette::text_muted())
            .width(Length::Fill),
        discover_btn,
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if busy {
        top_row = top_row.push(
            button(tokens, "Cancel", Variant::Secondary, Size::Hero)
                .on_press(Message::Grpc(GrpcMsg::Cancel)),
        );
    }

    // ── Service + method pickers ───────────────────────────────────────────
    let service_names: Vec<String> = grpc.services.iter().map(|s| s.name.clone()).collect();
    let service_picker = pick_list(
        service_names,
        grpc.selected_service.clone(),
        |name: String| Message::Grpc(GrpcMsg::ServiceSelected(name)),
    )
    .placeholder("Service")
    .text_size(TEXT_SM)
    .padding([5, 10])
    .style(styles::pick_list)
    .width(300);

    let method_labels: Vec<String> = grpc.selected_service_info().map_or_else(Vec::new, |s| {
        s.methods.iter().map(grpc_service::method_label).collect()
    });
    let selected_label = grpc.selected_method_info().map(grpc_service::method_label);
    let method_picker = pick_list(method_labels, selected_label, |label: String| {
        Message::Grpc(GrpcMsg::MethodSelected(label))
    })
    .placeholder("Method")
    .text_size(TEXT_SM)
    .padding([5, 10])
    .style(styles::pick_list)
    .width(260);

    let mut pickers = row![
        text("Service").size(TEXT_SM).color(Palette::text_muted()),
        service_picker,
        text("Method").size(TEXT_SM).color(Palette::text_muted()),
        method_picker,
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !grpc.services.is_empty() {
        pickers = pickers.push(
            text(format!("{} services", grpc.services.len()))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }

    // ── Selected method note ───────────────────────────────────────────────
    let mut note = row![].spacing(8);
    if let Some(method) = grpc.selected_method_info() {
        if grpc_service::is_streaming(method) {
            note = note.push(
                text("Streaming method — calls are not supported yet.")
                    .size(TEXT_CAPTION)
                    .color(Palette::error()),
            );
        } else {
            note = note.push(
                text(format!("{} → {}", method.input_type, method.output_type))
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(Palette::text_subtle()),
            );
        }
    }

    // ── Request editor + Call ──────────────────────────────────────────────
    let request_label = text("Request JSON")
        .size(TEXT_SM)
        .color(Palette::text_muted());
    let editor: Element<Message> = grpc
        .request_editor
        .view()
        .map(|m| Message::Grpc(GrpcMsg::RequestEdited(m)));
    let has_selection = grpc.selected_service.is_some() && grpc.selected_method.is_some();
    let call_label = if grpc.calling { "Calling…" } else { "Call" };
    // A selected streaming method stays callable-looking on purpose: Call
    // refuses it with an explanation rather than silently doing nothing.
    let call_btn = button(tokens, call_label, Variant::Primary, Size::Hero)
        .on_press_maybe((has_selection && !busy).then_some(Message::Grpc(GrpcMsg::Call)));

    let mut content = column![
        top_row,
        pickers,
        note,
        request_label,
        container(editor).height(110).width(Length::Fill),
        row![call_btn].spacing(8).align_y(Alignment::Center),
    ]
    .spacing(8);

    if let Some(error) = &grpc.error {
        content = content.push(
            text(error.as_str())
                .size(TEXT_CAPTION)
                .color(Palette::error())
                .width(Length::Fill),
        );
    }

    // ── Response ───────────────────────────────────────────────────────────
    content = content.push(text("Response").size(TEXT_SM).color(Palette::text_muted()));
    let response_body: Element<Message> = if grpc.response_json.is_empty() {
        container(
            text("No response yet — Discover, pick a method, then Call.")
                .size(TEXT_SM)
                .color(Palette::text_subtle()),
        )
        .width(Length::Fill)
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
        text(shown)
            .size(TEXT_MD)
            .font(MONO)
            .color(Palette::text())
            .width(Length::Fill)
            .into()
    };
    let response_pane =
        crate::ui::components::scroll::vertical(tokens, container(response_body).padding([4, 0]))
            .height(Length::Fill);
    content = content.push(response_pane);

    container(content.padding([8, 12]).height(Length::Fill)).into()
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
