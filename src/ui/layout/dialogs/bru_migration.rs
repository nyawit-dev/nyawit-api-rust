//! The `.bru` migration dialogs: ask before opening a legacy folder,
//! detailed progress while it migrates to YAML, and the
//! unsupported-extension refusal when the user says no.

use iced::widget::{Space, checkbox, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use crate::i18n::t;

use super::{Dialog, MEDIUM, WIDE, cancel, confirm, panel, paragraph, title};
use crate::app::AppState;
use crate::message::{Message, WorkspaceMsg};
use crate::state::workspaces::{BruFolderSummary, BruMigrationDialog, BruOpenAction};
use crate::ui::theme::{
    HAIRLINE, LINE_SM, MONO, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM,
    Tokens, line,
};

fn folder_lines<'a>(t: &'a Tokens, folders: &'a [BruFolderSummary]) -> Element<'a, Message> {
    let mut lines = column![].spacing(SPACE_MD);
    for folder in folders {
        lines = lines.push(
            column![
                text(folder.path.display().to_string())
                    .font(MONO)
                    .size(TEXT_SM)
                    .color(t.text),
                text(
                    t!(
                        "dialog.bru_migrate_counts",
                        bru = folder.bru_files,
                        requests = folder.request_files,
                        environments = folder.environment_files
                    )
                    .to_string(),
                )
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.on_raised.text_muted),
            ]
            .spacing(SPACE_XS),
        );
    }
    panel(
        t,
        container(lines)
            .padding([SPACE_MD + 2.0, SPACE_LG])
            .width(Length::Fill),
    )
    .into()
}

fn stage_label(stage: nyawit_store::collection_folder::BruMigrationStage) -> String {
    use nyawit_store::collection_folder::BruMigrationStage as Stage;
    match stage {
        Stage::Scanning => t!("dialog.bru_stage_scanning").to_string(),
        Stage::Reading => t!("dialog.bru_stage_reading").to_string(),
        Stage::BackingUp => t!("dialog.bru_stage_backup").to_string(),
        Stage::WritingYaml => t!("dialog.bru_stage_writing").to_string(),
        Stage::RemovingBru => t!("dialog.bru_stage_removing").to_string(),
        Stage::Verifying => t!("dialog.bru_stage_verifying").to_string(),
    }
}

/// A determinate bar: the filled share is `done` of `total`.
fn progress_bar<'a>(t: &'a Tokens, done: usize, total: usize) -> Element<'a, Message> {
    let total = total.max(1);
    let done = done.min(total);
    let filled = container(Space::new())
        .width(Length::FillPortion(u16::try_from(done).unwrap_or(u16::MAX)))
        .height(6)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.accent)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    let rest = container(Space::new())
        .width(Length::FillPortion(
            u16::try_from(total - done).unwrap_or(u16::MAX),
        ))
        .height(6)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.on_raised.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });
    row![filled, rest].width(Length::Fill).into()
}

fn backup_checkbox<'a>(t: &'static Tokens, backup: bool) -> Element<'a, Message> {
    checkbox(backup)
        .label(t!("dialog.bru_backup_label").to_string())
        .on_toggle(|v| Message::Workspace(WorkspaceMsg::BruMigrationBackupToggled(v)))
        .size(14)
        .spacing(SPACE_MD)
        .text_size(TEXT_SM)
        .style(move |_, status| {
            use iced::widget::checkbox::Status;
            let checked = matches!(
                status,
                Status::Active { is_checked: true }
                    | Status::Hovered { is_checked: true }
                    | Status::Disabled { is_checked: true }
            );
            iced::widget::checkbox::Style {
                background: Background::Color(if checked {
                    crate::ui::components::button::BRUNO_ORANGE
                } else {
                    t.surface
                }),
                icon_color: iced::Color::WHITE,
                border: Border {
                    color: if checked {
                        crate::ui::components::button::BRUNO_ORANGE
                    } else {
                        t.border_strong
                    },
                    width: if checked { 0.0 } else { HAIRLINE },
                    radius: crate::ui::theme::RADIUS_XS.into(),
                },
                text_color: Some(t.text),
            }
        })
        .into()
}

