//! The workspace dialogs: create and rename ask for a name, delete asks
//! for confirmation. A refused name stays in the dialog with the reason.

use iced::Element;
use iced::widget::{Space, button, column, row, text};
use iced::{Background, Border, Length};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{Message, WorkspaceMsg};
use crate::state::workspaces::{WorkspaceDialog, workspace_name_input_id};
use crate::ui::theme::{RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_SM, UI_FONT, UI_FONT_MEDIUM};

use super::locations::{name_field, translated_label};
use super::{Dialog, MEDIUM, NARROW, cancel, confirm, danger, note, paragraph, title};

pub(in crate::ui::layout) fn workspace_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.workspace_dialog else {
        return Space::new().into();
    };
    let send = Message::Workspace;
    let close = send(WorkspaceMsg::DialogClosed);
    match dialog {
        WorkspaceDialog::Create {
            name,
            template,
            location,
            error,
        } => {
            let field = name_field(t, t!("dialog.workspace_name_placeholder").to_string(), name)
                .id(workspace_name_input_id())
                .on_input(move |s| send(WorkspaceMsg::CreateNameChanged(s)))
                .on_submit(send(WorkspaceMsg::CreateConfirmed));
            let mut templates = column![translated_label(
                t,
                t!("dialog.start_from_label").to_string()
            )];
            for tpl in nyawit_store::templates::TEMPLATES {
                let selected = template == tpl.id;
                let marker = if selected { "● " } else { "○ " };
                templates = templates.push(
                    button(
                        column![
                            text(format!("{marker}{}", tpl.name))
                                .size(TEXT_SM + 1.0)
                                .font(if selected { UI_FONT_MEDIUM } else { UI_FONT })
                                .color(t.text),
                            text(tpl.description)
                                .size(TEXT_SM)
                                .color(t.on_raised.text_muted),
                        ]
                        .spacing(2.0),
                    )
                    .on_press(send(WorkspaceMsg::CreateTemplateSelected(
                        tpl.id.to_owned(),
                    )))
                    .width(Length::Fill)
                    .padding([SPACE_XS + 2.0, SPACE_MD])
                    .style(move |_, status| {
                        use iced::widget::button::Status;
                        iced::widget::button::Style {
                            background: (selected
                                || matches!(status, Status::Hovered | Status::Pressed))
                            .then_some(Background::Color(t.on_raised.hover)),
                            text_color: t.text,
                            border: Border {
                                radius: RADIUS_SM.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }
                    }),
                );
            }
            let location_text = location.as_ref().map_or_else(
                || t!("dialog.workspace_location_default").to_string(),
                |path| path.display().to_string(),
            );
            let mut body = column![
                translated_label(t, t!("dialog.name_label").to_string()),
                field,
                Space::new().height(SPACE_MD),
                translated_label(t, t!("dialog.workspace_location_label").to_string()),
                row![
                    text(location_text).size(TEXT_SM).color(t.text),
                    Space::new().width(Length::Fill),
                    button(
                        text(t!("dialog.browse").to_string())
                            .size(TEXT_SM)
                            .color(t.text)
                    )
                    .on_press(send(WorkspaceMsg::CreateLocationBrowse))
                    .padding([SPACE_XS, SPACE_MD]),
                ],
                Space::new().height(SPACE_MD),
                templates,
                Space::new().height(SPACE_XS),
                note(
                    t!("dialog.workspace_note").to_string(),
                    t.on_raised.text_muted,
                ),
            ];
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            Dialog {
                width: MEDIUM,
                title: title(t, t!("dialog.new_workspace_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, t!("dialog.cancel").to_string(), close.clone()),
                    confirm(
                        t,
                        t!("dialog.create_workspace").to_string(),
                        (!name.trim().is_empty()).then(|| send(WorkspaceMsg::CreateConfirmed)),
                    ),
                ],
                dismiss: close,
            }
            .view(t)
        }
        WorkspaceDialog::Rename { name, error, .. } => {
            let field = name_field(t, t!("dialog.workspace_name_placeholder").to_string(), name)
                .id(workspace_name_input_id())
                .on_input(move |s| send(WorkspaceMsg::RenameNameChanged(s)))
                .on_submit(send(WorkspaceMsg::RenameConfirmed));
            let mut body = column![
                translated_label(t, t!("dialog.name_label").to_string()),
                field
            ];
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            Dialog {
                width: NARROW,
                title: title(t, t!("dialog.rename_workspace_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, t!("dialog.cancel").to_string(), close.clone()),
                    confirm(
                        t,
                        t!("sidebar.action.rename").to_string(),
                        (!name.trim().is_empty()).then(|| send(WorkspaceMsg::RenameConfirmed)),
                    ),
                ],
                dismiss: close,
            }
            .view(t)
        }
        WorkspaceDialog::Delete { name, error, .. } => {
            let mut body = column![paragraph(
                t,
                format!(
                    "Delete workspace '{name}' and everything in it — its collections, \
                     environments, history and tabs? This can't be undone."
                ),
            )];
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            Dialog {
                width: NARROW,
                title: title(t, format!("Delete workspace '{name}'?")),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, t!("dialog.cancel").to_string(), close.clone()),
                    danger(
                        t,
                        t!("dialog.delete_workspace").to_string(),
                        send(WorkspaceMsg::DeleteConfirmed),
                    ),
                ],
                dismiss: close,
            }
            .view(t)
        }
    }
}
