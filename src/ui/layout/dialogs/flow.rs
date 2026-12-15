//! The flow editor dialog: name, ordered steps with extract rules, the
//! collection's requests to add as steps, and the last run's results
//! (landed in `AppState::runner_dialog` by `app::update::flow`).
//!
//! Every edit writes through to the store at once, so there is no Save
//! button: closing never loses a change.

use std::collections::HashMap;

use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Element, Length};

use rust_i18n::t;

use crate::app::AppState;
use crate::domain::collection::SavedRequest;
use crate::domain::flow::FlowStep;
use crate::message::{FlowMsg, Message};
use crate::services::runner;
use crate::state::flow::FlowDialog;
use crate::ui::components::Surface;
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::components::scroll;
use crate::ui::theme::{MONO, SPACE_MD, SPACE_XS, TEXT_SM, Tokens};

use super::locations::{name_field, translated_label};
use super::{Dialog, WIDE, cancel, confirm, danger, note, paragraph, panel, title};

const STEPS_HEIGHT: f32 = 210.0;
const PICK_HEIGHT: f32 = 92.0;
const RESULTS_HEIGHT: f32 = 150.0;

pub(super) fn flow_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.sidebar.flow_dialog else {
        return Space::new().into();
    };
    let send = Message::Flow;
    let snapshot = state.runner_dialog.as_ref();
    let collection_id = dialog.flow.collection_id.clone();
    let requests: Vec<&SavedRequest> = state
        .requests
        .get(&collection_id)
        .map_or_else(Default::default, |rs| rs.iter().collect());
    let by_id: HashMap<&str, &SavedRequest> =
        requests.iter().map(|r| (r.id.as_str(), *r)).collect();

    let name = name_field(t, t!("dialog.flow_name_placeholder").to_string(), &dialog.flow.name)
        .on_input(move |s| send(FlowMsg::NameChanged(s)));

    let mut body = column![
        translated_label(t, t!("dialog.name_label").to_string()),
        name,
        Space::new().height(SPACE_MD),
        translated_label(t, t!("dialog.steps_label").to_string()),
        panel(t, scroll::vertical(t, steps(t, dialog, &by_id)).height(STEPS_HEIGHT)),
        Space::new().height(SPACE_MD),
        translated_label(t, t!("dialog.add_step_label").to_string()),
        panel(t, scroll::vertical(t, pick_list(t, dialog, &requests)).height(PICK_HEIGHT)),
    ]
    .spacing(SPACE_XS);

    let add_step = button_on(t, Surface::Raised, t!("dialog.add_step").to_string(), Variant::Secondary, Size::Compact)
        .on_press_maybe(
            dialog
                .picked_request
                .is_some()
                .then(|| send(FlowMsg::StepAdded)),
        );
    body = body.push(row![Space::new().width(Length::Fill), add_step].align_y(Alignment::Center));

    let running = snapshot.is_some_and(|d| d.running);
    if running {
        body = body.push(paragraph(t, t!("dialog.running").to_string()));
    } else if let Some(snapshot) = snapshot
        && !snapshot.outcomes.is_empty()
    {
        body = body
            .push(Space::new().height(SPACE_MD))
            .push(translated_label(t, t!("dialog.last_run_label").to_string()))
            .push(panel(
                t,
                scroll::vertical(t, results(t, &snapshot.outcomes)).height(RESULTS_HEIGHT),
            ));
        if let Some(text_note) = &snapshot.note {
            body = body.push(note(text_note.clone(), t.on_raised.status.error));
        }
    }

    let footer = if running {
        vec![
            cancel(t, t!("dialog.cancel_run").to_string(), send(FlowMsg::RunCancelRequested)),
            cancel(t, t!("dialog.close").to_string(), send(FlowMsg::Closed)),
        ]
    } else {
        vec![
            danger(t, t!("dialog.delete_flow").to_string(), send(FlowMsg::DeleteRequested(dialog.flow.id.clone()))),
            cancel(t, t!("dialog.close").to_string(), send(FlowMsg::Closed)),
            confirm(
                t,
                t!("dialog.run_flow").to_string(),
                (!dialog.flow.steps.is_empty()).then(|| send(FlowMsg::RunRequested)),
            ),
        ]
    };

    Dialog {
        width: WIDE,
        title: title(t, if dialog.is_new { t!("sidebar.flows.new_flow").to_string() } else { t!("dialog.flow_title").to_string() }),
        subtitle: Some(paragraph(
            t,
            t!("dialog.flow_subtitle").to_string(),
        )),
        body: body.into(),
        footer,
        dismiss: send(FlowMsg::Closed),
    }
    .view(t)
}

