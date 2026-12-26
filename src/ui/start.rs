//! The first-run Start card, shown in place of the URL row and panes while
//! the workspace is empty.

use iced::widget::{Space, column, container, image, row, text};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::message::{AppMsg, GitMsg, ImportMsg, Message, RequestMsg, WorkspaceMsg};
use crate::state::git::GitBottomTab;
use crate::ui::components::kbd::{KeyCap, kbd};
use crate::ui::components::{Surface, card};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, HAIRLINE, ICON_MD, LINE_LG, LINE_MD, MONO, RADIUS_SM, SPACE_2XL, SPACE_LG,
    SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT_MEDIUM, line,
};

pub const SAMPLE_URL: &str = "https://httpbin.org/json";
const WIDTH: f32 = 480.0;
const ROW: f32 = 52.0;
/// The card sits a little above the middle of the pane area.
const LIFT: f32 = 24.0;

pub fn view<'a>(t: &'a Tokens) -> Element<'a, Message> {
    let head = row![
        image(icons::logo_handle())
            .width(CONTROL_LG)
            .height(CONTROL_LG),
        column![
            text(crate::i18n::tr("Get started"))
                .size(TEXT_XL)
                .line_height(line(LINE_LG))
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(crate::i18n::tr(
                "Everything stays on this machine. No account, no telemetry."
            ))
            .size(TEXT_MD)
            .line_height(line(LINE_MD))
            .color(t.text_muted),
        ],
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    let rows = column![
        action(
            t,
            icons::file_plus(),
            "New request",
            detail(t, crate::i18n::tr("Type a URL in the bar above")),
            crate::ui::settings::shortcuts::active_display("focus_url"),
            Message::App(AppMsg::FocusUrlBar),
        ),
        action(
            t,
            icons::curl(),
            "Import cURL",
            detail(t, crate::i18n::tr("Paste a cURL or HTTPie command")),
            crate::ui::settings::shortcuts::active_display("import_curl"),
            Message::Request(RequestMsg::ImportFromClipboard),
        ),
        action(
            t,
            icons::file_input(),
            "Import collection",
            detail(
                t,
                crate::i18n::tr("Bruno (.yml/.bru), Postman, OpenAPI or Nyawit API")
            ),
            None,
            Message::Request(RequestMsg::OpenImportDialog),
        ),
        action(
            t,
            icons::folder(),
            "Open collection folder…",
            detail(
                t,
                crate::i18n::tr("Bruno YAML / .bru folder (migrates .bru to YAML)")
            ),
            None,
            Message::Workspace(WorkspaceMsg::CollectionFolderPick),
        ),
        action(
            t,
            icons::folder_git(),
            "Clone Git repository",
            detail(
                t,
                crate::i18n::tr("Clone a Bruno / OpenCollection repo from Git")
            ),
            None,
            Message::Git(GitMsg::SelectGitBottomTab(GitBottomTab::Repositories)),
        ),
        action(
            t,
            icons::play(),
            "Try a sample request",
            text(format!("GET {SAMPLE_URL}"))
                .size(TEXT_SM)
                .font(MONO)
                .color(t.text_muted)
                .into(),
            None,
            Message::Import(ImportMsg::SampleRequested),
        ),
    ];
    let foot = column![
        container(Space::new().width(Length::Fill).height(HAIRLINE)).style(move |_| {
            container::Style {
                background: Some(Background::Color(t.border)),
                ..Default::default()
            }
        }),
        row![
            kbd(
                t,
                KeyCap::Text(crate::ui::settings::shortcuts::active_display_static(
                    "command_palette"
                )),
                Surface::Canvas
            ),
            text(crate::i18n::tr("searches requests and runs any command"))
                .size(TEXT_SM)
                .color(t.text_muted),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_LG);
    let content = column![
        container(head).padding(Padding {
            left: SPACE_MD,
            right: SPACE_MD,
            bottom: SPACE_XL,
            ..Padding::ZERO
        }),
        rows,
        container(foot).padding(Padding {
            left: SPACE_MD,
            right: SPACE_MD,
            top: SPACE_LG,
            ..Padding::ZERO
        }),
    ];
    let card = card::card(t, content).width(WIDTH).padding(Padding {
        top: SPACE_2XL,
        right: SPACE_XL,
        bottom: SPACE_XL,
        left: SPACE_XL,
    });
    let wrapped = container(card)
        .center_x(Length::Fill)
        .padding(Padding {
            top: SPACE_2XL,
            right: SPACE_2XL,
            bottom: SPACE_2XL + LIFT,
            left: SPACE_2XL,
        });
    container(
        crate::ui::components::scroll::vertical(t, wrapped)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .center_y(Length::Fill)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn detail<'a>(t: &'a Tokens, s: &'static str) -> Element<'a, Message> {
    text(s).size(TEXT_SM).color(t.text_muted).into()
}

fn action<'a>(
    t: &'a Tokens,
    icon: iced::widget::Text<'a>,
    title: &'static str,
    detail: Element<'a, Message>,
    keys: Option<String>,
    on_press: Message,
) -> Element<'a, Message> {
    let tile = container(icon.size(ICON_MD).color(t.accent_text))
        .center_x(CONTROL_LG)
        .center_y(CONTROL_LG)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });
    let mut content = row![
        tile,
        column![
            text(crate::i18n::tr(title))
                .size(TEXT_MD)
                .line_height(line(LINE_MD))
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            detail
        ]
        .width(Length::Fill),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    if let Some(keys) = keys {
        content = content.push(kbd(t, KeyCap::Owned(keys), Surface::Canvas));
    }
    iced::widget::button(container(content).center_y(Length::Fill))
        .on_press(on_press)
        .width(Length::Fill)
        .height(ROW)
        .padding([0.0, SPACE_MD])
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: matches!(status, Status::Hovered | Status::Pressed)
                    .then_some(Background::Color(t.surface_hover)),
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
