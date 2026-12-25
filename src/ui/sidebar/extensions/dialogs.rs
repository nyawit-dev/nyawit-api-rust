//! Modal dialogs for the Extensions panel (confirmations, feedback notices,
//! and store removal), extracted from `extensions.rs`.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length, Padding};
use nyawit_extensions::{
    ExtensionKind, InstallAction, InstalledExtension, Permission, Store,
};

use super::{
    ExtConfirm, ExtUiState, chip, ellipsis, format_bytes, hint, kind_avatar, permission_diff,
    pill_tinted, verified_chip,
};
use crate::app::AppState;
use crate::message::{Message, SidebarMsg};
use crate::ui::components::button as btn;
use crate::ui::components::hairline;
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, LINE_LG, LINE_MD, LINE_SM, RADIUS_SM, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

/// Modal dialog for the Extensions panel, mounted in the root modal
/// stack (`src/ui/layout/mod.rs`) just like Git's dialogs:
/// - Any pending confirmation (`Install`, `Update`, `Rollback`,
///   `Repair`, `Local`, `BuiltinGrant`, `Uninstall`, `RemoveStore`)
///   opens as a centered modal card over a dimmed scrim.
/// - Any response/notice (`extension_notice`) opens as a centered
///   feedback dialog with a status icon, title, message, and `OK`.
pub fn dialog<'a>(state: &'a AppState, t: &'static Tokens) -> Option<Element<'a, Message>> {
    if let Some(confirm) = &state.sidebar.extension_confirm {
        let name = confirm
            .extension_id()
            .and_then(|id| {
                state
                    .extension_ui
                    .installed(id)
                    .map(|r| r.name.as_str())
                    .or_else(|| state.extension_ui.market_entry(id).map(|e| e.name.as_str()))
            })
            .unwrap_or("Extension");
        let record = confirm
            .extension_id()
            .and_then(|id| state.extension_ui.installed(id));
        let card = match confirm {
            ExtConfirm::RemoveStore {
                store,
                installed_from,
            } => remove_store_modal_card(t, store, *installed_from),
            _ => confirm_panel(t, &state.extension_ui, name, record, confirm),
        };
        let content: Element<'a, Message> = if let Some(notice) = &state.sidebar.extension_notice {
            column![notice_strip(t, notice), card]
                .spacing(SPACE_MD)
                .width(520.0)
                .into()
        } else {
            container(card).width(520.0).into()
        };
        return Some(modal_backdrop(
            t,
            content,
            Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled),
        ));
    }
    let notice = state.sidebar.extension_notice.as_deref()?;
    Some(notice_dialog(t, notice))
}

fn notice_strip<'a>(t: &'static Tokens, notice: &str) -> Element<'a, Message> {
    let (_, fg, bg, border_col) = notice_visuals(t, notice);
    container(
        row![
            hint(t, notice.to_owned()).color(t.text).width(Length::Fill),
            button(icons::close().size(12.0).color(fg))
                .on_press(Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed))
                .padding([2.0, 4.0])
                .style(move |_, status| btn::style(t, btn::Variant::Ghost, status)),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([SPACE_XS + 2.0, SPACE_MD])
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_col,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    })
    .into()
}

fn notice_visuals(
    t: &'static Tokens,
    notice: &str,
) -> (&'static str, iced::Color, iced::Color, iced::Color) {
    let lower = notice.to_ascii_lowercase();
    let is_error = lower.contains("could not")
        || lower.contains("failed")
        || lower.contains("corrupt")
        || lower.contains("cannot ")
        || lower.contains("refused")
        || lower.contains("error");
    let is_warning = lower.contains("finish or cancel")
        || lower.contains("already being")
        || lower.contains("safe mode")
        || lower.contains("changed since")
        || lower.contains("not started")
        || lower.contains("review ")
        || lower.contains("needs your approval")
        || lower.contains("disabled or removed");
    if is_error {
        (
            "Extension Error",
            t.error_fill,
            t.error_soft,
            iced::Color {
                a: 0.45,
                ..t.error_fill
            },
        )
    } else if is_warning {
        (
            "Action Required",
            t.status.warning,
            iced::Color {
                a: if t.dark { 0.14 } else { 0.10 },
                ..t.status.warning
            },
            iced::Color {
                a: 0.45,
                ..t.status.warning
            },
        )
    } else {
        (
            "Extensions",
            t.accent_text,
            t.accent_soft,
            iced::Color {
                a: 0.45,
                ..t.accent
            },
        )
    }
}

