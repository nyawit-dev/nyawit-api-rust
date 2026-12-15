//! The mock-server section at the foot of the Collections panel (below
//! Flows): the runtime-only rule drafts, a simple editor for one rule,
//! and Start/Stop for the local mock server. Labels are plain strings
//! for now, like the Flows section's hints; i18n keys are a follow-up
//! with the rules' persistence (see `state::mock`).

use iced::widget::{Space, column, container, pick_list, row as hrow, text, text_editor, text_input};
use iced::{Alignment, Element, Length};

use crate::app::AppState;
use crate::message::{Message, MockMsg, SidebarMsg};
use crate::state::mock::{MOCK_METHODS, MockState};
use crate::ui::components::button::{self, Size, Variant, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, scroll};
use crate::ui::icons;
use crate::ui::styles;
use crate::ui::theme::{
    LINE_SM, MONO, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens,
    UI_FONT_MEDIUM, line,
};

const RULES_HEIGHT: f32 = 84.0;
const BODY_HEIGHT: f32 = 72.0;

/// `GET /hello · 200` — one rule, one line.
fn summary(draft: &crate::state::mock::MockRuleDraft) -> String {
    format!(
        "{} {} · {}",
        draft.method,
        draft.path.trim(),
        draft.status.trim()
    )
}

fn mine(msg: MockMsg) -> Message {
    Message::Sidebar(SidebarMsg::Mock(msg))
}

pub fn section<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let mock = &state.sidebar.mock;

    let toggle = if mock.running_addr.is_some() {
        button::button(t, "Stop", Variant::Secondary, Size::Compact)
            .on_press_maybe(
                (!mock.starting).then(|| mine(MockMsg::StopRequested)),
            )
    } else if mock.starting {
        button::button(t, "Starting…", Variant::Secondary, Size::Compact)
    } else {
        button::button(t, "Start", Variant::Primary, Size::Compact)
            .on_press(mine(MockMsg::StartRequested))
    };

    let mut section = column![
        hrow![
            text("Mock server")
                .size(TEXT_MD)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            toggle,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_XS);

    // The URL to point requests at, while running.
    if let Some(url) = mock.url() {
        section = section.push(
            text(url)
                .size(TEXT_SM)
                .font(MONO)
                .color(t.accent_text),
        );
    } else if mock.starting {
        section = section.push(
            text("Binding 127.0.0.1 on a free port…")
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    } else {
        section = section.push(
            text("Not running. Rules live in this session only — restarting the app clears them.")
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.text_muted),
        );
    }
    if mock.changed_since_start {
        section = section.push(
            text("Rules changed — restart the mock server to apply them.")
                .size(TEXT_CAPTION)
                .color(t.text_muted),
        );
    }

    if mock.rules.is_empty() {
        section = section.push(
            text("No rules yet — every request gets a 404.")
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    } else {
        let mut list = column![].spacing(SPACE_XS);
        for (index, draft) in mock.rules.iter().enumerate() {
            let open = button::button(t, summary(draft), Variant::Ghost, Size::Compact)
                .width(Length::Fill)
                .on_press(mine(MockMsg::RuleEditRequested(index)));
            let delete = icon_button(t, icons::trash(), IconSize::Small)
                .on_press(mine(MockMsg::RuleDeleteRequested(index)));
            list = list.push(
                hrow![open, delete]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
            );
        }
        section = section.push(scroll::vertical(t, list).height(RULES_HEIGHT));
    }

    let add = button_with_icon(
        t,
        icons::plus(),
        "Add rule",
        Variant::Ghost,
        Size::Compact,
    )
    .on_press(mine(MockMsg::RuleAddRequested));
    section = section.push(add);

    if mock.editor_open {
        section = section.push(editor(t, mock));
    }

    container(section)
        .padding([SPACE_MD, SPACE_LG])
        .into()
}

/// The one-rule editor: method pick, path, status, content type and the
/// body text area, with Save (validates) and Cancel.
fn editor<'a>(t: &'a Tokens, mock: &'a MockState) -> Element<'a, Message> {
    let draft = &mock.draft;
    let field_input = |placeholder: &'static str, value: &'a str| {
        text_input(placeholder, value)
            .size(TEXT_SM)
            .font(MONO)
            .padding([SPACE_XS + 1.0, SPACE_XS + 2.0])
            .style(move |_, status| field::field(t, status))
    };

    let path = field_input("/hello", &draft.path)
        .on_input(|path| mine(MockMsg::EditorPathChanged(path)));
    let method = pick_list(
        &MOCK_METHODS[..],
        Some(draft.method.as_str()),
        |method| mine(MockMsg::EditorMethodChanged(method.to_owned())),
    )
    .text_size(TEXT_SM)
    .padding([5, 8])
    .style(styles::pick_list)
    .width(88);
    let status = field_input("200", &draft.status)
        .on_input(|status| mine(MockMsg::EditorStatusChanged(status)))
        .width(Length::Fill);
    let content_type = field_input("application/json", &draft.content_type)
        .on_input(|ct| mine(MockMsg::EditorContentTypeChanged(ct)));

    let body = text_editor(&mock.body_editor)
        .on_action(|action| mine(MockMsg::EditorBodyEdited(action)))
        .placeholder("Response body")
        .font(MONO)
        .size(TEXT_SM)
        .height(BODY_HEIGHT)
        .padding(SPACE_XS + 2.0)
        .style(styles::scripts_editor);

    let save = button::button(t, "Save rule", Variant::Primary, Size::Compact)
        .on_press(mine(MockMsg::EditorSaveRequested));
    let cancel = button::button(t, "Cancel", Variant::Ghost, Size::Compact)
        .on_press(mine(MockMsg::EditorCancelRequested));

    let heading = if mock.editing.is_some() {
        "Edit rule"
    } else {
        "New rule"
    };
    column![
        text(heading)
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        path,
        hrow![method, status].spacing(SPACE_XS).align_y(Alignment::Center),
        content_type,
        body,
        hrow![save, cancel].spacing(SPACE_XS).align_y(Alignment::Center),
        text("A path ending in * matches by prefix. First matching rule wins.")
            .size(TEXT_CAPTION)
            .line_height(line(LINE_SM))
            .color(t.text_muted),
    ]
    .spacing(SPACE_XS)
    .into()
}
