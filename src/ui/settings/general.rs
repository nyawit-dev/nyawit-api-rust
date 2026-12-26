use iced::widget::{column, container, row, text, text_editor, text_input};
use iced::{Background, Border, Element, Length};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{Message, SettingsMsg, WindowMsg};
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::{Surface, field};
use crate::ui::theme::{
    CONTROL_MD, HAIRLINE, LINE_SM, MONO, RADIUS_SM, SPACE_2XL, SPACE_MD, SPACE_XL, SPACE_XS,
    TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

use super::{rows, section, setting_row, switch};

const TIMEOUT_FIELD: f32 = 120.0;
const SCRIPT_HEIGHT: f32 = 120.0;

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let timeout = text_input("30000", &state.default_timeout_text)
        .on_input(|v| Message::Settings(SettingsMsg::DefaultTimeoutChanged(v)))
        .size(TEXT_SM)
        .padding([SPACE_XS + 1.0, SPACE_MD])
        .width(TIMEOUT_FIELD)
        .style(move |_, s| field::field_on(t, s, Surface::Raised));
    let scripts = column![
        script(
            t,
            t!("settings.general.pre_request_script").to_string(),
            text_editor(&state.global_pre_request_editor)
                .on_action(|a| { Message::Settings(SettingsMsg::GlobalPreRequestScriptEdited(a)) })
        ),
        script(
            t,
            t!("settings.general.test_script").to_string(),
            text_editor(&state.global_test_editor)
                .on_action(|a| { Message::Settings(SettingsMsg::GlobalTestScriptEdited(a)) })
        ),
    ]
    .spacing(SPACE_XL);
    column![
        rows(
            t,
            vec![
                setting_row(
                    t,
                    t!("settings.general.language").to_string(),
                    t!("settings.general.language_desc").to_string(),
                    language(t),
                ),
                setting_row(
                    t,
                    t!("settings.general.system_title_bar").to_string(),
                    t!("settings.general.system_title_bar_desc").to_string(),
                    switch(
                        t,
                        state.window_prefs.system_title_bar,
                        Message::Window(WindowMsg::SystemTitleBarToggled)
                    ),
                ),
                setting_row(
                    t,
                    "Always open request in new tab".to_owned(),
                    "Postman's setting: clicking a request in the sidebar always opens a new tab. Off, a click focuses the tab already open, as in Bruno."
                        .to_owned(),
                    switch(
                        t,
                        state.always_open_new_tab,
                        Message::Settings(SettingsMsg::AlwaysOpenNewTabToggled)
                    ),
                ),
                setting_row(
                    t,
                    "Reduce motion".to_owned(),
                    "Turns off icon hover/press animation everywhere. Also honoured from NYAWIT_REDUCED_MOTION=1 at launch."
                        .to_owned(),
                    switch(
                        t,
                        state.reduced_motion,
                        Message::Settings(SettingsMsg::ReducedMotionToggled)
                    ),
                ),
                setting_row(
                    t,
                    t!("settings.general.timeout").to_string(),
                    if state.timeout_overridden() {
                        t!("settings.general.timeout_desc_overridden").to_string()
                    } else {
                        t!("settings.general.timeout_desc").to_string()
                    },
                    container(timeout).height(CONTROL_MD).center_y(CONTROL_MD),
                ),
            ],
        ),
        section(
            t,
            t!("settings.general.global_scripts").to_string(),
            t!("settings.general.global_scripts_desc").to_string(),
            scripts,
        ),
    ]
    .spacing(SPACE_2XL)
    .into()
}

/// English / Indonesia, the current one filled. Two buttons rather than
/// a menu: there is no menu id to spare for this, and with two choices a
/// menu would only hide the alternative. The live locale is `crate::i18n`'s
/// global one (see `AppSession::locale`).
fn language<'a>(t: &'static Tokens) -> Element<'a, Message> {
    let current = crate::state::session::normalize_locale(crate::i18n::locale());
    row![
        language_button(
            t,
            "en",
            t!("settings.general.language_english").to_string(),
            current == "en"
        ),
        language_button(
            t,
            "id",
            t!("settings.general.language_indonesian").to_string(),
            current == "id"
        ),
    ]
    .spacing(SPACE_MD)
    .into()
}

fn language_button<'a>(
    t: &'static Tokens,
    locale: &'static str,
    label: String,
    on: bool,
) -> Element<'a, Message> {
    button(
        t,
        label,
        if on { Variant::Primary } else { Variant::Ghost },
        Size::Regular,
    )
    .on_press(Message::Settings(SettingsMsg::LocaleChanged(
        locale.to_owned(),
    )))
    .into()
}

fn script<'a>(
    t: &'static Tokens,
    label: impl iced::widget::text::IntoFragment<'a>,
    editor: text_editor::TextEditor<'a, iced::advanced::text::highlighter::PlainText, Message>,
) -> Element<'a, Message> {
    let editor = editor
        .font(MONO)
        .size(TEXT_SM)
        .height(Length::Fill)
        .padding(SPACE_MD)
        .style(move |_, status| text_editor::Style {
            background: Background::Color(t.surface),
            border: Border {
                color: field::field_border(
                    t,
                    Surface::Raised,
                    !matches!(
                        status,
                        text_editor::Status::Active | text_editor::Status::Disabled
                    ),
                ),
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            placeholder: t.text_subtle,
            value: t.text,
            selection: field::selection(t),
        });
    column![
        text(label)
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .font(UI_FONT_MEDIUM)
            .color(t.on_raised.text_muted),
        container(editor).height(SCRIPT_HEIGHT),
    ]
    .spacing(SPACE_XS + 2.0)
    .into()
}