/// Compact non-blocking inline banner rendered for legacy `.bru` folders
/// at three tiers (workspace, collection, and active request/file tab).
/// Migration progress itself lives in the bottom status bar.
fn compact_banner<'a>(
    t: &'static Tokens,
    message: String,
    accent: iced::Color,
    bg: iced::Color,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut bar = row![
        crate::ui::icons::alert_triangle().size(13.0).color(accent),
        text(message)
            .size(TEXT_SM)
            .color(t.text)
            .width(Length::Fill),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    for action in actions {
        bar = bar.push(action);
    }
    container(bar)
        .width(Length::Fill)
        .padding([SPACE_XS + 2.0, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: iced::Color { a: 0.38, ..accent },
                width: HAIRLINE,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn banner_button<'a>(
    t: &'static Tokens,
    label: impl Into<String>,
    primary: bool,
    on_press: Message,
) -> Element<'a, Message> {
    use crate::ui::components::button::{Size, Variant, button};
    button(
        t,
        label.into(),
        if primary {
            Variant::Primary
        } else {
            Variant::Secondary
        },
        Size::Compact,
    )
    .on_press(on_press)
    .into()
}

/// Tier 1 (Workspace): shown under the title bar for workspace-level `.bru` prompts/errors.
pub(in crate::ui::layout) fn bru_workspace_banner<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Option<Element<'a, Message>> {
    if state.bru_migration_detail_open {
        return None;
    }
    let dialog = state.bru_migration_dialog.as_ref()?;
    if matches!(dialog, BruMigrationDialog::Report { .. }) {
        return tier_banner(t, dialog, "workspace");
    }
    let pending = dialog.pending();
    if !matches!(
        pending,
        BruOpenAction::Boot
            | BruOpenAction::WorkspaceFolder(_)
            | BruOpenAction::SwitchWorkspace(_)
            | BruOpenAction::Reload
    ) {
        return None;
    }
    tier_banner(t, dialog, "workspace")
}

/// Tier 2 (Collection): shown at the top of the Collections sidebar panel.
pub(in crate::ui::layout) fn bru_collection_banner<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Option<Element<'a, Message>> {
    let dialog = state.bru_migration_dialog.as_ref()?;
    if !matches!(dialog.pending(), BruOpenAction::CollectionFolder(_)) {
        return None;
    }
    tier_banner(t, dialog, "collection")
}

/// Tier 3 (File / Request tab): shown above the URL bar when saving/editing a `.bru` collection.
pub(in crate::ui::layout) fn bru_file_banner<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Option<Element<'a, Message>> {
    let dialog = state.bru_migration_dialog.as_ref()?;
    if !matches!(dialog.pending(), BruOpenAction::SaveCollection(_)) {
        return None;
    }
    tier_banner(t, dialog, "file")
}