/// Shared modern dialog shell: header zone with icon tile + close `×`,
/// hairline, structured body, hairline, and a subtly tinted footer band
/// with right-aligned actions. Bottom corners match the shell radius so
/// the footer never bleeds past the rounded border.
fn modal_shell<'a>(
    t: &'static Tokens,
    icon_tile: Element<'a, Message>,
    eyebrow: &'static str,
    eyebrow_color: iced::Color,
    title: String,
    subtitle: Option<String>,
    body: Element<'a, Message>,
    footer_note: &'static str,
    footer_actions: Element<'a, Message>,
    dismiss: Message,
    border_color: iced::Color,
) -> Element<'a, Message> {
    const MODAL_RADIUS: f32 = 12.0;
    let mut heading_col = column![
        text(eyebrow)
            .size(10.5)
            .font(UI_FONT_MEDIUM)
            .color(eyebrow_color),
        text(title)
            .size(TEXT_LG + 1.0)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text),
    ]
    .spacing(2.0);
    if let Some(sub) = subtitle {
        heading_col = heading_col.push(
            text(sub)
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    }
    let header = container(
        row![
            icon_tile,
            heading_col.width(Length::Fill),
            button(icons::close().size(14.0).color(t.text_muted))
                .on_press(dismiss)
                .padding(6.0)
                .style(move |_, status| btn::style(t, btn::Variant::Ghost, status)),
        ]
        .spacing(SPACE_MD + 2.0)
        .align_y(Alignment::Start),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: SPACE_XL,
        right: SPACE_XL,
        bottom: SPACE_LG,
        left: SPACE_2XL,
    });
    let body_wrap = container(body)
        .width(Length::Fill)
        .padding(Padding {
            top: SPACE_LG,
            right: SPACE_2XL,
            bottom: SPACE_XL,
            left: SPACE_2XL,
        });
    let footer = container(
        row![
            text(crate::i18n::tr(footer_note))
                .size(11.5)
                .color(t.text_subtle),
            Space::new().width(Length::Fill),
            footer_actions,
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: SPACE_MD + 4.0,
        right: SPACE_2XL,
        bottom: SPACE_MD + 4.0,
        left: SPACE_2XL,
    })
    .style(move |_| container::Style {
        background: Some(Background::Color(t.canvas)),
        border: Border {
            radius: iced::border::Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_right: MODAL_RADIUS,
                bottom_left: MODAL_RADIUS,
            },
            ..Default::default()
        },
        ..Default::default()
    });
    container(column![header, hairline(t), body_wrap, hairline(t), footer])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                color: border_color,
                width: HAIRLINE,
                radius: MODAL_RADIUS.into(),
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

fn modal_icon_tile<'a>(
    icon: Element<'a, Message>,
    bg: iced::Color,
    border_col: iced::Color,
) -> Element<'a, Message> {
    container(icon)
        .width(42.0)
        .height(42.0)
        .center_x(42.0)
        .center_y(42.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_col,
                width: HAIRLINE,
                radius: crate::ui::theme::RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into()
}

fn kv_fact_row<'a>(
    t: &'static Tokens,
    label: &'static str,
    value: Element<'a, Message>,
) -> Element<'a, Message> {
    row![
        text(crate::i18n::tr(label))
            .size(TEXT_SM)
            .color(t.text_subtle)
            .width(Length::Fixed(92.0)),
        value,
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

fn notice_dialog<'a>(t: &'static Tokens, notice: &str) -> Element<'a, Message> {
    let (title, fg, bg, border_col) = notice_visuals(t, notice);
    let (eyebrow, icon): (&'static str, Element<'a, Message>) = if fg == t.error_fill {
        (
            "SOMETHING WENT WRONG",
            icons::alert_triangle().size(19.0).color(fg).into(),
        )
    } else if fg == t.status.warning {
        (
            "ATTENTION",
            icons::alert().size(19.0).color(fg).into(),
        )
    } else {
        (
            "DONE",
            icons::check().size(19.0).color(fg).into(),
        )
    };
    let card = container(modal_shell(
        t,
        modal_icon_tile(icon, bg, border_col),
        eyebrow,
        fg,
        crate::i18n::tr(title).to_string(),
        None,
        text(crate::i18n::tr_owned(notice))
            .size(TEXT_MD)
            .line_height(line(LINE_MD))
            .color(t.text_muted)
            .into(),
        "Press Esc to close",
        btn::button(t, "OK", btn::Variant::Primary, btn::Size::Regular)
            .on_press(Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed))
            .into(),
        Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed),
        if fg == t.error_fill {
            border_col
        } else {
            t.on_raised.border
        },
    ))
    .width(440.0);
    modal_backdrop(
        t,
        card.into(),
        Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed),
    )
}