/// The ordered steps, each with its extracts and a draft row for a new one.
fn steps<'a>(
    t: &'a Tokens,
    dialog: &'a FlowDialog,
    by_id: &HashMap<&str, &SavedRequest>,
) -> Element<'a, Message> {
    let send = Message::Flow;
    let mut list = column![].spacing(SPACE_MD);
    if dialog.flow.steps.is_empty() {
        list = list.push(
            text(t!("dialog.flow_no_steps").to_string())
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    }
    for (index, step) in dialog.flow.steps.iter().enumerate() {
        list = list.push(step_row(t, dialog, by_id, index, step));
        for (rule_index, rule) in step.extract.iter().enumerate() {
            let label_text = format!("{} → {{{}}}", rule.describe(), rule.var_name);
            let remove = button_on(t, Surface::Raised, t!("dialog.remove").to_string(), Variant::Ghost, Size::Compact)
                .on_press(send(FlowMsg::ExtractRemoved {
                    step: index,
                    rule: rule_index,
                }));
            list = list.push(
                container(
                    row![
                        text(label_text).size(TEXT_SM).font(MONO).color(t.on_raised.text_muted),
                        Space::new().width(Length::Fill),
                        remove,
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                )
                .padding([0.0, SPACE_MD]),
            );
        }
        // The draft row for this step's next extract.
        let (source, var) = dialog
            .extract_drafts
            .get(index)
            .cloned()
            .unwrap_or_default();
        let source_input =
            text_input("body:data.token · header:X-Token · status", &source)
                .size(TEXT_SM)
                .padding([SPACE_XS, SPACE_MD])
                .on_input(move |s| send(FlowMsg::ExtractSourceChanged(index, s)));
        let var_input = text_input(t!("dialog.extract_variable_placeholder").as_ref(), &var)
            .size(TEXT_SM)
            .padding([SPACE_XS, SPACE_MD])
            .on_input(move |s| send(FlowMsg::ExtractVarChanged(index, s)));
        let add = button_on(t, Surface::Raised, t!("dialog.extract_action").to_string(), Variant::Secondary, Size::Compact)
            .on_press(send(FlowMsg::ExtractAdded(index)));
        list = list.push(
            row![source_input.width(Length::FillPortion(2)), var_input.width(Length::FillPortion(1)), add]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
        );
    }
    container(list).padding(SPACE_MD).into()
}

fn step_row<'a>(
    t: &'a Tokens,
    dialog: &'a FlowDialog,
    by_id: &HashMap<&str, &SavedRequest>,
    index: usize,
    step: &'a FlowStep,
) -> Element<'a, Message> {
    let send = Message::Flow;
    let (name, method) = match by_id.get(step.request_id.as_str()) {
        Some(request) => (request.name.clone(), request.method.as_str().to_owned()),
        None => (t!("dialog.missing_request").to_string(), String::new()),
    };
    let title = format!("{}. {name}", index + 1);
    let up = button_on(t, Surface::Raised, t!("dialog.step_up").to_string(), Variant::Ghost, Size::Compact)
        .on_press_maybe((index > 0).then(|| send(FlowMsg::StepMovedUp(index))));
    let down = button_on(t, Surface::Raised, t!("dialog.step_down").to_string(), Variant::Ghost, Size::Compact)
        .on_press_maybe((index + 1 < dialog.flow.steps.len()).then(|| send(FlowMsg::StepMovedDown(index))));
    let remove = button_on(t, Surface::Raised, t!("dialog.remove").to_string(), Variant::Ghost, Size::Compact)
        .on_press(send(FlowMsg::StepRemoved(index)));
    row![
        text(method).size(TEXT_SM).font(MONO).color(t.on_raised.text_muted),
        text(title).size(TEXT_SM).color(t.text).width(Length::Fill),
        up,
        down,
        remove,
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

/// The collection's requests to add as a step; the picked one is marked.
fn pick_list<'a>(
    t: &'a Tokens,
    dialog: &'a FlowDialog,
    requests: &[&SavedRequest],
) -> Element<'a, Message> {
    let send = Message::Flow;
    let mut list = column![].spacing(SPACE_XS);
    if requests.is_empty() {
        list = list.push(
            text(t!("dialog.flow_no_requests").to_string())
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    }
    for request in requests {
        let picked = dialog.picked_request.as_deref() == Some(request.id.as_str());
        let label_text = format!(
            "{}{} {}",
            if picked { "● " } else { "" },
            request.method.as_str(),
            request.name
        );
        list = list.push(
            button_on(
                t,
                Surface::Raised,
                label_text,
                if picked { Variant::Secondary } else { Variant::Ghost },
                Size::Compact,
            )
            .width(Length::Fill)
            .on_press(send(FlowMsg::StepRequestPicked(request.id.clone()))),
        );
    }
    container(list).padding(SPACE_MD).into()
}

