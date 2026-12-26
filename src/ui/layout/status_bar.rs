use std::time::Duration;

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::app::AppState;
#[cfg(feature = "self-update")]
use crate::message::UpdateMsg;
use crate::message::{AppMsg, GitMsg, Message};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::tooltip::{tooltip, tooltip_at};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, MONO, RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS, STATUS_BAR_HEIGHT,
    TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens,
};
use crate::ui::widgets::toast_timer::toast_timer;

/// Messages longer than this also get the full text on hover.
const LONG_MESSAGE: usize = 80;

/// How a status message should read. Code that raises a toast sets
/// the tone explicitly (`AppState::set_status`); only legacy direct
/// assignments to `status_message` fall back to inference from the
/// wording in `tone_of`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Still working ("Parsing 2 MB command…"): muted, never auto-dismissed.
    Progress,
    Success,
    Info,
    /// Nothing went wrong, but nothing happened either ("Clipboard is empty.").
    Warning,
    Error,
}

impl From<crate::state::toast::ToastTone> for Tone {
    fn from(tone: crate::state::toast::ToastTone) -> Self {
        use crate::state::toast::ToastTone as T;
        match tone {
            T::Progress => Tone::Progress,
            T::Success => Tone::Success,
            T::Info => Tone::Info,
            T::Warning => Tone::Warning,
            T::Error => Tone::Error,
        }
    }
}

pub(crate) fn tone_of(msg: &str) -> Tone {
    let lower = msg.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    if has(&[
        "error",
        "could not",
        "couldn't",
        "can't",
        "cannot",
        "failed",
        "invalid",
        "not valid",
        "isn't",
        "too large",
        "past the",
        "dropped",
    ]) {
        Tone::Error
    } else if msg.trim_end().ends_with('…') || msg.trim_end().ends_with("...") {
        Tone::Progress
    } else if has(&["nothing", "empty", "only ", "no nyawit"])
        || lower.trim_end_matches(['.', '!']).ends_with(" first")
    {
        Tone::Warning
    } else {
        Tone::Success
    }
}

/// How long a toast stays up. Errors linger so they can actually be read;
/// progress lines stay until the work that set them replaces them.
fn ttl(tone: Tone) -> Option<Duration> {
    match tone {
        Tone::Progress => None,
        Tone::Success | Tone::Info => Some(Duration::from_secs(4)),
        Tone::Warning => Some(Duration::from_secs(6)),
        Tone::Error => Some(Duration::from_secs(10)),
    }
}

/// A status toast: it dismisses itself after a while, by tone.
fn status_message<'a>(
    msg: &'a str,
    explicit: Option<crate::state::toast::ToastTone>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let tone = explicit.map_or_else(|| tone_of(msg), Tone::from);
    let content = status_line(msg, tone, t);
    match ttl(tone) {
        Some(ttl) => toast_timer(
            content,
            msg,
            ttl,
            Message::App(AppMsg::DismissStatus(msg.to_owned())),
        ),
        None => content,
    }
}

fn status_line<'a>(msg: &'a str, tone: Tone, t: &'a Tokens) -> Element<'a, Message> {
    let (color, glyph) = match tone {
        Tone::Progress => (t.text_muted, icons::timer()),
        Tone::Success => (t.status.success, icons::check()),
        Tone::Info => (t.accent_text, icons::info()),
        Tone::Warning => (t.status.warning, icons::alert()),
        Tone::Error => (t.status.error, icons::alert()),
    };
    // One line only; a multi-line message shows its first line and the
    // whole text on hover.
    let first_line = msg.lines().next().unwrap_or("").trim_end();
    let multi_line = msg.lines().nth(1).is_some();
    let mut line = row![
        glyph.size(TEXT_SM).color(color),
        text(first_line)
            .size(TEXT_SM)
            .color(color)
            .wrapping(iced_core::text::Wrapping::None),
    ]
    .spacing(SPACE_XS + 2.0)
    .align_y(Alignment::Center);
    if multi_line {
        line = line.push(text(crate::i18n::tr("…")).size(TEXT_SM).color(color));
    }
    if multi_line || msg.len() > LONG_MESSAGE {
        tooltip_at(
            t,
            line,
            crate::services::format::head_capped(msg, crate::consts::HOVER_TIP_BYTES),
            None,
            iced::widget::tooltip::Position::Top,
        )
    } else {
        line.into()
    }
}