fn remove_store_modal_card<'a>(
    t: &'static Tokens,
    store: &Store,
    installed_from: usize,
) -> Element<'a, Message> {
    let summary = if installed_from == 0 {
        format!("Remove store \"{}\"? You can add it again later.", store.name)
    } else {
        format!(
            "{installed_from} installed extension(s) will remain installed, and their source will read \"Removed store\"."
        )
    };
    let danger_border = iced::Color {
        a: 0.45,
        ..t.error_fill
    };
    let details = container(
        column![
            kv_fact_row(
                t,
                "Store",
                text(store.name.clone())
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text)
                    .into(),
            ),
            hairline(t),
            kv_fact_row(
                t,
                "URL",
                text(ellipsis(&store.url, 46))
                    .size(TEXT_SM)
                    .font(crate::ui::theme::MONO)
                    .color(t.text_muted)
                    .into(),
            ),
            hairline(t),
            kv_fact_row(
                t,
                "Installed",
                text(format!("{installed_from} extension(s)"))
                    .size(TEXT_SM)
                    .color(t.text)
                    .into(),
            ),
        ]
        .spacing(SPACE_MD - 2.0),
    )
    .width(Length::Fill)
    .padding(SPACE_MD + 2.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.canvas)),
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    modal_shell(
        t,
        modal_icon_tile(
            icons::trash().size(19.0).color(t.error_fill).into(),
            t.error_soft,
            danger_border,
        ),
        "CONFIRM REMOVAL",
        t.error_fill,
        format!("Remove \"{}\"?", store.name),
        Some("Custom store".to_owned()),
        column![hint(t, summary).color(t.text_muted), details]
            .spacing(SPACE_MD)
            .into(),
        "Cannot be undone",
        row![
            btn::button(t, "Cancel", btn::Variant::Secondary, btn::Size::Regular)
                .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled)),
            btn::button_with_icon(
                t,
                icons::trash(),
                "Confirm & Remove",
                btn::Variant::Danger,
                btn::Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmConfirmed)),
        ]
        .spacing(SPACE_MD)
        .into(),
        Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled),
        danger_border,
    )
}

fn modal_backdrop<'a>(
    t: &'static Tokens,
    card: Element<'a, Message>,
    dismiss: Message,
) -> Element<'a, Message> {
    crate::ui::widgets::overlay::modal_layer(card, dismiss, move |card| {
        container(column![
            Space::new().height(Length::FillPortion(11)),
            row![
                Space::new().width(Length::Fill),
                card,
                Space::new().width(Length::Fill),
            ],
            Space::new().height(Length::FillPortion(17)),
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.scrim)),
            ..Default::default()
        })
        .into()
    })
}


/// Subtle indicator inside the hero card while the confirmation
/// panel below is waiting for the user's decision (replaces the
/// action buttons so no duplicate Install/Update button shows).
pub(super) fn awaiting_confirm_bar<'a>(t: &'static Tokens) -> Element<'a, Message> {
    row![
        icons::shield_element(14.0, t.accent_text),
        text(crate::i18n::tr("Review and confirm the action below"))
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.accent_text),
    ]
    .spacing(SPACE_MD - 2.0)
    .align_y(Alignment::Center)
    .into()
}

