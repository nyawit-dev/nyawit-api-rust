//! The workspace dialogs: create and rename ask for a name, delete asks
//! for confirmation. A refused name stays in the dialog with the reason.

use iced::Element;
use iced::widget::{Space, column};

use crate::app::AppState;
use crate::message::{Message, WorkspaceMsg};
use crate::state::workspaces::{WorkspaceDialog, workspace_name_input_id};
use crate::ui::theme::SPACE_XS;

use super::locations::name_field;
use super::{Dialog, NARROW, cancel, confirm, danger, label, note, paragraph, title};

pub(in crate::ui::layout) fn workspace_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.workspace_dialog else {
        return Space::new().into();
    };
    let send = Message::Workspace;
    let close = send(WorkspaceMsg::DialogClosed);
    match dialog {
        WorkspaceDialog::Create { name, error } => {
            let field = name_field(t, "Workspace name", name)
                .id(workspace_name_input_id())
                .on_input(move |s| send(WorkspaceMsg::CreateNameChanged(s)))
                .on_submit(send(WorkspaceMsg::CreateConfirmed));
            let mut body = column![
                label(t, "Name"),
                field,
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
                width: NARROW,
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