/// The bottom bar, carrying Git's widgets as `IntelliJ`'s status bar
/// does: the branch (click for the branch popup), ahead/behind with
/// Pull and Push (each asking in its own dialog), a conflicts flag
/// when files wait to be settled, and the Log toggle for the bottom
/// Git tool window. Any status line follows; the bell and version
/// cluster sits on the right, each opening its own panel.
pub(super) fn status_bar<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let mut left = row![].spacing(SPACE_MD).align_y(Alignment::Center);
    if let Some(branch) = &state.git_branch {
        left = left.push(branch_widget(state, t, branch));
    }
    if let Some(status) = state
        .git_status
        .as_ref()
        .filter(|status| status.remote_url.is_some())
    {
        let idle = !state.git.jobs.is_busy();
        left = left.push(
            text(crate::ui::sidebar::git::sync_counts(
                status.ahead,
                status.behind,
            ))
            .size(TEXT_SM)
            .color(t.text_muted),
        );
        left = left.push(tooltip(
            t,
            icon_button(t, icons::pull(), IconSize::Small)
                .on_press_maybe(idle.then_some(Message::Git(GitMsg::AskPull))),
            "Pull (update from remote)",
            None,
        ));
        left = left.push(tooltip(
            t,
            icon_button(t, icons::push(), IconSize::Small)
                .on_press_maybe(idle.then_some(Message::Git(GitMsg::AskPush))),
            "Push (send to remote)",
            None,
        ));
    }
    if let Some(first) = state.git.conflicts.first() {
        let count = state.git.conflicts.len();
        left = left.push(tooltip(
            t,
            iced::widget::button(
                row![
                    icons::alert().size(TEXT_SM).color(t.status.error),
                    text(format!("{count} conflict(s)"))
                        .size(TEXT_SM)
                        .color(t.status.error),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            )
            .padding([2.0, SPACE_MD])
            .style(move |_, status| {
                use iced::widget::button::Status;
                iced::widget::button::Style {
                    background: matches!(status, Status::Hovered | Status::Pressed)
                        .then_some(Background::Color(t.hover)),
                    text_color: t.status.error,
                    border: iced::Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
            .on_press(Message::Git(GitMsg::OpenConflict(first.path.clone()))),
            "Files changed on both sides — click to settle the first one",
            None,
        ));
    }
    left = left.push(log_toggle(state, t));
    if let Some(crate::state::workspaces::BruMigrationDialog::Progress {
        folders,
        folder_index,
        stage,
        done,
        total,
        current,
        ..
    }) = &state.bru_migration_dialog
    {
        let stage_text = match stage {
            nyawit_store::collection_folder::BruMigrationStage::Scanning => "Scanning .bru",
            nyawit_store::collection_folder::BruMigrationStage::Reading => "Reading .bru",
            nyawit_store::collection_folder::BruMigrationStage::BackingUp => "Backing up .bru",
            nyawit_store::collection_folder::BruMigrationStage::WritingYaml => "Writing YAML",
            nyawit_store::collection_folder::BruMigrationStage::RemovingBru => "Removing .bru",
            nyawit_store::collection_folder::BruMigrationStage::Verifying => "Verifying",
        };
        let label = if folders.len() > 1 {
            format!(
                "{stage_text} ({}/{}) {done}/{total}",
                folder_index + 1,
                folders.len()
            )
        } else {
            format!("{stage_text} {done}/{total}")
        };
        let denom = (*total).max(1) as f32;
        let frac = (*done).min((*total).max(1)) as f32 / denom;
        let bar_w = 64.0;
        let fill_w = (bar_w * frac).max(if *done > 0 { 2.0 } else { 0.0 });
        let mini_bar = container(container(Space::new().width(fill_w).height(4.0)).style(
            move |_| container::Style {
                background: Some(Background::Color(t.accent_fill)),
                border: iced::Border {
                    radius: 2.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        ))
        .width(bar_w)
        .height(4.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.hover)),
            border: iced::Border {
                radius: 2.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let cancel_btn =
            iced::widget::button(text("Cancel").size(TEXT_CAPTION).color(t.error_fill))
                .padding([1.0, 6.0])
                .style(move |_, status| {
                    let hovered = matches!(
                        status,
                        iced::widget::button::Status::Hovered
                            | iced::widget::button::Status::Pressed
                    );
                    iced::widget::button::Style {
                        background: hovered.then_some(Background::Color(t.error_soft)),
                        text_color: t.error_fill,
                        border: iced::Border {
                            color: iced::Color {
                                a: 0.4,
                                ..t.error_fill
                            },
                            width: HAIRLINE,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    }
                })
                .on_press(Message::Workspace(
                    crate::message::WorkspaceMsg::BruMigrationCancelled,
                ));
        let mut pill = row![
            mini_bar,
            text(label).size(TEXT_CAPTION).font(MONO).color(t.text)
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center);
        if !current.is_empty() {
            pill = pill.push(
                text(current.clone())
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(t.text_subtle),
            );
        }
        pill = pill.push(cancel_btn);
        left = left.push(pill);
    }
    if let Some(error) = &state.storage_error {
        left = left.push(status_line(error, Tone::Error, t));
    }
    if let Some(msg) = state
        .status_message
        .as_deref()
        .filter(|m| !m.trim().is_empty())
    {
        let explicit = crate::state::toast::ToastTone::for_text(state.status_tone.as_ref(), msg);
        left = left.push(status_message(msg, explicit, t));
    }
    let bar = row![container(left).width(Length::Fill).clip(true)]
        .align_y(Alignment::Center)
        .height(STATUS_BAR_HEIGHT - HAIRLINE)
        .padding(Padding {
            left: SPACE_LG,
            right: SPACE_MD,
            ..Padding::ZERO
        });
    let bar = bar.push(crate::ui::settings::network::tls_chip(state, t));
    let bar =
        if let Some((ext_id, tree)) = state.sidebar.extension_component_slots.get("status.badge") {
            let on_action = |action_id: String| {
                Message::Sidebar(crate::message::SidebarMsg::ExtensionUiEvent {
                    extension_id: ext_id.clone(),
                    view_id: "status.badge".to_owned(),
                    action_id,
                })
            };
            bar.push(crate::ui::sidebar::ext_ui_renderer::render_component_slot(
                state.tokens(),
                "status.badge",
                tree,
                &on_action,
            ))
        } else {
            bar
        };
    let bar = bar.push(version_cluster(state, t));
    container(bar)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            text_color: Some(t.text_muted),
            ..Default::default()
        })
        .width(Length::Fill)
        .into()
}

/// The branch widget: the current branch, opening the branch popup
/// above the status bar on click.
fn branch_widget<'a>(state: &'a AppState, t: &'a Tokens, branch: &'a str) -> Element<'a, Message> {
    let open = state.git.branch_popup_open;
    tooltip(
        t,
        iced::widget::button(
            row![
                icons::git_branch().size(TEXT_SM).color(t.text_muted),
                text(branch).size(TEXT_SM).font(MONO).color(t.text),
                icons::chevron_up().size(TEXT_CAPTION).color(t.text_muted),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .padding([2.0, SPACE_MD])
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: (open || matches!(status, Status::Hovered | Status::Pressed))
                    .then_some(Background::Color(t.hover)),
                text_color: t.text,
                border: iced::Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .on_press(Message::Git(GitMsg::ToggleBranchPopup)),
        "Branches — click to switch or create one",
        None,
    )
}

/// The Log toggle: opens and closes the bottom Git tool window.
fn log_toggle<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let open = state.git.log_open;
    tooltip(
        t,
        iced::widget::button(
            row![
                icons::history().size(TEXT_SM).color(t.text_muted),
                text(crate::i18n::tr("Log")).size(TEXT_SM).color(t.text),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        )
        .padding([2.0, SPACE_MD])
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: (open || matches!(status, Status::Hovered | Status::Pressed))
                    .then_some(Background::Color(t.hover)),
                text_color: t.text,
                border: iced::Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .on_press(Message::Git(GitMsg::ToggleGitLog)),
        "Git Log — history and repositories, along the bottom",
        None,
    )
}

/// The bottom-right cluster: the notifications bell (with an unread
/// count) and the running version, as two separate buttons. The
/// bell opens the notifications panel; the version opens the
/// version & updates panel.
fn version_cluster<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let unread = state.notifications.iter().filter(|n| !n.read).count();
    let mut bell = row![icons::bell().size(TEXT_SM).color(if unread > 0 {
        t.accent_text
    } else {
        t.text_muted
    }),]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    if unread > 0 {
        bell = bell.push(
            container(
                text(if unread > 99 {
                    "99+".to_owned()
                } else {
                    unread.to_string()
                })
                .size(TEXT_CAPTION)
                .color(t.on_accent),
            )
            .padding([0.0, SPACE_XS + 2.0])
            .style(move |_| container::Style {
                background: Some(Background::Color(t.accent_fill)),
                border: iced::Border {
                    radius: RADIUS_LG.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        );
    }
    let cluster_button = |content: iced::widget::Row<'a, Message>, open: bool| {
        iced::widget::button(content)
            .padding([2.0, SPACE_MD])
            .style(move |_, status| {
                use iced::widget::button::Status;
                iced::widget::button::Style {
                    background: (open || matches!(status, Status::Hovered | Status::Pressed))
                        .then_some(Background::Color(t.hover)),
                    text_color: t.text,
                    border: iced::Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
    };
    row![
        tooltip(
            t,
            cluster_button(bell, state.notifications_panel_open)
                .on_press(Message::App(AppMsg::ToggleNotificationsPanel)),
            "Notifications",
            None,
        ),
        tooltip(
            t,
            cluster_button(
                row![
                    text(concat!("v", env!("CARGO_PKG_VERSION")))
                        .size(TEXT_SM)
                        .font(MONO)
                        .color(t.text),
                    icons::chevron_up().size(TEXT_CAPTION).color(t.text_muted),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
                state.version_panel_open,
            )
            .on_press(Message::App(AppMsg::ToggleVersionPanel)),
            "Version and updates",
            None,
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center)
    .into()
}

/// One GitHub release/announcement card inside the notifications panel.
fn notification_line<'a>(
    notification: &'a crate::app::Notification,
    t: &'static Tokens,
) -> Element<'a, Message> {
    use crate::app::NotificationKind;
    let badge_color = match notification.kind {
        NotificationKind::Info => t.accent_text,
        NotificationKind::Warning => t.status.warning,
        NotificationKind::Security => t.error_fill,
    };
    let badge_bg = match notification.kind {
        NotificationKind::Info => t.accent_soft,
        NotificationKind::Warning => iced::Color {
            a: 0.14,
            ..t.status.warning
        },
        NotificationKind::Security => t.error_soft,
    };
    let kind_badge = container(
        text(notification.kind.label())
            .size(TEXT_CAPTION - 1.0)
            .font(crate::ui::theme::UI_FONT_MEDIUM)
            .color(badge_color),
    )
    .padding([1.0, 6.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(badge_bg)),
        border: iced::Border {
            color: iced::Color {
                a: 0.4,
                ..badge_color
            },
            width: HAIRLINE,
            radius: 999.0.into(),
        },
        ..Default::default()
    });
    let mut head = row![
        icons::sparkles_element(TEXT_SM, badge_color),
        kind_badge,
        text(notification.title.clone())
            .size(TEXT_SM)
            .font(crate::ui::theme::UI_FONT_MEDIUM)
            .color(t.text)
            .width(Length::Fill),
    ]
    .spacing(SPACE_XS + 2.0)
    .align_y(Alignment::Center);
    if !notification.published_at.is_empty() {
        head = head.push(
            text(notification.published_at.clone())
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
        );
    }
    let mut card_col = column![head].spacing(SPACE_XS);
    if !notification.body.is_empty() {
        card_col = card_col.push(
            text(notification.body.clone())
                .size(TEXT_CAPTION)
                .color(t.text_muted)
                .width(Length::Fill)
                .wrapping(iced_core::text::Wrapping::WordOrGlyph),
        );
    }
    if let Some(url) = &notification.url {
        let open_url = url.clone();
        card_col = card_col.push(
            text("View on GitHub ↗")
                .size(TEXT_CAPTION)
                .color(t.accent_text),
        );
        return iced::widget::button(card_col)
            .on_press(Message::App(AppMsg::OpenNotificationUrl(open_url)))
            .width(Length::Fill)
            .padding([SPACE_MD, SPACE_MD])
            .style(move |_, status| {
                use iced::widget::button::Status;
                let hovered = matches!(status, Status::Hovered | Status::Pressed);
                iced::widget::button::Style {
                    background: Some(Background::Color(if hovered { t.hover } else { t.surface })),
                    text_color: t.text,
                    border: iced::Border {
                        color: if hovered { t.accent_fill } else { t.border },
                        width: HAIRLINE,
                        radius: RADIUS_SM.into(),
                    },
                    ..Default::default()
                }
            })
            .into();
    }
    container(card_col)
        .width(Length::Fill)
        .padding([SPACE_MD, SPACE_MD])
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: iced::Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The card both bottom-right panels share: 360 wide, raised,
/// hairline border and shadow, floating above the cluster.
fn status_panel_card<'a>(
    body: iced::widget::Column<'a, Message>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    container(body)
        .width(360.0)
        .padding(SPACE_LG)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            text_color: Some(t.text),
            border: iced::Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_LG.into(),
            },
            // No blurred shadow: the tiny-skia fallback renderer
            // draws a quad's shadow pixmap without the damage clip
            // mask, so every partial redraw darkens the panel
            // interior that was not repainted (the env-menu
            // footer and palette list turned black over time).
            // Elevation reads from the border and raised surface.
            shadow: iced::Shadow::default(),
            ..Default::default()
        })
        .into()
}

/// The version panel above the bottom-right cluster: the running
/// version and the update state with its one action (check, install
/// or restart). Notifications live in their own panel.
#[cfg_attr(not(feature = "self-update"), allow(unused_mut))]
pub(super) fn version_panel<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    // Header: name and running version.
    let mut body = column![
        row![
            text(crate::i18n::tr("Nyawit API"))
                .size(TEXT_MD)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            text(concat!("v", env!("CARGO_PKG_VERSION")))
                .size(TEXT_SM)
                .font(MONO)
                .color(t.text_muted),
            icon_button(t, icons::close(), IconSize::Small)
                .on_press(Message::App(AppMsg::ToggleVersionPanel)),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD);

    // Update state and its action.
    #[cfg(feature = "self-update")]
    {
        use crate::app::{InstallStage, UpdateState};
        use crate::ui::components::Surface;
        use crate::ui::components::button::{Size, Variant, button_on};
        type UpdateLine<'a> = (
            String,
            Option<(&'a str, UpdateMsg)>,
            Option<f32>,
            Option<String>,
        );
        let format_mb = |bytes: u64| format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0));
        let (line, action, progress, release_url): UpdateLine<'_> = match &state.update {
            UpdateState::Idle => (
                match &state.chrome.update_check_error {
                    Some(err) => format!("Update check failed: {err}"),
                    None => crate::i18n::tr("Check for a newer release.").to_owned(),
                },
                Some(("Check for updates", UpdateMsg::Check)),
                None,
                None,
            ),
            UpdateState::Checking => (
                crate::i18n::tr("Checking GitHub for updates…").to_owned(),
                None,
                None,
                None,
            ),
            UpdateState::Available(info) => {
                let size_note = info.size.map_or_default(|b| format!(" ({})", format_mb(b)));
                (
                    format!("Nyawit API {} is available{size_note}.", info.version),
                    Some(("Download & install", UpdateMsg::Install)),
                    None,
                    info.html_url.clone(),
                )
            }
            UpdateState::Installing(stage) => match stage {
                InstallStage::Downloading { downloaded, total } => match total {
                    Some(total) if *total > 0 => {
                        let ratio = (*downloaded as f32 / *total as f32).clamp(0.0, 1.0);
                        let pct = (ratio * 100.0).round() as u32;
                        (
                            format!(
                                "Downloading update… {pct}% ({} / {})",
                                format_mb(*downloaded),
                                format_mb(*total)
                            ),
                            None,
                            Some(ratio),
                            None,
                        )
                    }
                    _ => (
                        format!("Downloading update… {}", format_mb(*downloaded)),
                        None,
                        None,
                        None,
                    ),
                },
                InstallStage::Verifying => (
                    "Verifying SHA-256 checksum…".to_owned(),
                    None,
                    Some(1.0),
                    None,
                ),
                InstallStage::Replacing => ("Installing update…".to_owned(), None, Some(1.0), None),
            },
            UpdateState::Ready(version) => (
                crate::i18n::tr_format(
                    "Nyawit API {version} is installed.",
                    &[("version", version.clone())],
                ),
                Some(("Restart to update", UpdateMsg::Restart)),
                Some(1.0),
                None,
            ),
            UpdateState::RolledBack => (
                "Rolled back to the previous version.".to_owned(),
                Some(("Restart to roll back", UpdateMsg::Restart)),
                None,
                None,
            ),
            UpdateState::UpToDate => (
                crate::i18n::tr("You are on the latest version.").to_owned(),
                Some(("Check again", UpdateMsg::Check)),
                None,
                None,
            ),
            UpdateState::Failed(err) => (
                crate::i18n::tr_format("Update failed: {error}", &[("error", err.clone())]),
                Some(("Retry", UpdateMsg::Check)),
                None,
                None,
            ),
        };
        let mut update_row = row![
            icons::update().size(TEXT_SM).color(t.accent_text),
            container(
                text(line)
                    .size(TEXT_SM)
                    .color(t.text)
                    .wrapping(iced_core::text::Wrapping::WordOrGlyph),
            )
            .width(Length::Fill),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
        if let Some((label, msg)) = action {
            update_row = update_row.push(
                button_on(t, Surface::Raised, label, Variant::Secondary, Size::Compact)
                    .on_press(Message::Update(msg)),
            );
        }
        body = body.push(update_row);
        if let Some(ratio) = progress {
            let filled = ((ratio * 100.0).round() as u16).min(100);
            let remaining = 100 - filled;
            let mut bar = row![].height(Length::Fixed(6.0)).width(Length::Fill);
            if filled > 0 {
                bar = bar.push(
                    container(Space::new().width(Length::Fill).height(Length::Fixed(6.0)))
                        .width(Length::FillPortion(filled))
                        .style(move |_| container::Style {
                            background: Some(Background::Color(t.accent_fill)),
                            border: iced::Border {
                                radius: 999.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                );
            }
            if remaining > 0 {
                bar = bar.push(Space::new().width(Length::FillPortion(remaining)));
            }
            body = body.push(
                container(bar)
                    .width(Length::Fill)
                    .height(Length::Fixed(6.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(t.border)),
                        border: iced::Border {
                            radius: 999.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            );
        }
        if let Some(url) = release_url {
            body = body.push(
                iced::widget::button(
                    text("View release notes on GitHub ↗")
                        .size(TEXT_CAPTION)
                        .color(t.accent_text),
                )
                .padding(0)
                .style(move |_, _| iced::widget::button::Style {
                    text_color: t.accent_text,
                    ..Default::default()
                })
                .on_press(Message::App(AppMsg::OpenNotificationUrl(url))),
            );
        }
        if crate::services::update::previous_binary().is_some()
            && !matches!(
                state.update,
                UpdateState::Checking | UpdateState::Installing(_) | UpdateState::RolledBack
            )
        {
            body = body.push(
                row![
                    text("Previous version available")
                        .size(TEXT_CAPTION)
                        .color(t.text_muted),
                    Space::new().width(Length::Fill),
                    button_on(
                        t,
                        Surface::Raised,
                        "Roll back",
                        Variant::Ghost,
                        Size::Compact,
                    )
                    .on_press(Message::Update(UpdateMsg::Rollback)),
                ]
                .align_y(Alignment::Center),
            );
        }
    }
    #[cfg(not(feature = "self-update"))]
    let _ = state;

    status_panel_card(body, t)
}

/// The notifications panel above the bottom-right cluster: GitHub releases
/// and announcements, Bruno-style. Local transient toasts stay in the status bar.
pub(super) fn notifications_panel<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    use crate::ui::components::Surface;
    use crate::ui::components::button::{Size, Variant, button_on};

    let mut header = row![
        text(if state.notifications.is_empty() {
            "Releases & News".to_owned()
        } else {
            format!("Releases & News ({})", state.notifications.len())
        })
        .size(TEXT_MD)
        .font(crate::ui::theme::UI_FONT_MEDIUM)
        .color(t.text),
        Space::new().width(Length::Fill),
        tooltip(
            t,
            icon_button(t, icons::refresh(), IconSize::Small).on_press_maybe(
                (!state.notifications_loading)
                    .then_some(Message::App(AppMsg::RefreshNotifications)),
            ),
            "Refresh from GitHub",
            None,
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    if !state.notifications.is_empty() {
        header = header.push(
            button_on(t, Surface::Raised, "Clear", Variant::Ghost, Size::Compact)
                .on_press(Message::App(AppMsg::ClearNotifications)),
        );
    }
    header = header.push(
        icon_button(t, icons::close(), IconSize::Small)
            .on_press(Message::App(AppMsg::ToggleNotificationsPanel)),
    );
    let mut body = column![header].spacing(SPACE_MD);
    if state.notifications_loading && state.notifications.is_empty() {
        body = body.push(
            text("Fetching announcements from GitHub…")
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    } else if let Some(err) = &state.notifications_error
        && state.notifications.is_empty()
    {
        body = body.push(
            column![
                text(format!("Could not load GitHub notifications: {err}"))
                    .size(TEXT_SM)
                    .color(t.status.error)
                    .wrapping(iced_core::text::Wrapping::WordOrGlyph),
                button_on(
                    t,
                    Surface::Raised,
                    "Retry",
                    Variant::Secondary,
                    Size::Compact
                )
                .on_press(Message::App(AppMsg::RefreshNotifications)),
            ]
            .spacing(SPACE_XS),
        );
    } else if state.notifications.is_empty() {
        body = body.push(
            text("No announcements or releases from GitHub yet.")
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    } else {
        let mut list = column![].spacing(SPACE_XS + 2.0);
        for notification in &state.notifications {
            list = list.push(notification_line(notification, t));
        }
        if state.notifications.len() > 3 {
            body = body.push(
                crate::ui::components::scroll::vertical(t, list)
                    .height(Length::Fixed(340.0))
                    .width(Length::Fill),
            );
        } else {
            body = body.push(list);
        }
    }

    status_panel_card(body, t)
}

#[cfg(test)]
mod tests {
    use super::{Tone, tone_of};

    /// Real messages from the update handlers, so wording changes that would
    /// flip a color show up here.
    #[test]
    fn status_messages_get_the_right_tone() {
        for (msg, tone) in [
            ("Saved!", Tone::Success),
            ("Copied!", Tone::Success),
            ("cURL command copied!", Tone::Success),
            ("Imported 12 requests", Tone::Success),
            ("Response saved to /tmp/x.bin", Tone::Success),
            ("Parsing 2.0 MB command…", Tone::Progress),
            ("Reading clipboard…", Tone::Progress),
            ("Clipboard is empty.", Tone::Warning),
            ("Nothing to export — no collections yet", Tone::Warning),
            ("Enter a commit message first", Tone::Warning),
            (
                "Opened without migrating: the .bru files are untouched. \
                 The first save will ask before migrating.",
                Tone::Success,
            ),
            ("Git error: authentication required", Tone::Error),
            ("Import error: bad json", Tone::Error),
            ("Could not save response: permission denied", Tone::Error),
            (
                "That isn't a curl or HTTPie command — nothing imported.",
                Tone::Error,
            ),
            (
                "big.txt is 40 MB — past the 32 MB import limit.",
                Tone::Error,
            ),
        ] {
            assert_eq!(tone_of(msg), tone, "{msg:?}");
        }
    }
}