fn tier_banner<'a>(
    t: &'static Tokens,
    dialog: &'a BruMigrationDialog,
    scope: &'static str,
) -> Option<Element<'a, Message>> {
    let send = Message::Workspace;
    let warn_bg = iced::Color {
        a: 0.10,
        ..t.status.warning
    };
    match dialog {
        BruMigrationDialog::Ask {
            folders,
            pending,
            backup,
        } => {
            let count: usize = folders.iter().map(|f| f.bru_files).sum();
            let msg = match pending {
                BruOpenAction::SaveCollection(_) => format!(
                    "This {scope} is still legacy .bru ({count} files). Migrate to YAML to save edits."
                ),
                BruOpenAction::SwitchWorkspace(_)
                | BruOpenAction::WorkspaceFolder(_)
                | BruOpenAction::CollectionFolder(_)
                | BruOpenAction::Boot
                | BruOpenAction::Detached
                | BruOpenAction::Reload => format!(
                    "Legacy .bru {scope} detected ({} folder(s), {count} files). Migrate to YAML to open this {scope}.",
                    folders.len()
                ),
            };
            let actions = vec![
                backup_checkbox(t, *backup),
                banner_button(
                    t,
                    "Migrate to YAML",
                    true,
                    send(WorkspaceMsg::BruMigrationAgreed),
                ),
                banner_button(t, "Cancel", false, send(WorkspaceMsg::BruMigrationRefused)),
            ];
            Some(compact_banner(t, msg, t.status.warning, warn_bg, actions))
        }
        BruMigrationDialog::Progress { .. } => None, // Shown in bottom status bar
        BruMigrationDialog::Unsupported { .. } => Some(compact_banner(
            t,
            format!("Legacy .bru {scope} kept as-is without migrating."),
            t.text_muted,
            t.hover,
            vec![banner_button(
                t,
                "Close",
                false,
                send(WorkspaceMsg::BruMigrationDialogClosed),
            )],
        )),
        BruMigrationDialog::Report { report, .. } => {
            let mut msg = t!(
                "dialog.bru_report_body",
                removed = report.bru_files_removed,
                requests = report.requests,
                yaml = report.yaml_files
            )
            .to_string();
            if report.backups.is_empty() {
                msg.push(' ');
                msg.push_str(&t!("dialog.bru_report_no_backup").to_string());
            } else {
                msg.push_str(&format!(
                    " {} {}",
                    t!("dialog.bru_report_backup", files = report.backup_files),
                    report
                        .backups
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !report.warnings.is_empty() {
                msg.push_str(&format!(
                    " {} {}",
                    t!("dialog.bru_report_warnings", count = report.warnings.len()),
                    report.warnings.join("; ")
                ));
            }
            Some(compact_banner(
                t,
                msg,
                t.status.success,
                t.accent_soft,
                vec![banner_button(
                    t,
                    "Close",
                    true,
                    send(WorkspaceMsg::BruMigrationDialogClosed),
                )],
            ))
        }
        BruMigrationDialog::Failed { error, .. } => Some(compact_banner(
            t,
            format!(".bru migration failed: {error}"),
            t.error_fill,
            t.error_soft,
            vec![banner_button(
                t,
                "Dismiss",
                false,
                send(WorkspaceMsg::BruMigrationDialogClosed),
            )],
        )),
    }
}

pub(in crate::ui::layout) fn bru_migration_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.bru_migration_dialog else {
        return Space::new().into();
    };
    let send = Message::Workspace;
    match dialog {
        BruMigrationDialog::Ask {
            folders,
            pending,
            backup,
        } => {
            // The same ask at open and at the first save of a folder
            // opened without migrating; only the wording differs.
            let saving = matches!(pending, BruOpenAction::SaveCollection(_));
            let (title_key, body_key, yes_key) = if saving {
                (
                    "dialog.bru_save_title",
                    "dialog.bru_save_body",
                    "dialog.bru_save_yes",
                )
            } else {
                (
                    "dialog.bru_migrate_title",
                    "dialog.bru_migrate_body",
                    "dialog.bru_migrate_yes",
                )
            };
            let body = column![
                paragraph(t, t!(body_key).to_string()),
                Space::new().height(SPACE_XL),
                folder_lines(t, folders),
                Space::new().height(SPACE_XL),
                backup_checkbox(t, *backup),
                Space::new().height(SPACE_XS),
                paragraph(t, t!("dialog.bru_backup_hint").to_string()),
            ];
            Dialog {
                width: WIDE,
                title: title(t, t!(title_key).to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(
                        t,
                        t!("dialog.bru_migrate_no").to_string(),
                        send(WorkspaceMsg::BruMigrationRefused),
                    ),
                    confirm(
                        t,
                        t!(yes_key).to_string(),
                        send(WorkspaceMsg::BruMigrationAgreed),
                    ),
                ],
                dismiss: send(WorkspaceMsg::BruMigrationRefused),
            }
            .view(t)
        }
        BruMigrationDialog::Progress {
            folders,
            folder_index,
            stage,
            done,
            total,
            current,
            log,
            ..
        } => {
            let folder = folders.get(*folder_index);
            let mut body = column![];
            if folders.len() > 1 {
                body = body.push(
                    text(
                        t!(
                            "dialog.bru_folder_of",
                            index = folder_index + 1,
                            count = folders.len()
                        )
                        .to_string(),
                    )
                    .size(TEXT_SM)
                    .color(t.on_raised.text_muted),
                );
                body = body.push(Space::new().height(SPACE_XS));
            }
            if let Some(folder) = folder {
                body = body.push(
                    text(folder.path.display().to_string())
                        .font(MONO)
                        .size(TEXT_SM)
                        .color(t.text),
                );
                body = body.push(Space::new().height(SPACE_XL));
            }
            body = body.push(
                row![
                    text(stage_label(*stage))
                        .size(TEXT_MD)
                        .color(t.text)
                        .width(Length::Fill),
                    text(format!("{done} / {total}"))
                        .font(MONO)
                        .size(TEXT_SM)
                        .color(t.on_raised.text_muted),
                ]
                .align_y(Alignment::Center),
            );
            body = body.push(Space::new().height(SPACE_MD));
            body = body.push(progress_bar(t, *done, *total));
            if !current.is_empty() {
                body = body.push(Space::new().height(SPACE_MD));
                body = body.push(
                    text(current.clone())
                        .font(MONO)
                        .size(TEXT_SM)
                        .color(t.on_raised.text_muted),
                );
            }
            if !log.is_empty() {
                body = body.push(Space::new().height(SPACE_XL));
                let mut lines = column![].spacing(SPACE_XS);
                for entry in log {
                    lines = lines.push(
                        text(format!("✓ {entry}"))
                            .size(TEXT_SM)
                            .line_height(line(LINE_SM))
                            .color(t.on_raised.text_muted),
                    );
                }
                body = body.push(lines);
            }
            Dialog {
                width: MEDIUM,
                title: title(t, t!("dialog.bru_progress_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(
                        t,
                        "Cancel migration".to_owned(),
                        send(WorkspaceMsg::BruMigrationCancelled),
                    ),
                    confirm(
                        t,
                        "Run in background".to_owned(),
                        send(WorkspaceMsg::BruMigrationDetailClosed),
                    ),
                ],
                dismiss: send(WorkspaceMsg::BruMigrationDetailClosed),
            }
            .view(t)
        }
        BruMigrationDialog::Unsupported { folders, .. } => {
            let body = column![
                paragraph(t, t!("dialog.bru_unsupported_body").to_string()),
                Space::new().height(SPACE_XL),
                folder_lines(t, folders),
            ];
            Dialog {
                width: MEDIUM,
                title: title(t, t!("dialog.bru_unsupported_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![confirm(
                    t,
                    t!("dialog.close").to_string(),
                    send(WorkspaceMsg::BruMigrationDialogClosed),
                )],
                dismiss: send(WorkspaceMsg::BruMigrationDialogClosed),
            }
            .view(t)
        }
        BruMigrationDialog::Failed { folders, error, .. } => {
            let body = column![
                paragraph(t, t!("dialog.bru_failed_body").to_string()),
                Space::new().height(SPACE_XL),
                folder_lines(t, folders),
                Space::new().height(SPACE_XL),
                panel(
                    t,
                    container(
                        text(error.clone())
                            .font(MONO)
                            .size(TEXT_SM)
                            .color(t.on_raised.status.error),
                    )
                    .padding([SPACE_MD + 2.0, SPACE_LG])
                    .width(Length::Fill),
                ),
            ];
            Dialog {
                width: MEDIUM,
                title: title(t, t!("dialog.bru_failed_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![confirm(
                    t,
                    t!("dialog.close").to_string(),
                    send(WorkspaceMsg::BruMigrationDialogClosed),
                )],
                dismiss: send(WorkspaceMsg::BruMigrationDialogClosed),
            }
            .view(t)
        }
        BruMigrationDialog::Report {
            folders, report, ..
        } => {
            let mut body = column![
                paragraph(
                    t,
                    t!(
                        "dialog.bru_report_body",
                        removed = report.bru_files_removed,
                        requests = report.requests,
                        yaml = report.yaml_files
                    )
                    .to_string(),
                ),
                Space::new().height(SPACE_XL),
                folder_lines(t, folders),
                Space::new().height(SPACE_XL),
            ];
            for result_line in &report.folder_results {
                body = body.push(
                    text(result_line.clone())
                        .font(MONO)
                        .size(TEXT_SM)
                        .line_height(line(LINE_SM))
                        .color(t.on_raised.text_muted),
                );
            }
            if !report.folder_results.is_empty() {
                body = body.push(Space::new().height(SPACE_XL));
            }
            if report.backups.is_empty() {
                body = body.push(paragraph(t, t!("dialog.bru_report_no_backup").to_string()));
            } else {
                body = body.push(paragraph(
                    t,
                    t!("dialog.bru_report_backup", files = report.backup_files).to_string(),
                ));
                for path in &report.backups {
                    body = body.push(
                        text(path.display().to_string())
                            .font(MONO)
                            .size(TEXT_SM)
                            .color(t.text),
                    );
                }
            }
            if !report.warnings.is_empty() {
                body = body.push(Space::new().height(SPACE_XL));
                body = body.push(paragraph(
                    t,
                    t!("dialog.bru_report_warnings", count = report.warnings.len()).to_string(),
                ));
                for warning in &report.warnings {
                    body = body.push(
                        text(warning.clone())
                            .size(TEXT_SM)
                            .line_height(line(LINE_SM))
                            .color(t.on_raised.status.error),
                    );
                }
            }
            Dialog {
                width: WIDE,
                title: title(t, t!("dialog.bru_report_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![confirm(
                    t,
                    t!("dialog.close").to_string(),
                    send(WorkspaceMsg::BruMigrationDialogClosed),
                )],
                dismiss: send(WorkspaceMsg::BruMigrationDialogClosed),
            }
            .view(t)
        }
    }
}
