use iced::widget::{column, image, row, text};
use iced::{Alignment, Element};

use crate::app::AppState;
use crate::message::{AppMsg, Message};
use crate::ui::components::Surface;
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::theme::{
    CONTROL_LG, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_LG, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

const LOGO: &[u8] = include_bytes!("../../../public/icon.png");
const REPOSITORY: &str = "https://github.com/nyawit-dev/nyawit-api-rust";
const ISSUES: &str = "https://github.com/nyawit-dev/nyawit-api-rust/issues";
const UPSTREAM_REPOSITORY: &str = "https://github.com/rust-man-org/rustman";

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let link = |label: &'static str, url: String| {
        button_on(t, Surface::Raised, label, Variant::Secondary, Size::Regular).on_press(Message::App(AppMsg::OpenUrl(url)))
    };
    let page = column![
        row![
            image(image::Handle::from_bytes(LOGO)).width(CONTROL_LG).height(CONTROL_LG),
            column![
                text(format!("Nyawit API {}", env!("CARGO_PKG_VERSION"))).size(TEXT_LG).font(UI_FONT_MEDIUM).color(t.text),
                text("A native API client. Everything stays on this machine: no account, no telemetry.")
                    .size(TEXT_SM)
                    .color(t.on_raised.text_muted),
            ]
            .spacing(SPACE_XS / 2.0),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center),
        row![
            link("Source on GitHub", REPOSITORY.to_owned()),
            link("Report a bug", ISSUES.to_owned()),
            link("Open log folder", state.data_dir.to_string_lossy().into_owned()),
            link("Upstream: Rustman", UPSTREAM_REPOSITORY.to_owned()),
        ]
        .spacing(SPACE_MD),
        text("Built in Rust with iced · Fork of Rustman by Animesh Chaudhri (MIT)")
            .size(TEXT_SM)
            .color(t.text_subtle),
    ]
    .spacing(SPACE_XL);
    #[cfg(feature = "self-update")]
    let page = page.push(updates(state, t));
    #[cfg(not(feature = "self-update"))]
    let page = {
        let _ = state;
        page
    };
    page.into()
}

#[cfg(feature = "self-update")]
fn updates<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    use crate::app::UpdateState;
    use crate::message::{SettingsMsg, UpdateMsg};
    let busy = matches!(state.update, UpdateState::Checking | UpdateState::Installing);
    let status = match &state.update {
        UpdateState::Idle => "Not checked yet",
        UpdateState::Checking => "Checking…",
        UpdateState::Available(_) => "An update is available",
        UpdateState::Installing => "Downloading the update…",
        UpdateState::Ready(_) => "Installed. Restart to use it.",
        UpdateState::UpToDate => "You're on the latest version",
        UpdateState::Failed(_) => "The last check failed",
    };
    let check = button_on(t, Surface::Raised, "Check for updates", Variant::Secondary, Size::Regular)
        .on_press_maybe((!busy).then_some(Message::Update(UpdateMsg::Check)));
    super::rows(
        t,
        vec![
            super::setting_row(t, "Updates", status, check),
            super::setting_row(
                t,
                "Check on launch",
                "Off means no network at all when Nyawit API starts.",
                super::switch(t, state.auto_check_updates, Message::Settings(SettingsMsg::AutoCheckUpdatesToggled)),
            ),
        ],
    )
}