/// One step's outcome: status, pass/fail, and its extract warnings.
fn results<'a>(t: &'a Tokens, outcomes: &[runner::RunOutcome]) -> Element<'a, Message> {
    let mut list = column![].spacing(SPACE_XS);
    list = list.push(paragraph(
        t,
        format!(
            "{} {}, {} failed",
            outcomes.len(),
            if outcomes.len() == 1 { "step" } else { "steps" },
            runner::failure_count(outcomes)
        ),
    ));
    for outcome in outcomes {
        let status = if outcome.status == 0 {
            "—".to_owned()
        } else {
            outcome.status.to_string()
        };
        let verdict = if outcome.passed { "PASS" } else { "FAIL" };
        let line = format!("{} {} · {} · {}", outcome.method, outcome.name, status, verdict);
        list = list.push(text(line).size(TEXT_SM).font(MONO).color(t.text));
        if let Some(error) = &outcome.error {
            list = list.push(text(error.clone()).size(TEXT_SM).color(t.on_raised.status.error));
        }
        for warning in &outcome.warnings {
            list = list.push(
                text(format!("extract warning: {warning}"))
                    .size(TEXT_SM)
                    .color(t.on_raised.status.warning),
            );
        }
    }
    container(list).padding(SPACE_MD).into()
}

#[cfg(test)]
mod tests {
    use crate::message::{FlowMsg, Message};
    use crate::test_support::TempDir;

    #[test]
    fn the_flow_dialog_renders_new_existing_and_after_a_run() {
        let dir = TempDir::new("flow-view");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.collections =
            vec![crate::domain::collection::Collection::new("Shop".into())];
        let collection_id = state.collections[0].id.clone();
        let mut request =
            crate::domain::collection::SavedRequest::new_in(collection_id.clone(), "Login".into());
        request.id = "login".into();
        state.requests.insert(collection_id.clone(), vec![request]);

        // Nothing open: nothing to draw.
        let _ = super::flow_dialog(&state);

        let _ = crate::app::update::update(
            &mut state,
            Message::Flow(FlowMsg::NewRequested(collection_id.clone())),
        );
        let _ = super::flow_dialog(&state);

        let _ = crate::app::update::update(
            &mut state,
            Message::Flow(FlowMsg::StepRequestPicked("login".into())),
        );
        let _ = crate::app::update::update(&mut state, Message::Flow(FlowMsg::StepAdded));
        let _ = crate::app::update::update(
            &mut state,
            Message::Flow(FlowMsg::ExtractSourceChanged(0, "body:token".into())),
        );
        let _ = crate::app::update::update(
            &mut state,
            Message::Flow(FlowMsg::ExtractVarChanged(0, "token".into())),
        );
        let _ = crate::app::update::update(&mut state, Message::Flow(FlowMsg::ExtractAdded(0)));
        let _ = super::flow_dialog(&state);

        // A finished run's outcomes and warnings render.
        state.runner_dialog = Some(crate::services::runner::RunnerDialogState::new(
            collection_id.clone(),
            "F".into(),
        ));
        let (generation, _) = state
            .runner_dialog
            .as_mut()
            .expect("the dialog is open")
            .begin_run();
        state
            .runner_dialog
            .as_mut()
            .expect("the dialog is open")
            .finish_run(
                generation,
                vec![crate::services::runner::RunOutcome {
                    name: "Login".into(),
                    method: "GET".into(),
                    url: "https://x.io/login".into(),
                    status: 200,
                    duration_ms: 3,
                    error: None,
                    tests: Vec::new(),
                    warnings: vec!["extract body:nope → token: body has no 'nope'".into()],
                    passed: true,
                }],
                None,
            );
        let _ = super::flow_dialog(&state);
    }
}
