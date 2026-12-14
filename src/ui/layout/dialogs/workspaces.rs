//! The workspace dialogs: create and rename ask for a name, delete asks
//! for confirmation. A refused name stays in the dialog with the reason.

use iced::Element;
use iced::widget::{Space, button, column, text};
use iced::{Background, Border, Length};

use crate::app::AppState;
use crate::message::{Message, WorkspaceMsg};
use crate::state::workspaces::{WorkspaceDialog, workspace_name_input_id};
use crate::ui::theme::{RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_SM, UI_FONT, UI_FONT_MEDIUM};

use super::locations::name_field;
use super::{Dialog, MEDIUM, NARROW, cancel, confirm, danger, label, note, paragraph, title};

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
            error,
        } => {
            let field = name_field(t, "Workspace name", name)
                .id(workspace_name_input_id())
                .on_input(move |s| send(WorkspaceMsg::CreateNameChanged(s)))
                .on_submit(send(WorkspaceMsg::CreateConfirmed));
            let mut templates = column![label(t, "Start from")];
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
            let mut body = column![
                label(t, "Name"),
                field,
                Space::new().height(SPACE_MD),
                templates,
                Space::new().height(SPACE_XS),
                note(
                    "A workspace has its own collections, environments, history and tabs.",
                    t.on_raised.text_muted,
                ),
            ];
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            Dialog {
                width: MEDIUM,
                title: title(t, "New workspace"),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, "Cancel", close.clone()),
                    confirm(
                        t,
                        "Create workspace",
                        (!name.trim().is_empty()).then(|| send(WorkspaceMsg::CreateConfirmed)),
                    ),
                ],
                dismiss: close,
            }
            .view(t)
        }
        WorkspaceDialog::Rename { name, error, .. } => {
            let field = name_field(t, "Workspace name", name)
                .id(workspace_name_input_id())
                .on_input(move |s| send(WorkspaceMsg::RenameNameChanged(s)))
                .on_submit(send(WorkspaceMsg::RenameConfirmed));
            let mut body = column![label(t, "Name"), field];
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            Dialog {
                width: NARROW,
                title: title(t, "Rename workspace"),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, "Cancel", close.clone()),
                    confirm(
                        t,
                        "Rename",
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
                    cancel(t, "Cancel", close.clone()),
                    danger(t, "Delete workspace", send(WorkspaceMsg::DeleteConfirmed)),
                ],
                dismiss: close,
            }
            .view(t)
        }
    }
}