/// The approval modal card: header with extension avatar tile + close `×`,
/// structured key-value summary table, deduplicated permissions card, and
/// a tinted footer band with Cancel and the single unmistakable Confirm button.
pub(super) fn confirm_panel<'a>(
    t: &'static Tokens,
    ui: &ExtUiState,
    name: &str,
    record: Option<&InstalledExtension>,
    confirm: &ExtConfirm,
) -> Element<'a, Message> {
    let spellings = |permissions: &[Permission]| -> Vec<String> {
        permissions
            .iter()
            .map(|permission| permission.as_str().to_owned())
            .collect()
    };
    let mut fact_rows: Vec<(&'static str, Element<'a, Message>)> = Vec::new();
    let (eyebrow, title, subtitle, ext_kind, summary, permissions, added, removed, confirm_label, danger) =
        match confirm {
            ExtConfirm::Plan {
                plan,
                rollback,
                shown_record,
            } => {
                let (eyebrow, title, confirm_label) = if *rollback {
                    (
                        "CONFIRM ROLLBACK",
                        format!("Roll back {} to v{}?", plan.name, plan.version),
                        format!("Roll back to v{}", plan.version),
                    )
                } else {
                    match plan.action {
                        InstallAction::Install => (
                            "INSTALL EXTENSION",
                            format!("Install {}?", plan.name),
                            format!("Confirm & Install v{}", plan.version),
                        ),
                        InstallAction::Update => (
                            "UPDATE EXTENSION",
                            format!("Update {}?", plan.name),
                            format!("Confirm & Update v{}", plan.version),
                        ),
                        InstallAction::ChangeVersion => (
                            "CHANGE VERSION",
                            format!("Switch {} version?", plan.name),
                            format!("Confirm & Switch v{}", plan.version),
                        ),
                        InstallAction::Repair => (
                            "REPAIR EXTENSION",
                            format!("Repair {}?", plan.name),
                            format!("Confirm & Repair v{}", plan.version),
                        ),
                    }
                };
                let (added, removed) = permission_diff(shown_record.as_deref(), plan);
                let mut summary = match plan.action {
                    InstallAction::Repair => {
                        "Re-downloads this exact version to replace corrupt files. Your switch, pin, and rollback target stay unchanged."
                            .to_owned()
                    }
                    InstallAction::Install => {
                        "Review the details and permissions below before downloading and installing."
                            .to_owned()
                    }
                    _ => {
                        "The version you leave is kept so you can roll back later if needed."
                            .to_owned()
                    }
                };
                if plan.action != InstallAction::Repair
                    && let Some(record) = shown_record.as_deref()
                    && record.pinned_version.is_some()
                {
                    summary.push_str(" Confirming moves your pin to the new version.");
                }
                fact_rows.push((
                    "Source",
                    text(ui.install_source_label(&plan.source))
                        .size(TEXT_SM)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Publisher",
                    if plan.verified {
                        row![
                            verified_chip(t, true),
                            text("Verified publisher")
                                .size(TEXT_SM)
                                .color(t.accent_text),
                        ]
                        .spacing(SPACE_XS + 2.0)
                        .align_y(Alignment::Center)
                        .into()
                    } else {
                        row![
                            verified_chip(t, false),
                            text("Unverified publisher")
                                .size(TEXT_SM)
                                .color(t.status.warning),
                        ]
                        .spacing(SPACE_XS + 2.0)
                        .align_y(Alignment::Center)
                        .into()
                    },
                ));
                fact_rows.push((
                    "Security",
                    text(match &plan.signature {
                        Some(sig) => format!("Signed · {}", sig.key_id),
                        None => "Unsigned package".to_owned(),
                    })
                    .size(TEXT_SM)
                    .color(if plan.signature.is_some() {
                        t.text
                    } else {
                        t.status.warning
                    })
                    .into(),
                ));
                let ver_text = match plan.current_version {
                    Some(current) if current != plan.version => {
                        format!("v{current}  →  v{}", plan.version)
                    }
                    _ => format!("v{}", plan.version),
                };
                fact_rows.push((
                    "Version",
                    text(ver_text)
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Capabilities",
                    text(
                        plan.capabilities
                            .iter()
                            .map(|cap| {
                                if plan.added_capabilities.contains(cap) {
                                    format!("{} (new)", cap.as_str())
                                } else {
                                    cap.as_str().to_owned()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .size(TEXT_SM)
                    .color(if plan.added_capabilities.is_empty() {
                        t.text
                    } else {
                        t.status.warning
                    })
                    .into(),
                ));
                if let Some(size) = plan.size_bytes {
                    fact_rows.push((
                        "Size",
                        text(format_bytes(size))
                            .size(TEXT_SM)
                            .color(t.text_muted)
                            .into(),
                    ));
                }
                (
                    eyebrow,
                    title,
                    Some(format!("{} · {}", plan.kind.as_str(), plan.id)),
                    plan.kind,
                    summary,
                    spellings(&plan.permissions),
                    spellings(&added),
                    spellings(&removed),
                    confirm_label,
                    false,
                )
            }
            ExtConfirm::Uninstall { record: shown } => {
                fact_rows.push((
                    "Source",
                    text(ui.record_source_label(shown))
                        .size(TEXT_SM)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Version",
                    text(format!("v{}", shown.version))
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text)
                        .into(),
                ));
                (
                    "CONFIRM REMOVAL",
                    format!("Uninstall {}?", shown.name),
                    Some(format!("{} · {}", shown.kind.as_str(), shown.id)),
                    shown.kind,
                    "Its files, record, and granted permissions will be removed. Your collections and workspaces stay untouched."
                        .to_owned(),
                    Vec::new(),
                    Vec::new(),
                    spellings(&shown.granted_permissions),
                    "Confirm & Uninstall".to_owned(),
                    true,
                )
            }
            ExtConfirm::Local {
                plan,
                source_dir,
                shown_record,
            } => {
                let manifest = &plan.manifest;
                let title = match plan.action {
                    InstallAction::Install => format!("Install {}?", manifest.name),
                    InstallAction::Update => format!("Update {}?", manifest.name),
                    _ => format!("Replace {}?", manifest.name),
                };
                let added: Vec<String> = spellings(&plan.added_permissions);
                let removed: Vec<String> = shown_record.as_deref().map_or_else(Vec::new, |record| {
                    record
                        .granted_permissions
                        .iter()
                        .filter(|permission| !plan.permissions.contains(permission))
                        .map(|permission| permission.as_str().to_owned())
                        .collect()
                });
                let mut summary = "Copies the folder into your extensions directory without modifying the original files.".to_owned();
                if let (Some(current), Some(source)) =
                    (plan.current_version, plan.current_source.as_ref())
                {
                    summary.push_str(&format!(
                        " Overrides v{current} from {} and labels it Local.",
                        ui.install_source_label(source)
                    ));
                }
                fact_rows.push((
                    "Folder",
                    text(ellipsis(&source_dir.display().to_string(), 44))
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text_muted)
                        .into(),
                ));
                fact_rows.push((
                    "Publisher",
                    row![
                        verified_chip(t, false),
                        text(format!("{} (Local · unverified)", manifest.author))
                            .size(TEXT_SM)
                            .color(t.status.warning),
                    ]
                    .spacing(SPACE_XS + 2.0)
                    .align_y(Alignment::Center)
                    .into(),
                ));
                fact_rows.push((
                    "Version",
                    text(match plan.current_version {
                        Some(current) if current.to_string() != manifest.version => {
                            format!("v{current}  →  v{}", manifest.version)
                        }
                        _ => format!("v{}", manifest.version),
                    })
                    .size(TEXT_SM)
                    .font(crate::ui::theme::MONO)
                    .color(t.text)
                    .into(),
                ));
                fact_rows.push((
                    "License",
                    text(manifest.license.clone())
                        .size(TEXT_SM)
                        .color(t.text_muted)
                        .into(),
                ));
                fact_rows.push((
                    "Capabilities",
                    text(
                        manifest
                            .all_capabilities()
                            .iter()
                            .map(|cap| {
                                if plan.added_capabilities.contains(cap) {
                                    format!("{} (new)", cap.as_str())
                                } else {
                                    cap.as_str().to_owned()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .size(TEXT_SM)
                    .color(if plan.added_capabilities.is_empty() {
                        t.text
                    } else {
                        t.status.warning
                    })
                    .into(),
                ));
                (
                    "LOCAL EXTENSION",
                    title,
                    Some(format!("{} · {}", manifest.kind.as_str(), manifest.id)),
                    manifest.kind,
                    summary,
                    spellings(&plan.permissions),
                    added,
                    removed,
                    "Confirm & Install".to_owned(),
                    false,
                )
            }
            ExtConfirm::BuiltinGrant {
                id,
                name: grant_name,
                version,
                permissions,
                shown_grant,
            } => {
                let already: Vec<String> = shown_grant.clone();
                let removed: Vec<String> = already
                    .iter()
                    .filter(|permission| !permissions.contains(permission))
                    .cloned()
                    .collect();
                let added: Vec<String> = permissions
                    .iter()
                    .filter(|permission| !already.contains(permission))
                    .cloned()
                    .collect();
                fact_rows.push((
                    "Source",
                    text("Built-in · Official")
                        .size(TEXT_SM)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Version",
                    text(format!("v{version}"))
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text)
                        .into(),
                ));
                (
                    "PERMISSION APPROVAL",
                    format!("Enable {grant_name}?"),
                    Some(id.clone()),
                    ExtensionKind::Auth,
                    "Nothing is granted until you confirm. Switching it off later revokes these permissions."
                        .to_owned(),
                    permissions.clone(),
                    added,
                    removed,
                    "Confirm & Enable".to_owned(),
                    false,
                )
            }
            ExtConfirm::RemoveStore { .. } => return Space::new().into(),
        };
    let _ = name;
    let _ = record;

    // Structured key-value details table.
    let mut detail_rows: Vec<Element<'a, Message>> = Vec::new();
    for (idx, (label, val)) in fact_rows.into_iter().enumerate() {
        if idx > 0 {
            detail_rows.push(hairline(t));
        }
        detail_rows.push(kv_fact_row(t, label, val));
    }
    let facts_card = container(column(detail_rows).spacing(SPACE_MD - 2.0))
        .width(Length::Fill)
        .padding(SPACE_MD + 2.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });

    let chips = |list: &[String], accent: bool, is_removed: bool| -> Vec<Element<'a, Message>> {
        if list.is_empty() {
            vec![pill_tinted(
                "no permissions".to_owned(),
                t.accent_soft,
                t.accent_text,
                None,
            )]
        } else {
            list.iter()
                .map(|permission| {
                    if is_removed {
                        pill_tinted(permission.clone(), t.error_soft, t.error_fill, None)
                    } else if accent {
                        pill_tinted(permission.clone(), t.accent_soft, t.accent_text, None)
                    } else {
                        chip(t, permission.clone())
                    }
                })
                .collect()
        }
    };

    // Deduplicated permissions card.
    let same_as_added = !added.is_empty() && added == permissions && removed.is_empty();
    let perm_count_label = if permissions.is_empty() && removed.is_empty() {
        "None".to_owned()
    } else if !permissions.is_empty() {
        format!("{}", permissions.len())
    } else {
        format!("-{}", removed.len())
    };
    let mut perms_inner = column![
        row![
            icons::shield_element(14.0, if danger { t.error_fill } else { t.accent_text }),
            text(crate::i18n::tr("Permissions"))
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            pill_tinted(
                perm_count_label,
                t.hover,
                t.text_muted,
                None,
            ),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD - 2.0);
    if same_as_added {
        perms_inner = perms_inner.push(
            row![
                text("Will grant")
                    .size(11.5)
                    .color(t.text_subtle)
                    .width(Length::Fixed(92.0)),
                row(chips(&permissions, true, false)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    } else if !permissions.is_empty() || (added.is_empty() && removed.is_empty()) {
        perms_inner = perms_inner.push(
            row![
                text("Declared")
                    .size(11.5)
                    .color(t.text_subtle)
                    .width(Length::Fixed(92.0)),
                row(chips(&permissions, false, false)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    if !same_as_added && !added.is_empty() {
        perms_inner = perms_inner.push(
            row![
                text("New")
                    .size(11.5)
                    .color(t.accent_text)
                    .width(Length::Fixed(92.0)),
                row(chips(&added, true, false)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    if !removed.is_empty() {
        perms_inner = perms_inner.push(
            row![
                text("Will revoke")
                    .size(11.5)
                    .color(t.error_fill)
                    .width(Length::Fixed(92.0)),
                row(chips(&removed, false, true)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    let perms_card = container(perms_inner)
        .width(Length::Fill)
        .padding(SPACE_MD + 2.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });

    let icon_tile: Element<'a, Message> = if danger {
        modal_icon_tile(
            icons::trash().size(19.0).color(t.error_fill).into(),
            t.error_soft,
            iced::Color {
                a: 0.45,
                ..t.error_fill
            },
        )
    } else {
        kind_avatar(t, ext_kind, 42.0, 20.0, crate::ui::theme::RADIUS_LG)
    };
    let border_col = if danger {
        iced::Color {
            a: 0.45,
            ..t.error_fill
        }
    } else {
        t.on_raised.border
    };
    modal_shell(
        t,
        icon_tile,
        eyebrow,
        if danger { t.error_fill } else { t.accent_text },
        title,
        subtitle,
        column![
            text(summary)
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.text_muted),
            facts_card,
            perms_card,
        ]
        .spacing(SPACE_MD)
        .into(),
        "Nothing changes until you confirm",
        row![
            btn::button(t, "Cancel", btn::Variant::Secondary, btn::Size::Regular)
                .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled)),
            btn::button_with_icon(
                t,
                if danger {
                    icons::trash()
                } else {
                    icons::check()
                },
                confirm_label,
                if danger {
                    btn::Variant::Danger
                } else {
                    btn::Variant::Primary
                },
                btn::Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmConfirmed)),
        ]
        .spacing(SPACE_MD)
        .into(),
        Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled),
        border_col,
    )
}

