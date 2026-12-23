//! The `.bru` migration dialogs: ask before opening a legacy folder,
//! detailed progress while it migrates to YAML, and the
//! unsupported-extension refusal when the user says no.

use iced::widget::{Space, column, container, row, text};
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

pub(in crate::ui::layout) fn bru_migration_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.bru_migration_dialog else {
        return Space::new().into();
    };
    let send = Message::Workspace;
    match dialog {
        BruMigrationDialog::Ask { folders, pending } => {
            // The same ask at open and at the first save of a folder
            // opened without migrating; only the wording differs.
            let saving = matches!(pending, BruOpenAction::SaveCollection(_));
            let (title_key, body_key, without_key, yes_key) = if saving {
                (
                    "dialog.bru_save_title",
                    "dialog.bru_save_body",
                    "dialog.bru_save_without",
                    "dialog.bru_save_yes",
                )
            } else {
                (
                    "dialog.bru_migrate_title",
                    "dialog.bru_migrate_body",
                    "dialog.bru_migrate_without",
                    "dialog.bru_migrate_yes",
                )
            };
            let body = column![
                paragraph(t, t!(body_key).to_string()),
                Space::new().height(SPACE_XL),
                folder_lines(t, folders),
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
                    cancel(
                        t,
                        t!(without_key).to_string(),
                        send(WorkspaceMsg::BruOpenWithoutMigration),
                    ),
                    confirm(
                        t,
                        t!(yes_key).to_string(),
                        send(WorkspaceMsg::BruMigrationAgreed),
                    ),
                ],
                // Esc / scrim is cancel: the project does not open,
                // or the save does not happen.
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
                footer: vec![],
                // No dismiss while migrating: Esc and the scrim do
                // nothing, the migration runs to its end.
                dismiss: Message::App(crate::message::AppMsg::Noop),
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
    }
}
