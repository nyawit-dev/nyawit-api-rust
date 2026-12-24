use iced::widget::{column, image, row, text};
use iced::{Alignment, Element};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{AppMsg, Message};
use crate::ui::components::Surface;
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_LG, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

const REPOSITORY: &str = "https://github.com/nyawit-dev/nyawit-api-rust";
const ISSUES: &str = "https://github.com/nyawit-dev/nyawit-api-rust/issues";
const UPSTREAM_REPOSITORY: &str = "https://github.com/rust-man-org/rustman";

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let link = |label: String, url: String| {
        button_on(t, Surface::Raised, label, Variant::Secondary, Size::Regular)
            .on_press(Message::App(AppMsg::OpenUrl(url)))
    };
    let page = column![
        row![
            image(icons::logo_handle())
                .width(CONTROL_LG)
                .height(CONTROL_LG),
            column![
                text(format!("Nyawit API {}", env!("CARGO_PKG_VERSION")))
                    .size(TEXT_LG)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
                text(t!("settings.about.tagline").to_string())
                    .size(TEXT_SM)
                    .color(t.on_raised.text_muted),
            ]
            .spacing(SPACE_XS / 2.0),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center),
        row![
            link(
                t!("settings.about.source_github").to_string(),
                REPOSITORY.to_owned()
            ),
            link(
                t!("settings.about.report_bug").to_string(),
                ISSUES.to_owned()
            ),
            link(
                t!("settings.about.open_log_folder").to_string(),
                state.data_dir.to_string_lossy().into_owned()
            ),
            link(
                t!("settings.about.upstream_rustman").to_string(),
                UPSTREAM_REPOSITORY.to_owned()
            ),
        ]
        .spacing(SPACE_MD),
        text(t!("settings.about.built_with").to_string())
            .size(TEXT_SM)
            .color(t.text_subtle),
    ]
    .spacing(SPACE_XL);
    #[cfg(feature = "self-update")]
    let page = page.push(updates(state, t));
    #[cfg(not(feature = "self-update"))]
    let page = {
        let _ = state;
        // Package-manager builds compile the updater out; say so plainly
        // instead of silently dropping the card, so the user knows where
        // updates (and rollback) come from.
        page.push(super::rows(
            t,
            vec![super::setting_row(
                t,
                t!("settings.about.updates").to_string(),
                t!("settings.about.updates_package_manager_desc").to_string(),
                text(t!("settings.about.updates_package_manager").to_string())
                    .size(TEXT_SM)
                    .color(t.text_subtle),
            )],
        ))
    };
    page.into()
}

#[cfg(feature = "self-update")]
fn updates<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    use crate::app::UpdateState;
    use crate::message::{SettingsMsg, UpdateMsg};
    let busy = matches!(
        state.update,
        UpdateState::Checking | UpdateState::Installing(_)
    );
    let status = match &state.update {
        UpdateState::Idle => t!("settings.about.update_not_checked").to_string(),
        UpdateState::Checking => t!("settings.about.update_checking").to_string(),
        UpdateState::Available(info) => format!("Nyawit API {} is available.", info.version),
        UpdateState::Installing(stage) => match stage {
            crate::app::InstallStage::Downloading {
                downloaded,
                total: Some(total),
            } if *total > 0 => {
                let pct = ((*downloaded as f32 / *total as f32).clamp(0.0, 1.0) * 100.0).round();
                format!("Downloading update… {pct:.0}%")
            }
            crate::app::InstallStage::Downloading { .. } => {
                t!("settings.about.update_downloading").to_string()
            }
            crate::app::InstallStage::Verifying => "Verifying checksum…".to_owned(),
            crate::app::InstallStage::Replacing => "Installing update…".to_owned(),
        },
        UpdateState::Ready(_) => t!("settings.about.update_installed").to_string(),
        UpdateState::RolledBack => t!("settings.about.rolled_back").to_string(),
        UpdateState::UpToDate => t!("settings.about.update_up_to_date").to_string(),
        UpdateState::Failed(_) => t!("settings.about.update_failed").to_string(),
    };
    let check = button_on(
        t,
        Surface::Raised,
        t!("settings.about.check_updates").to_string(),
        Variant::Secondary,
        Size::Regular,
    )
    .on_press_maybe((!busy).then_some(Message::Update(UpdateMsg::Check)));
    // The rollback button only works when the last update actually kept
    // a previous binary; without one the row explains why instead of
    // offering a button that can only fail.
    let has_previous = crate::services::update::previous_binary().is_some();
    let rollback_hint = if has_previous {
        t!("settings.about.rollback_hint").to_string()
    } else {
        t!("settings.about.rollback_unavailable").to_string()
    };
    let rollback = button_on(
        t,
        Surface::Raised,
        t!("settings.about.rollback_button").to_string(),
        Variant::Secondary,
        Size::Regular,
    )
    .on_press_maybe((has_previous && !busy).then_some(Message::Update(UpdateMsg::Rollback)));
    super::rows(
        t,
        vec![
            super::setting_row(t, t!("settings.about.updates").to_string(), status, check),
            super::setting_row(
                t,
                t!("settings.about.rollback").to_string(),
                rollback_hint,
                rollback,
            ),
            super::setting_row(
                t,
                t!("settings.about.check_on_launch").to_string(),
                t!("settings.about.check_on_launch_desc").to_string(),
                super::switch(
                    t,
                    state.auto_check_updates,
                    Message::Settings(SettingsMsg::AutoCheckUpdatesToggled),
                ),
            ),
        ],
    )
}
