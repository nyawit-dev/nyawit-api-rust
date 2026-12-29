use base64::Engine as _;
use iced::Task;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::AppState;
use crate::app::request_ops::{format_body, send_request};
use crate::consts::{IMPORT_FILE_LIMIT, PASTE_GUARD_LEN, URL_GUARD_LEN};
use crate::domain::request::{
    BodyType, HttpMethod, RawBodyType, sync_params_from_url, sync_url_from_params,
};
use crate::jobs::JobKind;
use crate::message::{AppMsg, FormatTarget, Message, PickedFile, RequestMsg};
use crate::services::curl;
use crate::services::import::{PastedCommand, classify_pasted_command, httpie};
use crate::state::tabs::{EditKind, Keeps, RequestTabState, body_syntax};
use nyawit_core::text::human_size;

/// Pasted commands above this size parse on the blocking pool, so a huge
/// paste never adds parsing time to iced's own input shaping.
const ASYNC_IMPORT_LEN: usize = 256 * 1024;

/// The Generate Code snippet for `source` at `target`.
/// `{{variables}}` are filled from the active environment (Bruno's
/// Interpolate Variables), so the snippet runs as copied, unless the
/// user asked to keep them.
fn generate_code(
    state: &AppState,
    source: &crate::app::CodegenSource,
    target: nyawit_formats::codegen::CodeTarget,
    extension_id: Option<&str>,
) -> Result<String, String> {
    use crate::app::CodegenSource;
    let (request, collection_id) = match source {
        CodegenSource::ActiveTab => {
            let tab = state.tabs.active_tab();
            let collection_id = tab
                .saved_as
                .as_ref()
                .map(|(id, _)| id.clone())
                .or_else(|| tab.example.as_ref().map(|open| open.collection_id.clone()));
            (tab.to_request(), collection_id)
        }
        CodegenSource::Example {
            collection_id,
            request_id,
            index,
        } => {
            let example = state
                .requests
                .get(collection_id)
                .and_then(|requests| requests.iter().find(|r| r.id == *request_id))
                .and_then(|request| request.examples.get(*index))
                .ok_or_else(|| "Example not found".to_owned())?;
            let mut saved = crate::domain::collection::SavedRequest::new_in(
                collection_id.clone(),
                example.name.clone(),
            );
            saved.method = example.request.method.clone();
            saved.url.clone_from(&example.request.url);
            saved.headers.clone_from(&example.request.headers);
            saved.params.clone_from(&example.request.params);
            saved.body_type = example.request.body_type;
            saved.body.clone_from(&example.request.body);
            (saved.into(), Some(collection_id.clone()))
        }
    };
    let env = if state.chrome.curl_keep_variables {
        None
    } else {
        state.scoped_env_for(collection_id.as_deref())
    };
    let resolved = request.resolve(env.as_ref());
    if let Some(ext_id) = extension_id {
        let dir = state.data_dir.join("extensions");
        let active = state.active_codegen_extensions();
        let (_, granted) = active
            .iter()
            .find(|(id, _)| id == ext_id)
            .ok_or_else(|| format!("Codegen extension {ext_id} is not active or healthy."))?;
        let ext = nyawit_extensions::load_codegen_from_dir(&dir, ext_id, granted)
            .map_err(|e| format!("Failed to load codegen extension {ext_id}: {e}"))?;
        let (mut secret_values, credential_names) =
            crate::app::request_ops::auth_secret_values(&resolved.auth);
        secret_values.extend(crate::app::request_ops::env_secret_values(env.as_ref()));
        let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
        let req = nyawit_extensions::CodegenRequest {
            method: resolved.method.as_str().to_owned(),
            url: resolved.full_url(),
            headers: resolved
                .headers
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            body: match &resolved.body {
                nyawit_core::domain::resolved::ResolvedBody::Raw { text, .. } => Some(text.clone()),
                nyawit_core::domain::resolved::ResolvedBody::GraphQl { query, .. } => {
                    Some(query.clone())
                }
                _ => None,
            },
            credential_names,
        };
        return ext
            .generate_code(&req, &secret_refs)
            .map_err(|e| format!("Codegen extension {ext_id} failed: {e}"));
    }
    nyawit_formats::codegen::generate_target(&resolved, target)
}

/// Open Bruno's Generate Code dialog for `source`, at the target last
/// picked (Shell/curl the first time, as Bruno defaults).
fn open_codegen(state: &mut AppState, source: crate::app::CodegenSource, title: String) {
    let target = state
        .chrome
        .codegen_target
        .unwrap_or(nyawit_formats::codegen::CodeTarget::ShellCurl);
    match generate_code(state, &source, target, None) {
        Ok(command) => {
            state.codegen_dialog = Some(crate::app::CodegenDialog {
                title,
                source,
                target,
                extension_id: None,
                command,
            });
        }
        Err(err) => state.status_message = Some(err),
    }
}

/// The example row menu's Generate Code.
pub(super) fn open_codegen_example(
    state: &mut AppState,
    collection_id: String,
    request_id: String,
    index: usize,
) {
    open_codegen(
        state,
        crate::app::CodegenSource::Example {
            collection_id,
            request_id,
            index,
        },
        "Generate Code - Example".to_owned(),
    );
}

/// Regenerate the open dialog's snippet after a picker change.
fn regenerate_codegen(state: &mut AppState) {
    let Some(dialog) = &state.codegen_dialog else {
        return;
    };
    let (source, target, extension_id) = (
        dialog.source.clone(),
        dialog.target,
        dialog.extension_id.clone(),
    );
    match generate_code(state, &source, target, extension_id.as_deref()) {
        Ok(command) => {
            if let Some(dialog) = &mut state.codegen_dialog {
                dialog.command = command;
            }
        }
        Err(err) => state.status_message = Some(err),
    }
}

/// Sends the active tab unless its URL is empty, and records what went out
/// for the loading state and the failure card.
/// Moves the focus into `field` of the row an append just made, cursor at
/// the end, so typing carries on there: the placeholder the first key went
/// into is a row further down by the next frame.
fn focus_cell(row_id: &str, field: crate::message::KvField) -> Task<Message> {
    let id = crate::ui::components::kv_table::input_id(row_id, field);
    iced::widget::operation::focus(id.clone())
        .chain(iced::widget::operation::move_cursor_to_end(id))
}

fn row_mut<'a>(
    rows: &'a mut [crate::domain::request::KeyValue],
    id: &str,
) -> Option<&'a mut crate::domain::request::KeyValue> {
    rows.iter_mut().find(|r| r.id == id)
}

/// Rewrites an open bulk editor from its rows after they changed outside
/// it: the editor's next edit turns its whole text back into rows.
fn show_rows_in_bulk_editors(tab: &mut RequestTabState) {
    use iced::widget::text_editor::Content;
    if tab.headers_bulk.is_some() {
        tab.headers_bulk = Some(Content::with_text(&serialize_bulk_kv(&tab.headers, false)));
    }
    if tab.params_bulk.is_some() {
        tab.params_bulk = Some(Content::with_text(&serialize_bulk_kv(&tab.params, true)));
    }
}

/// Opens a bulk editor on `rows`, or closes it. Its edits became rows as
/// they were typed, so closing only hides it: parsing the text again would
/// rewrite rows a line can't hold exactly.
fn toggle_bulk_editor(
    bulk: &mut Option<iced::widget::text_editor::Content>,
    rows: &[crate::domain::request::KeyValue],
    params: bool,
) {
    if bulk.take().is_none() {
        *bulk = Some(iced::widget::text_editor::Content::with_text(
            &serialize_bulk_kv(rows, params),
        ));
    }
}

/// Rewrites the URL's query from the params table after a table edit.
fn sync_url_to_params(tab: &mut RequestTabState) {
    let url = sync_url_from_params(&tab.url, &tab.params);
    tab.set_url(url);
    tab.modified = true;
}

/// A batch close (Others / Left / Right / All / Saved): the clean
/// tabs are already closed by the manager; the dirty ones queue up
/// behind the close prompt, one at a time, exactly like closing each
/// by hand. Nothing is auto-saved and nothing is dropped silently —
/// Bruno auto-saves here, Postman prompts; Nyawit prompts, because
/// writing a file the user did not ask to write is the worse surprise.
fn batch_close(state: &mut AppState, closed: usize, dirty: Vec<String>) {
    if dirty.is_empty() {
        if closed > 0 {
            state.status_message = Some(format!("Closed {closed} tab(s)"));
        }
        return;
    }
    state.status_message = Some(format!(
        "{} tab(s) with unsaved changes — review each one",
        dirty.len()
    ));
    state.close_confirm_queue.extend(dirty);
    advance_close_queue(state);
}

/// Shows the close prompt for the next queued dirty tab. Queued tabs
/// that were closed or saved meanwhile are skipped (a saved one
/// closes, as the batch intended); the queue ends when it drains.
pub(super) fn advance_close_queue(state: &mut AppState) {
    if state.close_confirm_tab.is_some() {
        return;
    }
    while !state.close_confirm_queue.is_empty() {
        let id = state.close_confirm_queue.remove(0);
        let found = state
            .tabs
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.modified, t.is_git_diff()));
        match found {
            Some((true, _)) => {
                state.close_confirm_tab = Some(id);
                return;
            }
            Some((false, was_diff)) => {
                state.tabs.close(&id);
                if was_diff {
                    state.git_diff = None;
                }
            }
            None => {}
        }
    }
}

/// Closes the tab with `id`, or asks first when it has unsaved edits. While
/// that question is open, every other close waits for its answer.
fn request_close(state: &mut AppState, id: String) {
    if state.close_confirm_tab.is_some() {
        return;
    }
    super::app_msg::refresh_modified_flags(state);
    match state.tabs.tabs.iter().find(|t| t.id == id) {
        // A diff tab's `modified` is its After side's unsaved edits:
        // closing asks first, exactly like a request tab.
        Some(tab) if tab.modified => state.close_confirm_tab = Some(id),
        Some(tab) => {
            // Closing the diff editor tab closes the diff with it, so
            // the sidebar stops marking the file and no refresh keeps
            // re-reading it.
            let was_diff = tab.is_git_diff();
            state.tabs.close(&id);
            if was_diff {
                state.git_diff = None;
            }
        }
        None => {}
    }
}

fn send(state: &mut AppState) -> Task<Message> {
    // An example tab is read-only: Try opens its request in a real
    // tab first, and only that tab sends.
    if state.tabs.active_tab().is_example()
        || state.tabs.active_tab().is_git_diff()
        || state.tabs.active_tab().url.trim().is_empty()
    {
        return Task::none();
    }
    let task = send_request(state);
    let timeout_ms = state.default_timeout_ms;
    let collection_id = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(id, _)| id.clone());
    let env = state.scoped_env_for(collection_id.as_deref());
    let tab = state.tabs.active_tab_mut();
    let url = nyawit_core::template::resolve_url(&tab.url, env.as_ref());
    tab.sent = Some(crate::state::response_view::Sent::new(
        &tab.method,
        &url,
        std::time::Instant::now(),
    ));
    if !tab.is_loading
        && let Some(resp) = tab.response.take()
    {
        // The same response re-shown (its view refreshed), not a new
        // run: the previous-run diff base must not become itself.
        let previous = tab.previous_response.take();
        tab.set_response(resp, timeout_ms);
        tab.previous_response = previous;
    }
    task
}

/// Addresses what a code editor's task sends back to tab `tab_id`: a Ctrl+V
/// clipboard read can finish after a switch to another tab.
fn for_tab<M: Send + 'static>(
    tab_id: &str,
    task: Task<M>,
    edited: impl Fn(M) -> RequestMsg + Send + 'static,
) -> Task<Message> {
    let tab_id = tab_id.to_owned();
    task.map(move |m| Message::Request(RequestMsg::ForTab(tab_id.clone(), Box::new(edited(m)))))
}

pub(super) fn handle(state: &mut AppState, msg: RequestMsg) -> Task<Message> {
    let (tab, edit) = match &msg {
        RequestMsg::ForTab(tab_id, edit) => (state.tabs.get_mut(tab_id), &**edit),
        edit => (Some(state.tabs.active_tab_mut()), edit),
    };
    let Some(tab) = tab else { return Task::none() };
    let own_step = record_undo(tab, edit);
    let task = apply(state, msg);
    if own_step {
        state.tabs.active_tab_mut().last_edit = None;
    }
    task
}

/// Fetches the active GraphQL tab's schema by introspection, through the
/// normal send path (same URL, headers and auth the tab would send with).
/// Runs before the tab is borrowed for `apply`'s match, like the OAuth flow.
fn graphql_fetch_schema(state: &mut AppState) -> Task<Message> {
    let (tab_id, request, env) = {
        let tab = state.tabs.active_tab_mut();
        if tab.body_type != BodyType::GraphQL || tab.gql_fetching {
            return Task::none();
        }
        tab.gql_fetching = true;
        let collection_id = tab.saved_as.as_ref().map(|(id, _)| id.clone());
        let mut model = tab.to_request();
        model.body.kind = crate::domain::model::BodyKind::Raw(RawBodyType::Json);
        crate::domain::graphql_schema::INTROSPECTION_QUERY.clone_into(&mut model.body.text);
        model.body.graphql_variables.clear();
        (
            tab.id.clone(),
            model,
            state.scoped_env_for(collection_id.as_deref()),
        )
    };
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(e) => {
            if let Some(tab) = state.tabs.get_mut(&tab_id) {
                tab.gql_fetching = false;
            }
            state.status_message = Some(format!("Couldn't fetch the GraphQL schema: {e}"));
            return Task::none();
        }
    };
    let runner = nyawit_core::run::Runner::new(
        state.transport(client),
        nyawit_core::run::SendOptions {
            timeout: state.request_timeout(),
            ..nyawit_core::run::SendOptions::default()
        },
    );
    Task::perform(
        async move {
            let execution = runner.execute(request.resolve(env.as_ref())).await;
            match execution.outcome {
                Ok(response) => {
                    let text = String::from_utf8_lossy(&response.body);
                    serde_json::from_str::<serde_json::Value>(&text)
                        .map_err(|e| format!("the endpoint did not answer with GraphQL JSON: {e}"))
                        .and_then(|json| crate::domain::graphql_schema::parse_introspection(&json))
                }
                Err(e) => Err(e.to_string()),
            }
        },
        move |result| Message::Request(RequestMsg::GraphQLSchemaFetched { tab_id, result }),
    )
}

/// Byte offset of a (line, column-in-chars) cursor position in `content`.
fn byte_offset_of(content: &str, line: usize, col: usize) -> usize {
    let mut offset = 0;
    for (index, text) in content.split('\n').enumerate() {
        if index == line {
            return offset
                + text
                    .char_indices()
                    .nth(col)
                    .map_or(text.len(), |(byte, _)| byte);
        }
        offset += text.len() + 1;
    }
    content.len()
}

/// Recomputes the GraphQL completion menu for the tab's current cursor:
/// the enclosing selection's fields, filtered by the partial word.
fn refresh_graphql_completions(tab: &mut RequestTabState) {
    let Some(schema) = tab.gql_schema.as_ref() else {
        tab.gql_overlay.clear_completions();
        return;
    };
    let content = tab.body_editor.content();
    let (line, col) = tab.body_editor.cursor_position();
    let offset = byte_offset_of(&content, line, col);
    let candidates = crate::domain::graphql_schema::completion_candidates(schema, &content, offset);
    if candidates.is_empty() {
        tab.gql_overlay.clear_completions();
    } else {
        let position = tab
            .body_editor
            .cursor_screen_position()
            .unwrap_or(iced::Point::ORIGIN);
        tab.gql_overlay.set_completions(candidates, position);
    }
}

/// Applies the overlay's selected completion: the partial word before
/// the cursor is replaced by the chosen field name.
fn apply_graphql_completion(tab: &mut RequestTabState) -> Task<Message> {
    let Some(item) = tab.gql_overlay.selected_item().map(str::to_owned) else {
        return Task::none();
    };
    let content = tab.body_editor.content();
    let (line, col) = tab.body_editor.cursor_position();
    let offset = byte_offset_of(&content, line, col);
    let (start, _, _) = crate::domain::graphql_schema::word_range_before_cursor(&content, offset);
    tab.gql_overlay.clear_completions();
    let new_text = format!("{}{}{}", &content[..start], item, &content[offset..]);
    tab.replace_body_text(new_text)
        .map(|m| Message::Request(RequestMsg::BodyEdited(m)))
}

/// Takes one step back (or, `forward`, ahead) in the active tab's history.
/// The tab is unmodified again once it holds what it was last saved as.
fn walk_history(state: &mut AppState, forward: bool) {
    let tab = state.tabs.active_tab_mut();
    if tab.step_history(forward) {
        tab.modified = match &tab.saved_as {
            Some(link) => !crate::app::tree::saved_request(&state.requests, link)
                .is_some_and(|saved| tab.matches_saved(Some(saved))),
            None => !tab.matches_saved(None),
        };
        show_rows_in_bulk_editors(tab);
    }
}

/// Where this workspace's locally stored `OAuth2` token sets live:
/// app data, outside the workspace/collection folders.
pub(crate) fn oauth_state_root(state: &AppState) -> PathBuf {
    crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir)
}

/// Saves `tab`'s current token set to the local token store (0600,
/// outside the project files), so the refresh token and expiry survive
/// a save/reload. Best-effort: a store failure is logged, never blocks
/// the flow that just obtained the token.
pub(crate) fn persist_oauth_token(state_root: &Path, tab: &RequestTabState) {
    if tab.oauth_token_url.trim().is_empty() || tab.oauth_client_id.trim().is_empty() {
        return;
    }
    let set = nyawit_store::oauth_tokens::OAuthTokenSet {
        token_url: tab.oauth_token_url.trim().to_owned(),
        client_id: tab.oauth_client_id.trim().to_owned(),
        access_token: tab.oauth_access_token.clone(),
        refresh_token: (!tab.oauth_refresh_token.is_empty())
            .then(|| tab.oauth_refresh_token.clone()),
        expires_at: tab.oauth_expires_at,
        scope: (!tab.oauth_scopes.trim().is_empty()).then(|| tab.oauth_scopes.trim().to_owned()),
        token_type: Some("Bearer".to_owned()),
    };
    if let Err(err) = nyawit_store::oauth_tokens::put(state_root, set) {
        log::warn!("could not store the OAuth2 token set locally: {err}");
    }
}

/// Drops `tab`'s stored token set (revoked, or the provider said the
/// refresh token is dead). Best-effort, like [`persist_oauth_token`].
pub(crate) fn forget_oauth_token(state_root: &Path, tab: &RequestTabState) {
    let _ = nyawit_store::oauth_tokens::remove(
        state_root,
        tab.oauth_token_url.trim(),
        tab.oauth_client_id.trim(),
    );
}

/// The fields every interactive `OAuth2` action reads off the active
/// tab, cloned so the tab borrow ends before `state.http()`.
struct OAuthAction {
    grant: String,
    auth_url: String,
    device_url: String,
    token_url: String,
    client_id: String,
    client_secret: Option<String>,
    scopes: String,
    refresh_token: String,
    tab_id: String,
    in_flight: bool,
    is_oauth2: bool,
}

fn oauth_action_fields(state: &mut AppState) -> OAuthAction {
    use crate::domain::request::AuthType;
    let tab = state.tabs.active_tab_mut();
    OAuthAction {
        grant: tab.oauth_grant.trim().to_owned(),
        auth_url: tab.oauth_auth_url.trim().to_owned(),
        device_url: tab.oauth_device_url.trim().to_owned(),
        token_url: tab.oauth_token_url.trim().to_owned(),
        client_id: tab.oauth_client_id.trim().to_owned(),
        client_secret: (!tab.oauth_client_secret.is_empty())
            .then(|| tab.oauth_client_secret.clone()),
        scopes: tab.oauth_scopes.trim().to_owned(),
        refresh_token: tab.oauth_refresh_token.clone(),
        tab_id: tab.id.clone(),
        in_flight: tab.oauth_in_flight,
        is_oauth2: tab.auth_type == AuthType::OAuth2,
    }
}

/// The shared guards for an interactive `OAuth2` action: OAuth 2.0
/// selected, no flow already running, and every field in `required`
/// (label, value) present. Returns the status to show when refused.
fn oauth_guard(action: &OAuthAction, required: &[(&str, &str)]) -> Option<String> {
    if !action.is_oauth2 {
        return Some("This is only available with OAuth 2.0 auth selected.".to_owned());
    }
    if action.in_flight {
        return Some("An OAuth2 sign-in is already running for this tab.".to_owned());
    }
    let missing: Vec<&str> = required
        .iter()
        .filter(|(_, value)| value.trim().is_empty())
        .map(|(label, _)| *label)
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "Can't continue yet: {} {} missing.",
            missing.join(", "),
            if missing.len() == 1 { "is" } else { "are" },
        )
    })
}

/// Marks the active tab's flow running with a fresh cancel flag and
/// returns the flag for the flow task.
fn oauth_begin(state: &mut AppState) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let tab = state.tabs.active_tab_mut();
    tab.oauth_in_flight = true;
    tab.oauth_device_prompt = None;
    tab.oauth_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    tab.oauth_cancel.clone()
}

fn oauth_http_client(state: &AppState) -> Result<reqwest::Client, String> {
    state
        .http()
        .cloned()
        .map_err(|err| format!("Couldn't set up the HTTP client: {err}"))
}

/// Starts the interactive `OAuth2` flow for the active tab: the
/// authorization-code + `PKCE` browser flow, or the device grant's
/// first step (the poll starts when the code arrives). Runs before the
/// tab is borrowed for `apply`'s match, because it needs
/// `state.http()` (a whole-state borrow) while the arm below only has
/// the tab.
fn oauth_get_token(state: &mut AppState) -> Task<Message> {
    let action = oauth_action_fields(state);
    let device = action.grant == "device_code";
    if !device && !matches!(action.grant.as_str(), "" | "authorization_code") {
        state.status_message = Some(
            "This grant fetches its token when the request is sent; there is no sign-in to run."
                .to_owned(),
        );
        return Task::none();
    }
    let required: &[(&str, &str)] = if device {
        &[
            ("Device Authorization URL", &action.device_url),
            ("Access Token URL", &action.token_url),
            ("Client ID", &action.client_id),
        ]
    } else {
        &[
            ("Auth URL", &action.auth_url),
            ("Access Token URL", &action.token_url),
            ("Client ID", &action.client_id),
        ]
    };
    if let Some(refusal) = oauth_guard(&action, required) {
        state.status_message = Some(refusal);
        return Task::none();
    }
    let client = match oauth_http_client(state) {
        Ok(client) => client,
        Err(err) => {
            state.status_message = Some(err);
            return Task::none();
        }
    };
    let cancel = oauth_begin(state);
    let tab_id = action.tab_id;
    if device {
        state.status_message = Some(crate::i18n::tr("Requesting a device code…").to_owned());
        let (device_url, client_id, client_secret, scopes) = (
            action.device_url,
            action.client_id,
            action.client_secret,
            action.scopes,
        );
        Task::perform(
            async move {
                nyawit_http::oauth::request_device_code(
                    &client,
                    &device_url,
                    &client_id,
                    client_secret.as_deref(),
                    &scopes,
                )
                .await
            },
            move |result| {
                Message::Request(RequestMsg::ForTab(
                    tab_id.clone(),
                    Box::new(RequestMsg::OAuthDeviceCodeReceived(result)),
                ))
            },
        )
    } else {
        state.status_message =
            Some(crate::i18n::tr("Opening the browser for OAuth2 sign-in…").to_owned());
        let (auth_url, token_url, client_id, client_secret, scopes) = (
            action.auth_url,
            action.token_url,
            action.client_id,
            action.client_secret,
            action.scopes,
        );
        Task::perform(
            async move {
                nyawit_http::oauth::run_browser_flow(
                    &client,
                    &auth_url,
                    &token_url,
                    &client_id,
                    client_secret.as_deref(),
                    &scopes,
                    cancel,
                )
                .await
            },
            move |result| {
                Message::Request(RequestMsg::ForTab(
                    tab_id.clone(),
                    Box::new(RequestMsg::OAuthTokenReceived(result)),
                ))
            },
        )
    }
}

/// The device endpoint answered: show the user code on the tab and
/// start polling for the token. The `device_code` credential goes
/// straight into the poll task; only the prompt is kept on the tab.
fn oauth_device_code_received(
    state: &mut AppState,
    tab_id: &str,
    result: Result<nyawit_core::oauth::DeviceAuthorization, String>,
) -> Task<Message> {
    let device = match result {
        Ok(device) => device,
        Err(err) => {
            if let Some(tab) = state.tabs.get_mut(tab_id) {
                tab.oauth_in_flight = false;
                tab.oauth_device_prompt = None;
            }
            state.status_message = Some(format!("OAuth2 device sign-in failed: {err}"));
            return Task::none();
        }
    };
    let (token_url, client_id, client_secret, cancel) = {
        let Some(tab) = state.tabs.get_mut(tab_id) else {
            return Task::none();
        };
        tab.oauth_device_prompt = Some(crate::state::tabs::OAuthDevicePrompt {
            user_code: device.user_code.clone(),
            verification_uri: device.verification_uri.clone(),
            verification_uri_complete: device.verification_uri_complete.clone(),
        });
        (
            tab.oauth_token_url.trim().to_owned(),
            tab.oauth_client_id.trim().to_owned(),
            (!tab.oauth_client_secret.is_empty()).then(|| tab.oauth_client_secret.clone()),
            tab.oauth_cancel.clone(),
        )
    };
    let client = match oauth_http_client(state) {
        Ok(client) => client,
        Err(err) => {
            if let Some(tab) = state.tabs.get_mut(tab_id) {
                tab.oauth_in_flight = false;
                tab.oauth_device_prompt = None;
            }
            state.status_message = Some(err);
            return Task::none();
        }
    };
    state.status_message = Some(format!(
        "Enter code {} at {} to approve this sign-in.",
        device.user_code,
        device.verification_link()
    ));
    let tab_id = tab_id.to_owned();
    Task::perform(
        async move {
            nyawit_http::oauth::poll_device_token(
                &client,
                &token_url,
                &device,
                &client_id,
                client_secret.as_deref(),
                &cancel,
            )
            .await
        },
        move |result| {
            Message::Request(RequestMsg::ForTab(
                tab_id.clone(),
                Box::new(RequestMsg::OAuthTokenReceived(result)),
            ))
        },
    )
}

/// Revokes the active tab's `OAuth2` tokens (refresh first, then access)
/// at the revocation endpoint: the field's URL when typed, else the
/// one derived from the token URL (`/token` → `/revoke`). Success
/// clears both tokens on the tab; failure keeps them and says why.
fn oauth_revoke(state: &mut AppState) -> Task<Message> {
    use crate::domain::request::AuthType;
    let tab = state.tabs.active_tab();
    if tab.auth_type != AuthType::OAuth2 {
        state.status_message =
            Some("Revoke is only available with OAuth 2.0 auth selected.".to_owned());
        return Task::none();
    }
    if tab.oauth_in_flight {
        state.status_message =
            Some("An OAuth2 operation is already running for this tab.".to_owned());
        return Task::none();
    }
    let revocation_url = if tab.oauth_revoke_url.trim().is_empty() {
        match nyawit_http::oauth::derive_revocation_url(&tab.oauth_token_url) {
            Some(url) => url,
            None => {
                state.status_message = Some(
                    "Can't derive a revocation URL from the Access Token URL —                      fill in the Revocation URL field."
                        .to_owned(),
                );
                return Task::none();
            }
        }
    } else {
        tab.oauth_revoke_url.trim().to_owned()
    };
    let refresh_token = tab.oauth_refresh_token.clone();
    let access_token = tab.oauth_access_token.clone();
    if refresh_token.is_empty() && access_token.is_empty() {
        state.status_message = Some("No OAuth2 tokens to revoke on this request.".to_owned());
        return Task::none();
    }
    let client_id = tab.oauth_client_id.trim().to_owned();
    let client_secret =
        (!tab.oauth_client_secret.is_empty()).then(|| tab.oauth_client_secret.clone());
    let tab_id = tab.id.clone();
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(err) => {
            state.status_message = Some(format!("Couldn't set up the HTTP client: {err}"));
            return Task::none();
        }
    };
    state.tabs.active_tab_mut().oauth_in_flight = true;
    state.status_message = Some("Revoking OAuth2 tokens…".to_owned());
    Task::perform(
        async move {
            // Refresh first: revoking it usually takes the access
            // tokens with it; the access revoke after is belt and braces.
            nyawit_http::oauth::revoke(
                &client,
                &revocation_url,
                &refresh_token,
                Some("refresh_token"),
                &client_id,
                client_secret.as_deref(),
            )
            .await
            .map_err(|err| err.message)?;
            nyawit_http::oauth::revoke(
                &client,
                &revocation_url,
                &access_token,
                Some("access_token"),
                &client_id,
                client_secret.as_deref(),
            )
            .await
            .map_err(|err| err.message)
        },
        move |result| {
            Message::Request(RequestMsg::ForTab(
                tab_id.clone(),
                Box::new(RequestMsg::OAuthRevoked(result)),
            ))
        },
    )
}

/// Cancel: set the running flow's flag; its result message clears the
/// in-flight state when the wait/poll loop notices.
fn oauth_cancel_flow(state: &mut AppState) -> Task<Message> {
    let tab = state.tabs.active_tab_mut();
    if tab.oauth_in_flight {
        tab.oauth_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        state.status_message = Some("Cancelling the OAuth2 sign-in…".to_owned());
    }
    Task::none()
}

/// Refresh now: trade the stored refresh token for a fresh access
/// token (the same exchange send-time auto-renew runs).
fn oauth_refresh_token(state: &mut AppState) -> Task<Message> {
    let action = oauth_action_fields(state);
    if let Some(refusal) = oauth_guard(
        &action,
        &[
            ("Access Token URL", &action.token_url),
            ("Client ID", &action.client_id),
            ("Refresh Token (sign in first)", &action.refresh_token),
        ],
    ) {
        state.status_message = Some(refusal);
        return Task::none();
    }
    let client = match oauth_http_client(state) {
        Ok(client) => client,
        Err(err) => {
            state.status_message = Some(err);
            return Task::none();
        }
    };
    let _ = oauth_begin(state);
    state.status_message = Some("Refreshing OAuth2 token…".to_owned());
    let tab_id = action.tab_id;
    let (token_url, refresh_token, client_id, client_secret) = (
        action.token_url,
        action.refresh_token,
        action.client_id,
        action.client_secret,
    );
    Task::perform(
        async move {
            nyawit_http::oauth::refresh(
                &client,
                &token_url,
                &refresh_token,
                &client_id,
                client_secret.as_deref(),
            )
            .await
        },
        move |result| {
            Message::Request(RequestMsg::ForTab(
                tab_id.clone(),
                Box::new(RequestMsg::OAuthTokenReceived(result)),
            ))
        },
    )
}

/// The revocation endpoint answered: on success the local token set
/// (tab fields and the local store) is cleared with it; on failure the
/// local copy stays, because the token may still be live.
fn oauth_revoked(state: &mut AppState, tab_id: &str, result: Result<(), String>) -> Task<Message> {
    match result {
        Ok(()) => {
            if let Some(tab) = state.tabs.get_mut(tab_id) {
                tab.oauth_in_flight = false;
                tab.oauth_device_prompt = None;
                tab.oauth_access_token.clear();
                tab.oauth_refresh_token.clear();
                tab.oauth_expires_at = None;
                tab.modified = true;
                forget_oauth_token(
                    &crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir),
                    tab,
                );
            }
            state.status_message =
                Some("OAuth2 token revoked and cleared from this request.".to_owned());
        }
        Err(err) => {
            if let Some(tab) = state.tabs.get_mut(tab_id) {
                tab.oauth_in_flight = false;
            }
            state.status_message = Some(format!(
                "OAuth2 revocation failed ({err}); the local token was kept"
            ));
        }
    }
    Task::none()
}

/// Load the locally stored token set for this tab's endpoint + client
/// (the refresh token and expiry that never enter the project files).
fn oauth_load_saved(state: &mut AppState) -> Task<Message> {
    let action = oauth_action_fields(state);
    if let Some(refusal) = oauth_guard(
        &action,
        &[
            ("Access Token URL", &action.token_url),
            ("Client ID", &action.client_id),
        ],
    ) {
        state.status_message = Some(refusal);
        return Task::none();
    }
    match nyawit_store::oauth_tokens::get(
        &oauth_state_root(state),
        &action.token_url,
        &action.client_id,
    ) {
        Ok(Some(set)) => {
            let now = nyawit_core::time::now_epoch_seconds();
            let expired = set.refresh_due(now);
            let tab = state.tabs.active_tab_mut();
            tab.oauth_access_token = set.access_token;
            if let Some(refresh_token) = set.refresh_token {
                tab.oauth_refresh_token = refresh_token;
            }
            tab.oauth_expires_at = set.expires_at;
            tab.modified = true;
            state.status_message = Some(if expired {
                "Saved OAuth2 token loaded; it has expired and will refresh on send.".to_owned()
            } else {
                "Saved OAuth2 token loaded.".to_owned()
            });
        }
        Ok(None) => {
            state.status_message =
                Some("No saved OAuth2 token for this Access Token URL and Client ID.".to_owned());
        }
        Err(err) => {
            state.status_message = Some(format!("Couldn't read the saved OAuth2 token: {err}"));
        }
    }
    Task::none()
}

fn apply(state: &mut AppState, msg: RequestMsg) -> Task<Message> {
    // Interactive OAuth2 actions run before the tab borrow below: they
    // need `state.http()` / the token store (whole-state borrows).
    match msg {
        RequestMsg::OAuthGetToken => oauth_get_token(state),
        RequestMsg::OAuthCancelFlow => oauth_cancel_flow(state),
        RequestMsg::OAuthRefreshToken => oauth_refresh_token(state),
        RequestMsg::OAuthRevoke => oauth_revoke(state),
        RequestMsg::OAuthLoadSavedToken => oauth_load_saved(state),
        RequestMsg::ForTab(tab_id, inner) => match *inner {
            RequestMsg::OAuthDeviceCodeReceived(result) => {
                oauth_device_code_received(state, &tab_id, result)
            }
            RequestMsg::OAuthRevoked(result) => oauth_revoked(state, &tab_id, result),
            inner => apply_tab(state, RequestMsg::ForTab(tab_id, Box::new(inner))),
        },
        msg => apply_tab(state, msg),
    }
}

fn apply_tab(state: &mut AppState, msg: RequestMsg) -> Task<Message> {
    if matches!(msg, RequestMsg::GraphQLFetchSchema) {
        return graphql_fetch_schema(state);
    }
    let (tab, msg) = match msg {
        RequestMsg::ForTab(tab_id, msg) => {
            let Some(tab) = state.tabs.get_mut(&tab_id) else {
                return Task::none();
            };
            (tab, *msg)
        }
        msg => (state.tabs.active_tab_mut(), msg),
    };
    match msg {
        RequestMsg::Undo => walk_history(state, false),
        RequestMsg::Redo => walk_history(state, true),
        RequestMsg::Pasted(edit) => return handle(state, *edit),
        RequestMsg::UrlChanged(v) => {
            tab.url = v;
            // Keep the paste-routing editor in sync; the visible field is
            // a single-line input and does not read it, so this cannot
            // reset its cursor.
            tab.url_editor = iced::widget::text_editor::Content::with_text(&tab.url);
            tab.url_editor
                .perform(iced::widget::text_editor::Action::Move(
                    iced::widget::text_editor::Motion::DocumentEnd,
                ));
            tab.params = sync_params_from_url(&tab.url, &tab.params);
            tab.modified = true;
            show_rows_in_bulk_editors(tab);
        }
        RequestMsg::UrlEdited(action) => {
            use iced::widget::text_editor::{Action as UrlAction, Edit as UrlEdit};
            tab.revealed = true;
            match action {
                // The bar is single-line: Enter never lands.
                UrlAction::Edit(UrlEdit::Enter) => return Task::none(),
                // Pasted curl/HTTPie commands never enter the widget: they go
                // straight to import with their newlines intact (the bar
                // would flatten them, corrupting multi-line bodies). Huge
                // non-command pastes are rejected with a status note instead
                // of freezing the input.
                UrlAction::Edit(UrlEdit::Paste(text)) if paste_bypasses_url_bar(&text) => {
                    return match classify_pasted_command(&text) {
                        PastedCommand::Curl => {
                            handle(state, RequestMsg::ImportCurl(text.to_string()))
                        }
                        PastedCommand::Httpie => {
                            handle(state, RequestMsg::ImportHttpie(text.to_string()))
                        }
                        PastedCommand::Other => {
                            handle(state, RequestMsg::OversizedUrlRejected(text.len()))
                        }
                    };
                }
                UrlAction::Edit(UrlEdit::Paste(text)) => {
                    // URLs are single-line: drop raw line breaks (a trailing
                    // newline from terminal copies is the common case) rather
                    // than growing the bar.
                    let clean = text.replace("\r\n", "").replace(['\r', '\n'], "");
                    tab.url_editor
                        .perform(UrlAction::Edit(UrlEdit::Paste(Arc::new(clean))));
                    let new_url = tab.url_editor.text();
                    return handle(state, RequestMsg::UrlChanged(new_url));
                }
                action => {
                    let edits = url_action_edits_content(&action);
                    tab.url_editor.perform(action);
                    // Only content edits flow on to params, undo and dirty;
                    // navigation and selection mark nothing.
                    if edits {
                        let new_url = tab.url_editor.text();
                        return handle(state, RequestMsg::UrlChanged(new_url));
                    }
                    return Task::none();
                }
            }
        }
        RequestMsg::MethodChanged(m) => {
            if tab.method != m {
                tab.custom_method_open = m.is_custom();
                tab.custom_method_input = if m.is_custom() {
                    m.as_str().to_owned()
                } else {
                    String::new()
                };
                tab.method = m;
                tab.modified = true;
            }
            state.chrome.open_menu = None;
        }
        RequestMsg::CustomMethodOpened => {
            tab.custom_method_open = true;
            if tab.custom_method_input.is_empty() && tab.method.is_custom() {
                tab.custom_method_input = tab.method.as_str().to_owned();
            }
            state.chrome.open_menu = None;
        }
        RequestMsg::CustomMethodChanged(text) => {
            // Kept verbatim while typing; a valid token becomes the
            // method at once (a standard name typed here becomes that
            // standard method), an invalid one changes nothing sent.
            if let Ok(method) = text.trim().parse::<HttpMethod>()
                && tab.method != method
            {
                tab.method = method;
                tab.modified = true;
            }
            tab.custom_method_input = text;
        }
        RequestMsg::BinaryPickFile => {
            let tab_id = tab.id.clone();
            return Task::perform(
                async move {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Select file to send as the body")
                        .pick_file()
                        .await?;
                    Some(read_upload(file.path()).await)
                },
                move |picked| match picked {
                    Some(file) => Message::Request(RequestMsg::BinaryFilePicked { tab_id, file }),
                    None => Message::App(AppMsg::Noop),
                },
            );
        }
        RequestMsg::BinaryFilePicked { tab_id, file } => {
            let Some(target) = state.tabs.get_mut(&tab_id) else {
                return Task::none();
            };
            match file {
                Ok(picked) => {
                    target.checkpoint(crate::state::tabs::Keeps::Form);
                    target.binary_body.mime_type = guess_mime(&picked.name);
                    target.body_file_mime =
                        target.binary_body.mime_type.clone().unwrap_or_default();
                    target.binary_body.file_name = Some(picked.name.clone());
                    target.binary_body.data = None;
                    target.body_file_name = picked.name;
                    target.body_file_path = picked.path;
                    target.body_file_size = Some(picked.size);
                    target.body_type = BodyType::Binary;
                    target.modified = true;
                }
                Err(error) => state.status_message = Some(error),
            }
        }
        RequestMsg::BinaryClear => {
            if !tab.binary_body.is_empty()
                || !tab.body_file_path.is_empty()
                || !tab.body_file_mime.is_empty()
                || tab.body_file_tus
            {
                tab.binary_body = Default::default();
                tab.body_file_path.clear();
                tab.body_file_name.clear();
                tab.body_file_size = None;
                // The MIME type and tus flag describe the removed
                // file; leaving them would resurrect on the next pick
                // (and in the saved request).
                tab.body_file_mime.clear();
                tab.body_file_tus = false;
                tab.modified = true;
            }
        }
        RequestMsg::BinaryMimeChanged(text) => {
            let mime = text.trim();
            tab.binary_body.mime_type = (!mime.is_empty()).then(|| mime.to_owned());
            mime.clone_into(&mut tab.body_file_mime);
            tab.modified = true;
        }
        RequestMsg::TimeoutEdited(text) => {
            // The field's text is kept verbatim; only a parseable value (or
            // an empty field, meaning the app-wide default) changes what a
            // send would use.
            let parsed = if text.trim().is_empty() {
                Some(None)
            } else {
                text.trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|ms| *ms > 0)
                    .map(Some)
            };
            if let Some(timeout_ms) = parsed
                && tab.timeout_ms != timeout_ms
            {
                tab.timeout_ms = timeout_ms;
                tab.modified = true;
            }
            tab.timeout_input = text;
        }
        RequestMsg::TabSelected(t) => tab.active_request_tab = t,
        RequestMsg::BodyEdited(msg) => {
            // GraphQL completion owns the navigation keys while its menu
            // is up: arrows move the selection, Enter confirms.
            if tab.body_type == BodyType::GraphQL && tab.gql_overlay.is_visible() {
                use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;
                match &msg {
                    EditorMessage::Action(nyawit_editor::Action::MoveDown { .. }) => {
                        tab.gql_overlay.navigate(1);
                        return Task::none();
                    }
                    EditorMessage::Action(nyawit_editor::Action::MoveUp { .. }) => {
                        tab.gql_overlay.navigate(-1);
                        return Task::none();
                    }
                    EditorMessage::Action(nyawit_editor::Action::InsertChar('\n')) => {
                        return apply_graphql_completion(tab);
                    }
                    _ => {}
                }
            }
            let content_changed = msg.edits_content();
            if content_changed {
                tab.modified = true;
                // A format still running would overwrite what was just typed.
                tab.jobs.cancel(JobKind::Format);
            }
            let task = tab.body_editor.update(&msg);
            // Keep the editor's language in step with what the buffer now holds.
            //
            // The syntax is otherwise fixed at construction, so pasting or typing
            // JSON into a body that was created as plain text (a new tab whose
            // type is still None, or a restored non-JSON request) left it
            // tokenized as text — the "paste JSON and it isn't highlighted"
            // report. `set_syntax` is a no-op when nothing changes, so this only
            // does work on the transition.
            if content_changed {
                // Only the first and last non-space characters decide this, so
                // ask the editor for those rather than calling `content()`
                // (a full buffer copy) on every keystroke. GraphQL is excluded:
                // its queries are brace-delimited too, and tokenizing them as
                // JSON paints the whole buffer as malformed.
                let looks_json = tab.body_editor.looks_structural()
                    && !matches!(tab.body_type, BodyType::GraphQL);
                let syntax = if body_syntax(tab.body_type) == "json" || looks_json {
                    "json"
                } else {
                    "txt"
                };
                tab.body_editor.set_syntax(syntax);
            }
            if tab.body_type == BodyType::GraphQL {
                refresh_graphql_completions(tab);
            }
            return for_tab(&tab.id, task, RequestMsg::BodyEdited);
        }
        RequestMsg::GraphQLSchemaFetched { tab_id, result } => {
            let Some(target) = state.tabs.get_mut(&tab_id) else {
                return Task::none();
            };
            target.gql_fetching = false;
            match result {
                Ok(schema) => {
                    let types = schema.types.len();
                    target.gql_schema = Some(schema);
                    target.gql_overlay.clear_completions();
                    state.status_message = Some(format!("GraphQL schema loaded: {types} types"));
                }
                Err(e) => {
                    target.gql_schema = None;
                    state.status_message = Some(format!("Couldn't fetch the GraphQL schema: {e}"));
                }
            }
            return Task::none();
        }
        RequestMsg::GraphQlOverlay(crate::message::GraphQlOverlayMsg::Selected(index)) => {
            tab.gql_overlay.select(index);
            return apply_graphql_completion(tab);
        }
        // Handled before the tab borrow (it needs `state.http()`), see
        // the early return at the top of `apply`.
        RequestMsg::GraphQLFetchSchema => {}
        RequestMsg::GraphQLVariablesEdited(msg) => {
            if msg.edits_content() {
                tab.modified = true;
            }
            // Always JSON, never sniffed: this pane only ever holds variables.
            tab.graphql_variables_editor.set_syntax("json");
            let task = tab.graphql_variables_editor.update(&msg);
            return for_tab(&tab.id, task, RequestMsg::GraphQLVariablesEdited);
        }
        RequestMsg::AssertionAdded => {
            tab.assertions
                .push(crate::domain::collection::Assertion::new(
                    "res.status".into(),
                    "eq".into(),
                    "200".into(),
                ));
            tab.modified = true;
        }
        RequestMsg::AssertionRemoved(index) => {
            if index < tab.assertions.len() {
                tab.assertions.remove(index);
                tab.modified = true;
            }
        }
        RequestMsg::AssertionToggled(index) => {
            if let Some(assertion) = tab.assertions.get_mut(index) {
                assertion.enabled = !assertion.enabled;
                tab.modified = true;
            }
        }
        RequestMsg::AssertionExpressionChanged(index, value) => {
            if let Some(assertion) = tab.assertions.get_mut(index) {
                assertion.expression = value;
                tab.modified = true;
            }
        }
        RequestMsg::AssertionOperatorChanged(index, value) => {
            if let Some(assertion) = tab.assertions.get_mut(index) {
                assertion.operator = value;
                tab.modified = true;
            }
        }
        RequestMsg::AssertionValueChanged(index, value) => {
            if let Some(assertion) = tab.assertions.get_mut(index) {
                assertion.value = value;
                tab.modified = true;
            }
        }
        RequestMsg::DocsEdited(msg) => {
            if msg.edits_content() {
                tab.modified = true;
            }
            let task = tab.docs_editor.update(&msg);
            tab.docs = tab.docs_editor.content();
            return for_tab(&tab.id, task, RequestMsg::DocsEdited);
        }
        RequestMsg::OAuthAdvancedToggled => {
            tab.oauth_advanced_open = !tab.oauth_advanced_open;
        }
        RequestMsg::DocsEditToggled => {
            tab.docs_editing = !tab.docs_editing;
            if tab.docs_editing && tab.docs_editor.content() != tab.docs {
                tab.docs_editor =
                    crate::ui::widgets::nyawit_editor::NyawitEditor::new(&tab.docs, "md", false);
            }
        }
        RequestMsg::DescriptionChanged(value) => {
            tab.description = value;
            tab.modified = true;
        }
        RequestMsg::TagInputChanged(value) => {
            tab.tag_input = value;
        }
        RequestMsg::TagAdded => {
            let tag = tab.tag_input.trim().to_owned();
            if !tag.is_empty() && !tab.tags.contains(&tag) {
                tab.tags.push(tag);
                tab.modified = true;
            }
            tab.tag_input.clear();
        }
        RequestMsg::TagRemoved(index) => {
            if index < tab.tags.len() {
                tab.tags.remove(index);
                tab.modified = true;
            }
        }
        RequestMsg::FollowRedirectsToggled => {
            tab.network.follow_redirects = !tab.network.follow_redirects;
            tab.modified = true;
        }
        RequestMsg::EncodeUrlToggled => {
            tab.network.encode_url = !tab.network.encode_url;
            tab.modified = true;
        }
        RequestMsg::MaxRedirectsEdited(text) => {
            if let Ok(max) = text.trim().parse::<u32>()
                && tab.network.max_redirects != max
            {
                tab.network.max_redirects = max;
                tab.modified = true;
            }
            tab.max_redirects_input = text;
        }
        RequestMsg::VerifyTlsCycled => {
            tab.network.verify_tls = match tab.network.verify_tls {
                None => Some(true),
                Some(true) => Some(false),
                Some(false) => None,
            };
            tab.modified = true;
        }
        RequestMsg::ProxyEdited(text) => {
            let proxy = (!text.trim().is_empty()).then(|| text.trim().to_owned());
            if tab.network.proxy != proxy {
                tab.network.proxy = proxy;
                tab.modified = true;
            }
            tab.proxy_input = text;
        }
        RequestMsg::PreRequestScriptEdited(msg) => {
            if msg.edits_content() {
                tab.modified = true;
            }
            let task = tab.pre_request_editor.update(&msg);
            return for_tab(&tab.id, task, RequestMsg::PreRequestScriptEdited);
        }
        RequestMsg::TestScriptEdited(msg) => {
            if msg.edits_content() {
                tab.modified = true;
            }
            let task = tab.test_editor.update(&msg);
            return for_tab(&tab.id, task, RequestMsg::TestScriptEdited);
        }
        RequestMsg::ForTab(..) => {}
        RequestMsg::NewTab => {
            if state.tabs.shows_start() {
                // Reveal the untouched startup placeholder instead of pushing
                // a second "New Request" tab alongside it.
                state.tabs.reveal_active();
            } else {
                state.tabs.new_tab();
            }
            return super::app_msg::focus_url_bar(state);
        }
        RequestMsg::NewTabOf(kind) => {
            state.tabs.new_tab_of(kind);
            return super::app_msg::focus_url_bar(state);
        }
        RequestMsg::ProtocolChanged(kind) => {
            state.chrome.open_menu = None;
            if tab.ws.connected || tab.ws.connecting || tab.sse.connected || tab.sse.connecting {
                // A live stream belongs to the old protocol; converting
                // under it would leave the feed lying about its URL.
                state.status_message = Some(
                    "Disconnect first — a tab can't change protocol while connected".to_owned(),
                );
            } else if tab.kind() != kind {
                tab.set_kind(kind);
                tab.modified = true;
            }
        }
        RequestMsg::CloseTab(id) => {
            request_close(state, id);
            return Task::none();
        }
        RequestMsg::CloseCurrentTab => {
            let id = state.tabs.active_tab().id.clone();
            request_close(state, id);
            return Task::none();
        }
        RequestMsg::ConfirmCloseTab => {
            if let Some(id) = state.close_confirm_tab.take() {
                let was_diff = state
                    .tabs
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .is_some_and(crate::state::tabs::RequestTabState::is_git_diff);
                state.tabs.close(&id);
                if was_diff {
                    state.git_diff = None;
                }
            }
            advance_close_queue(state);
            return Task::none();
        }
        RequestMsg::CancelCloseTab => {
            // Cancel answers the whole batch, not just this tab: the
            // remaining queued tabs stay open untouched.
            state.close_confirm_tab = None;
            state.close_confirm_queue.clear();
            return Task::none();
        }
        RequestMsg::SaveAndCloseTab => {
            let Some(id) = state.close_confirm_tab.take() else {
                return Task::none();
            };
            let task = super::save_dialog::save_and_close(state, &id);
            // Saved and closed in place: walk to the next queued tab.
            // A save dialog now open advances the queue when it lands.
            if state.save_dialog.is_none() {
                advance_close_queue(state);
            }
            return task;
        }
        RequestMsg::SwitchTab(i) => {
            state.chrome.open_menu = None;
            state.tabs.switch_to(i);
            return Task::none();
        }
        RequestMsg::TogglePinTab(id) => {
            state.tabs.toggle_pin(&id);
            return Task::none();
        }
        RequestMsg::DuplicateTab(id) => {
            if !state.tabs.duplicate(&id) {
                state.status_message = Some("Example and diff tabs can't be duplicated".to_owned());
            }
            return Task::none();
        }
        RequestMsg::CloseOtherTabs(id) => {
            super::app_msg::refresh_modified_flags(state);
            let (closed, dirty) = state.tabs.close_others(&id);
            batch_close(state, closed, dirty);
            return Task::none();
        }
        RequestMsg::CloseTabsToRight(id) => {
            super::app_msg::refresh_modified_flags(state);
            let (closed, dirty) = state.tabs.close_to_right(&id);
            batch_close(state, closed, dirty);
            return Task::none();
        }
        RequestMsg::CloseTabsToLeft(id) => {
            super::app_msg::refresh_modified_flags(state);
            let (closed, dirty) = state.tabs.close_to_left(&id);
            batch_close(state, closed, dirty);
            return Task::none();
        }
        RequestMsg::CloseAllTabs => {
            super::app_msg::refresh_modified_flags(state);
            let (closed, dirty) = state.tabs.close_all();
            batch_close(state, closed, dirty);
            return Task::none();
        }
        RequestMsg::CloseSavedTabs => {
            super::app_msg::refresh_modified_flags(state);
            let (closed, dirty) = state.tabs.close_saved();
            batch_close(state, closed, dirty);
            return Task::none();
        }
        RequestMsg::MoveTab(id, delta) => {
            state.tabs.move_tab(&id, delta);
            return Task::none();
        }
        RequestMsg::ReopenClosedTab => {
            if !state.tabs.reopen_closed() {
                state.status_message = Some("No closed tab to reopen".to_owned());
            }
            return Task::none();
        }
        RequestMsg::ReopenClosedTabAt(index) => {
            if !state.tabs.reopen_closed_at(index) {
                state.status_message = Some("No closed tab to reopen".to_owned());
            }
            return Task::none();
        }
        RequestMsg::Send => return send(state),
        RequestMsg::HeaderAdded => {
            tab.headers
                .push(crate::domain::request::KeyValue::new_empty());
            tab.modified = true;
        }
        // A row removed since the message was made (a double click on ×)
        // is gone: its messages change nothing.
        RequestMsg::HeaderRemoved(id) => {
            if let Some(i) = tab.headers.iter().position(|h| h.id == id) {
                tab.headers.remove(i);
                tab.modified = true;
            }
        }
        RequestMsg::HeaderToggled(id) => {
            if let Some(header) = row_mut(&mut tab.headers, &id) {
                header.enabled = !header.enabled;
                tab.modified = true;
            }
        }
        RequestMsg::HeaderKeyChanged(id, v) => {
            if let Some(header) = row_mut(&mut tab.headers, &id) {
                header.key = v;
                tab.modified = true;
            }
        }
        RequestMsg::HeaderValueChanged(id, v) => {
            if let Some(header) = row_mut(&mut tab.headers, &id) {
                header.value = v;
                tab.modified = true;
            }
        }
        RequestMsg::ParamAppended(field, text) => {
            let _ = handle(state, RequestMsg::ParamAdded);
            let row = state
                .tabs
                .active_tab()
                .params
                .last()
                .map_or_else(Default::default, |p| p.id.clone());
            let focus = focus_cell(&row, field);
            let edited = type_into_added_row(
                state,
                match field {
                    crate::message::KvField::Key => RequestMsg::ParamKeyChanged(row, text),
                    crate::message::KvField::Value => RequestMsg::ParamValueChanged(row, text),
                },
            );
            return Task::batch([edited, focus]);
        }
        RequestMsg::HeaderAppended(field, text) => {
            let _ = handle(state, RequestMsg::HeaderAdded);
            let row = state
                .tabs
                .active_tab()
                .headers
                .last()
                .map_or_else(Default::default, |h| h.id.clone());
            let focus = focus_cell(&row, field);
            let edited = type_into_added_row(
                state,
                match field {
                    crate::message::KvField::Key => RequestMsg::HeaderKeyChanged(row, text),
                    crate::message::KvField::Value => RequestMsg::HeaderValueChanged(row, text),
                },
            );
            return Task::batch([edited, focus]);
        }
        RequestMsg::ParamAdded => {
            tab.params
                .push(crate::domain::request::KeyValue::new_empty());
            tab.modified = true;
        }
        RequestMsg::ParamRemoved(id) => {
            if let Some(i) = tab.params.iter().position(|p| p.id == id) {
                tab.params.remove(i);
                sync_url_to_params(tab);
            }
        }
        RequestMsg::ParamToggled(id) => {
            if let Some(param) = row_mut(&mut tab.params, &id) {
                param.enabled = !param.enabled;
                sync_url_to_params(tab);
            }
        }
        RequestMsg::ParamKeyChanged(id, v) => {
            if let Some(param) = row_mut(&mut tab.params, &id) {
                param.key = v;
                sync_url_to_params(tab);
            }
        }
        RequestMsg::ParamValueChanged(id, v) => {
            if let Some(param) = row_mut(&mut tab.params, &id) {
                param.value = v;
                sync_url_to_params(tab);
            }
        }
        RequestMsg::HeadersBulkToggle => {
            toggle_bulk_editor(&mut tab.headers_bulk, &tab.headers, false);
        }
        RequestMsg::HeadersBulkEdited(action) => {
            if let Some(content) = &mut tab.headers_bulk {
                let edits = action.is_edit();
                content.perform(action);
                if edits {
                    tab.headers = parse_bulk_kv(&content.text(), false);
                    tab.modified = true;
                }
            }
        }
        RequestMsg::ParamsBulkToggle => {
            toggle_bulk_editor(&mut tab.params_bulk, &tab.params, true);
        }
        RequestMsg::ParamsBulkEdited(action) => {
            if let Some(content) = &mut tab.params_bulk {
                let edits = action.is_edit();
                content.perform(action);
                if edits {
                    tab.params = parse_bulk_kv(&content.text(), true);
                    let url = sync_url_from_params(&tab.url, &tab.params);
                    tab.set_url(url);
                    tab.modified = true;
                }
            }
        }
        RequestMsg::BearerTokenChanged(v) => {
            tab.bearer_token = v;
            tab.modified = true;
        }
        RequestMsg::BasicUserChanged(v) => {
            tab.basic_user = v;
            tab.modified = true;
        }
        RequestMsg::BasicPassChanged(v) => {
            tab.basic_pass = v;
            tab.modified = true;
        }
        RequestMsg::ApiKeyNameChanged(v) => {
            tab.api_key_name = v;
            tab.modified = true;
        }
        RequestMsg::ApiKeyValueChanged(v) => {
            tab.api_key_value = v;
            tab.modified = true;
        }
        RequestMsg::AuthTypeChanged(v) => {
            if let Ok(a) = v.parse()
                && tab.auth_type != a
            {
                tab.auth_type = a;
                tab.modified = true;
            }
        }
        RequestMsg::CookieStringChanged(v) => {
            tab.cookie_string = v;
            tab.modified = true;
        }
        RequestMsg::JwtSecretChanged(v) => {
            tab.jwt_secret = v;
            tab.modified = true;
        }
        RequestMsg::JwtSubjectChanged(v) => {
            tab.jwt_subject = v;
            tab.modified = true;
        }
        RequestMsg::JwtAlgoChanged(v) => {
            if tab.jwt_algo != v {
                tab.jwt_algo = v;
                tab.modified = true;
            }
        }
        RequestMsg::OAuthTokenUrlChanged(v) => {
            tab.oauth_token_url = v;
            tab.modified = true;
        }
        RequestMsg::OAuthAuthUrlChanged(v) => {
            tab.oauth_auth_url = v;
            tab.modified = true;
        }
        RequestMsg::OAuthClientIdChanged(v) => {
            tab.oauth_client_id = v;
            tab.modified = true;
        }
        RequestMsg::OAuthClientSecretChanged(v) => {
            tab.oauth_client_secret = v;
            tab.modified = true;
        }
        RequestMsg::OAuthScopesChanged(v) => {
            tab.oauth_scopes = v;
            tab.modified = true;
        }
        RequestMsg::OAuthAccessTokenChanged(v) => {
            tab.oauth_access_token = v;
            tab.modified = true;
        }
        RequestMsg::AuthFieldChanged(field, v) => {
            tab.set_auth_field(field, v);
            tab.modified = true;
        }
        RequestMsg::OAuthGetToken => {
            // Plain (unwrapped) OAuthGetToken is handled before the tab
            // borrow in `apply` (see `oauth_get_token`); reaching here means
            // it arrived ForTab-wrapped, which the UI never sends.
            let _ = tab;
        }
        RequestMsg::OAuthTokenReceived(result) => {
            tab.oauth_in_flight = false;
            tab.oauth_device_prompt = None;
            match result {
                Ok(token) => {
                    tab.oauth_access_token = token.access_token;
                    // Keep the refresh token for auto-renew at send time; a
                    // flow that returns none leaves any stored one in place.
                    if let Some(refresh_token) = token.refresh_token {
                        tab.oauth_refresh_token = refresh_token;
                    }
                    // `None` when the provider stated no lifetime, which also
                    // clears a stale expiry from the token this one replaces.
                    let now_epoch_seconds = nyawit_core::time::now_epoch_seconds();
                    tab.oauth_expires_at = nyawit_core::oauth::expires_at_epoch_seconds(
                        token.expires_in,
                        now_epoch_seconds,
                    );
                    tab.modified = true;
                    // The refresh token + expiry also go to the local
                    // token store, so they survive save/reload without
                    // entering the project files.
                    persist_oauth_token(
                        &crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir),
                        tab,
                    );
                    state.status_message =
                        Some("OAuth2 access token received and saved to this request.".to_owned());
                }
                Err(err) => {
                    // A dead refresh token (`invalid_grant`) will never
                    // work again: clear it locally instead of retrying
                    // it on every send.
                    if err.contains("invalid_grant") {
                        tab.oauth_access_token.clear();
                        tab.oauth_refresh_token.clear();
                        tab.oauth_expires_at = None;
                        tab.modified = true;
                        forget_oauth_token(
                            &crate::app::boot::bruno_state_root(
                                &state.data_dir,
                                &state.workspace_dir,
                            ),
                            tab,
                        );
                        state.status_message = Some(format!(
                            "OAuth2 token request failed ({err}); the stored token was cleared, sign in again"
                        ));
                    } else {
                        state.status_message = Some(format!("OAuth2 token request failed: {err}"));
                    }
                }
            }
        }
        RequestMsg::OAuthRevoke => {
            // Handled before the tab borrow in `apply` (see
            // `oauth_revoke`); reaching here means it arrived
            // ForTab-wrapped, which the UI never sends.
            let _ = tab;
        }
        RequestMsg::OAuthRevoked(result) => {
            tab.oauth_in_flight = false;
            match result {
                Ok(()) => {
                    tab.oauth_access_token.clear();
                    tab.oauth_refresh_token.clear();
                    tab.oauth_expires_at = None;
                    tab.modified = true;
                    state.status_message =
                        Some("OAuth2 tokens revoked and cleared from this request.".to_owned());
                }
                Err(err) => {
                    state.status_message = Some(format!("OAuth2 revoke failed: {err}"));
                }
            }
        }
        RequestMsg::OAuthDeviceCodeReceived(_)
        | RequestMsg::OAuthCancelFlow
        | RequestMsg::OAuthRefreshToken
        | RequestMsg::OAuthLoadSavedToken => {
            // Handled before the tab borrow in `apply`; reaching here
            // means one arrived in a shape the UI never sends.
            let _ = tab;
        }
        RequestMsg::FormFieldTypeToggled(id) => {
            use crate::domain::request::FormFieldType;
            if let Some(field) = tab.form_fields.iter_mut().find(|f| f.id == id) {
                field.field_type = if field.field_type == FormFieldType::Text {
                    FormFieldType::File
                } else {
                    FormFieldType::Text
                };
                tab.modified = true;
            }
        }
        RequestMsg::FormFieldPickFile(field_id) => {
            // The dialog is async: rows and tabs may change before the user
            // picks, so the result is addressed by ids, not by position.
            if !tab.form_fields.iter().any(|f| f.id == field_id) {
                return Task::none();
            }
            let tab_id = tab.id.clone();
            return Task::perform(
                async move {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title(crate::i18n::tr("Select file"))
                        .pick_file()
                        .await?;
                    Some(read_upload(file.path()).await)
                },
                move |picked| match picked {
                    Some(file) => Message::Request(RequestMsg::FormFieldFilePicked {
                        tab_id,
                        field_id,
                        pasted_path: None,
                        file,
                    }),
                    None => Message::App(AppMsg::Noop),
                },
            );
        }
        RequestMsg::FormFieldFilePicked {
            tab_id,
            field_id,
            pasted_path,
            file,
        } => {
            attach_upload(state, &tab_id, &field_id, pasted_path, file);
        }
        RequestMsg::BodyFileTusToggled => {
            tab.body_file_tus = !tab.body_file_tus;
            tab.modified = true;
        }
        RequestMsg::WsMessageChanged(v) => tab.ws.draft = v,
        RequestMsg::WsSubprotocolsChanged(v) => tab.ws.subprotocols_input = v,
        RequestMsg::WsBinaryToggled => tab.ws.binary_draft = !tab.ws.binary_draft,
        RequestMsg::WsConnect => {
            let collection_id = tab.saved_as.as_ref().map(|(id, _)| id.clone());
            let env = state.scoped_env_for(collection_id.as_deref());
            let resolved = {
                let tab = state.tabs.active_tab_mut();
                resolve_stream_url_and_headers(tab, env.as_ref())
            };
            match resolved {
                Ok((url, mut headers)) => {
                    let proxy = state.tabs.active_tab().network.proxy.clone();
                    let network = capture_stream_network(
                        &state.tls_options,
                        &state.cookie_jar,
                        proxy,
                        &url,
                        &mut headers,
                    );
                    let tab = state.tabs.active_tab_mut();
                    tab.ws.url = url;
                    tab.ws.headers = headers;
                    tab.ws.network = network;
                    tab.ws.protocol = None;
                    tab.ws.connecting = true;
                    tab.ws.connected = false;
                    tab.ws.notice = None;
                    tab.ws.reconnect_count = 0;
                    tab.ws.messages.clear();
                }
                Err(err) => {
                    let tab = state.tabs.active_tab_mut();
                    tab.ws.connecting = false;
                    tab.ws.connected = false;
                    tab.ws.notice = Some(err);
                }
            }
        }
        RequestMsg::WsDisconnect => {
            // A proper close frame (1000 + reason) before the socket
            // goes, so the server sees a clean goodbye, not a drop.
            if let Some(tx) = tab.ws.outgoing_tx.take() {
                let _ = tx.try_send(nyawit_http::websocket::WsOutgoing::Close {
                    code: 1000,
                    reason: "client disconnect".to_owned(),
                });
            }
            tab.ws.connected = false;
            tab.ws.connecting = false;
            tab.ws.notice = None;
            tab.ws.protocol = None;
        }
        RequestMsg::WsClear => {
            tab.ws.messages.clear();
        }
        RequestMsg::WsTabSelected(ws_tab) => {
            tab.ws.active_tab = ws_tab;
        }
        RequestMsg::CopyText(text) => {
            state.status_message = Some("Copied!".to_owned());
            return iced::clipboard::write(text);
        }
        RequestMsg::WsSend => {
            if let Some(tx) = tab.ws.outgoing_tx.clone() {
                let tab_id = tab.id.clone();
                let frame = if tab.ws.binary_draft {
                    match parse_hex_draft(&tab.ws.draft) {
                        Ok(data) => {
                            let mut message = crate::state::tabs::WsMessage::binary(&data);
                            message.frame = crate::state::tabs::WsFrame::Sent;
                            message.pending = true;
                            tab.ws.messages.push(message);
                            nyawit_http::websocket::WsOutgoing::Binary(data)
                        }
                        Err(err) => {
                            tab.ws.notice = Some(err);
                            return Task::none();
                        }
                    }
                } else {
                    let msg = std::mem::take(&mut tab.ws.draft);
                    let mut message = crate::state::tabs::WsMessage::text(
                        &msg,
                        crate::state::tabs::WsFrame::Sent,
                    );
                    // Pending until the socket queue accepts it; the
                    // SendSettled event clears or fails it. Claiming
                    // "sent" before that was the old dishonesty.
                    message.pending = true;
                    tab.ws.messages.push(message);
                    nyawit_http::websocket::WsOutgoing::Text(msg)
                };
                if tab.ws.binary_draft {
                    tab.ws.draft.clear();
                }
                return Task::perform(async move { tx.send(frame).await.is_ok() }, move |ok| {
                    Message::WebSocket(crate::message::WsMsg::SendSettled { tab_id, ok })
                });
            }
        }
        RequestMsg::ImportCurl(cmd) => return import_command(state, cmd, curl::parse),
        RequestMsg::ImportHttpie(cmd) => return import_command(state, cmd, httpie::parse),
        RequestMsg::ImportCommandParsed {
            tab_id,
            parsed,
            cmd_len,
        } => {
            state.importing = false;
            let Some(target) = state.tabs.get_mut(&tab_id) else {
                state.status_message =
                    Some("The tab was closed before the command finished importing.".to_owned());
                return Task::none();
            };
            let (status, reads) = import_into(target, parsed, cmd_len);
            state.status_message = Some(status);
            return reads;
        }
        RequestMsg::ImportCommandFailed(reason) => {
            state.importing = false;
            state.status_message = Some(format!("Couldn't import the command: {reason}."));
        }
        RequestMsg::OversizedUrlRejected(len) => {
            state.status_message = Some(format!(
                "Dropped {} of text: not a curl/HTTPie command, and too large for the URL bar. Use Import for huge commands.",
                human_size(len),
            ));
        }
        RequestMsg::OpenImportDialog => {
            state.import_dialog_open = true;
        }
        RequestMsg::CloseImportDialog => {
            state.import_dialog_open = false;
            state.url_import.stop();
        }
        RequestMsg::ImportFromClipboard => {
            let tab_id = tab.id.clone();
            state.import_dialog_open = false;
            state.importing = true;
            state.status_message = Some(crate::i18n::tr("Reading clipboard…").to_owned());
            return iced::clipboard::read().map(move |text| {
                Message::Request(RequestMsg::ImportClipboardText {
                    tab_id: tab_id.clone(),
                    text,
                })
            });
        }
        RequestMsg::ImportClipboardText { tab_id, text } => {
            let Some(text) = text else {
                state.importing = false;
                state.status_message = Some(crate::i18n::tr("Clipboard is empty.").to_owned());
                return Task::none();
            };
            return import_pasted_text(state, tab_id, text);
        }
        RequestMsg::ImportFromFile => {
            let tab_id = tab.id.clone();
            state.import_dialog_open = false;
            state.importing = true;
            state.status_message =
                Some(crate::i18n::tr("Choose a file holding the command…").to_owned());
            return Task::perform(
                async move {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Import curl / HTTPie command")
                        .pick_file()
                        .await;
                    let file = file?;
                    let name = file.file_name();
                    let bytes = crate::services::files::read_capped(file.path(), IMPORT_FILE_LIMIT)
                        .await
                        .map_err(|e| e.describe(&name, IMPORT_FILE_LIMIT));
                    Some((name, bytes))
                },
                move |file| Message::Request(RequestMsg::ImportFileReady { tab_id, file }),
            );
        }
        RequestMsg::ImportFileReady { tab_id, file } => {
            let Some((name, bytes)) = file else {
                state.importing = false;
                state.status_message = None;
                return Task::none();
            };
            let bytes = match bytes {
                Ok(bytes) => bytes,
                Err(e) => {
                    state.importing = false;
                    state.status_message = Some(e);
                    return Task::none();
                }
            };
            match String::from_utf8(bytes) {
                Ok(mut text) => {
                    // A byte order mark, as Windows editors write, would hide
                    // the program name.
                    if text.starts_with('\u{feff}') {
                        text.drain(..'\u{feff}'.len_utf8());
                    }
                    return import_pasted_text(state, tab_id, text);
                }
                Err(_) => {
                    state.importing = false;
                    state.status_message =
                        Some(format!("{name} is not valid text — nothing imported."));
                    return Task::none();
                }
            }
        }
        RequestMsg::SaveRequest => return super::save_dialog::save(state),
        RequestMsg::FormatBody => {
            let text = tab.body_editor.content();
            return format_body(tab, text, FormatTarget::RequestBody);
        }
        RequestMsg::ToggleBodyIndentStyle => {
            tab.body_indent_tabs = !tab.body_indent_tabs;
            tab.body_editor.set_indent_tabs(tab.body_indent_tabs);
        }
        RequestMsg::ExportCurl => {
            let title = if state.tabs.active_tab().is_example() {
                "Generate Code - Example"
            } else {
                "Generate Code"
            };
            open_codegen(
                state,
                crate::app::CodegenSource::ActiveTab,
                title.to_owned(),
            );
        }
        RequestMsg::CodegenLanguageChanged(language) => {
            if let Some((ext_id, _)) = state
                .active_codegen_choices()
                .into_iter()
                .find(|(_, label)| label == &language)
            {
                if let Some(dialog) = &mut state.codegen_dialog {
                    dialog.extension_id = Some(ext_id);
                }
                regenerate_codegen(state);
            } else if let Some(target) = nyawit_formats::codegen::CodeTarget::first_of(&language) {
                state.chrome.codegen_target = Some(target);
                if let Some(dialog) = &mut state.codegen_dialog {
                    dialog.target = target;
                    dialog.extension_id = None;
                }
                regenerate_codegen(state);
            }
        }
        RequestMsg::CodegenTargetChanged(target) => {
            state.chrome.codegen_target = Some(target);
            if let Some(dialog) = &mut state.codegen_dialog {
                dialog.target = target;
                dialog.extension_id = None;
            }
            regenerate_codegen(state);
        }
        RequestMsg::CurlKeepVariablesToggled => {
            state.chrome.curl_keep_variables = !state.chrome.curl_keep_variables;
            regenerate_codegen(state);
        }
        RequestMsg::CloseCurlModal => {
            state.codegen_dialog = None;
        }
        RequestMsg::CopyCurlToClipboard => {
            let cmd = state
                .codegen_dialog
                .as_ref()
                .map_or_else(String::new, |dialog| dialog.command.clone());
            state.status_message = Some(crate::i18n::tr("Code copied!").to_owned());
            return iced::clipboard::write::<Message>(cmd);
        }
        RequestMsg::BodyTypeChanged(b) => {
            state.chrome.open_menu = None;
            if tab.body_type != b {
                // urlencoded cannot carry files. The fields stay
                // (switching back to form-data restores them) and the
                // row shows as File, but the user is told now, not
                // left to wonder where the upload went.
                let file_fields_dropped = b == BodyType::UrlEncoded
                    && tab.form_fields.iter().any(|f| {
                        f.enabled && f.field_type == crate::domain::request::FormFieldType::File
                    });
                tab.body_type = b;
                // The editor's syntax is fixed at construction; re-language it
                // so switching to JSON highlights an existing buffer.
                tab.body_editor.set_syntax(body_syntax(tab.body_type));
                tab.modified = true;
                if file_fields_dropped {
                    state.status_message = Some(
                        "File fields are not sent with x-www-form-urlencoded; switch back to form-data to upload them"
                            .to_owned(),
                    );
                }
            }
        }
        RequestMsg::FormFieldAdded => {
            use crate::domain::request::{FormField, FormFieldType};
            tab.form_fields.push(FormField {
                id: uuid::Uuid::new_v4().to_string(),
                key: String::new(),
                value: String::new(),
                field_type: FormFieldType::Text,
                enabled: true,
                file_name: None,
                file_data: None,
                file_path: None,
                file_size: None,
                mime_type: None,
            });
            tab.modified = true;
        }
        RequestMsg::FormFieldEnabledToggled(id) => {
            if let Some(f) = tab.form_fields.iter_mut().find(|f| f.id == id) {
                f.enabled = !f.enabled;
                tab.modified = true;
            }
        }
        RequestMsg::FormFieldRemoved(id) => {
            if let Some(i) = tab.form_fields.iter().position(|f| f.id == id) {
                tab.drop_form_expand(&id);
                tab.form_fields.remove(i);
                tab.modified = true;
            }
        }
        RequestMsg::FormFieldKeyChanged(id, v) => {
            if let Some(f) = tab.form_fields.iter_mut().find(|f| f.id == id) {
                f.key = v;
                tab.modified = true;
            }
        }
        RequestMsg::FormFieldValueChanged(id, v) => {
            if let Some(f) = tab.form_fields.iter_mut().find(|f| f.id == id) {
                f.value = v;
                tab.modified = true;
            }
        }
        RequestMsg::FormValueExpandToggled(id) => {
            tab.toggle_form_expand(&id);
        }
        RequestMsg::FormValuePagePrev(id) => {
            tab.turn_form_page(&id, false);
        }
        RequestMsg::FormValuePageNext(id) => {
            tab.turn_form_page(&id, true);
        }
        RequestMsg::FormValueEdited(id, message) => {
            let (task, _changed) = tab.update_form_viewer(&id, &message);
            return for_tab(&tab.id, task, move |m| {
                RequestMsg::FormValueEdited(id.clone(), m)
            });
        }
        RequestMsg::FormValueCopy(id) => {
            let body = tab
                .form_fields
                .iter()
                .find(|f| f.id == id)
                .map_or_else(Default::default, |f| f.value.clone());
            state.status_message = Some(crate::i18n::tr("Copied!").to_owned());
            return iced::clipboard::write::<Message>(body);
        }
        RequestMsg::ApiKeyLocationChanged(v) => {
            if let Ok(loc) = v.parse()
                && tab.api_key_location != loc
            {
                tab.api_key_location = loc;
                tab.modified = true;
            }
        }
        RequestMsg::Abort => {
            if let Some(cancel) = &tab.transfer_cancel {
                cancel.cancel();
            }
            tab.jobs.cancel(JobKind::Request);
            tab.is_loading = false;
            tab.transfer = None;
        }
        RequestMsg::CommentToggle => return toggle_comments(tab),
        RequestMsg::ToggleBasicPassVisibility => {
            tab.show_basic_pass = !tab.show_basic_pass;
        }
    }
    Task::none()
}

/// Ctrl+/ comments the lines of the code editor being typed in, and only
/// that one: with the focus anywhere else, the URL bar included, it does
/// nothing.
fn toggle_comments(tab: &mut RequestTabState) -> Task<Message> {
    use crate::message::RequestTab;
    fn toggle(
        editor: &mut crate::ui::widgets::nyawit_editor::NyawitEditor,
    ) -> Task<crate::ui::widgets::nyawit_editor::Msg> {
        use crate::ui::widgets::nyawit_editor::Msg;
        let toggled = toggle_js_comments(&editor.content());
        let _ = editor.update(&Msg::Action(nyawit_editor::Action::SelectAll));
        editor.update(&Msg::Paste(toggled))
    }
    match tab.active_request_tab {
        RequestTab::Body if tab.body_editor.has_keyboard_focus() => {
            tab.modified = true;
            let toggled = toggle_js_comments(&tab.body_editor.content());
            tab.replace_body_text(toggled)
                .map(|m| Message::Request(RequestMsg::BodyEdited(m)))
        }
        RequestTab::Scripts if tab.test_editor.has_keyboard_focus() => {
            tab.modified = true;
            toggle(&mut tab.test_editor).map(|m| Message::Request(RequestMsg::TestScriptEdited(m)))
        }
        RequestTab::Scripts if tab.pre_request_editor.has_keyboard_focus() => {
            tab.modified = true;
            toggle(&mut tab.pre_request_editor)
                .map(|m| Message::Request(RequestMsg::PreRequestScriptEdited(m)))
        }
        _ => Task::none(),
    }
}

/// What an incoming message means for the undo history.
enum EditClass {
    /// Changes nothing a step restores (navigation, undo/redo itself, a
    /// pick of what is already picked, a row already gone, …).
    Skip,
    /// Ends a run of typing without recording: a send, a sub-tab switch, or
    /// a paste about to land as a step of its own.
    Break,
    /// A text edit; consecutive edits of the same kind collapse into one entry.
    Coalesce(EditKind, Keeps),
    /// A structural edit (add/remove/toggle/pick) or a paste; always its own entry.
    Discrete(Keeps),
    /// Body text changed in an editor with its own history. Recorded only
    /// while a step would restore body text: undoing an import then reverts
    /// the import alone.
    BodyText,
}

/// Whether a URL-bar editor action mutates the text (for the `UrlChanged`
/// follow-up). Navigation, selection and focus never count — cursor moves
/// must not mark the tab modified.
fn url_action_edits_content(action: &iced::widget::text_editor::Action) -> bool {
    use iced::widget::text_editor::{Action as UrlAction, Edit as UrlEdit};
    matches!(
        action,
        UrlAction::Edit(
            UrlEdit::Insert(_)
                | UrlEdit::Paste(_)
                | UrlEdit::Indent
                | UrlEdit::Unindent
                | UrlEdit::Backspace
                | UrlEdit::Delete
        )
    )
}

/// Record an undo checkpoint of the request fields *before* a mutating message is
/// applied, coalescing runs of keystrokes in one field into a single entry.
/// Returns whether the message is a paste, which typing after it must not join.
fn record_undo(tab: &mut RequestTabState, msg: &RequestMsg) -> bool {
    use iced::widget::text_editor::{Action, Edit};
    match edit_class(tab, msg) {
        EditClass::Skip => {}
        EditClass::Break => tab.last_edit = None,
        EditClass::Coalesce(kind, keeps) => {
            if tab.last_edit.as_ref() != Some(&kind) {
                tab.checkpoint(keeps);
                tab.last_edit = Some(kind);
            }
        }
        EditClass::Discrete(keeps) => {
            tab.checkpoint(keeps);
            tab.last_edit = None;
        }
        EditClass::BodyText => {
            if tab.last_edit != Some(EditKind::Body) {
                if tab.history_restores_body() {
                    tab.checkpoint(Keeps::Body);
                }
                tab.last_edit = Some(EditKind::Body);
            }
        }
    }
    matches!(
        msg,
        RequestMsg::Pasted(_) | RequestMsg::UrlEdited(Action::Edit(Edit::Paste(_)))
    )
}

/// Lands what was typed into a table's placeholder row in the row that made:
/// the step that added the row also takes that typing and what follows it.
fn type_into_added_row(state: &mut AppState, edit: RequestMsg) -> Task<Message> {
    let tab = state.tabs.active_tab_mut();
    if let EditClass::Coalesce(kind, _) = edit_class(tab, &edit) {
        tab.last_edit = Some(kind);
    }
    handle(state, edit)
}

fn edit_class(tab: &RequestTabState, msg: &RequestMsg) -> EditClass {
    use crate::domain::request::{ApiKeyLocation, AuthType, KeyValue};
    use EditClass::{Break, Coalesce, Discrete, Skip};
    use EditKind as K;
    use RequestMsg as M;
    use iced::widget::text_editor::{Action, Edit};
    fn row<'a>(rows: &'a [KeyValue], id: &str) -> Option<&'a KeyValue> {
        rows.iter().find(|r| r.id == id)
    }
    let typed = |now: &str, new: &str, kind: EditKind, keeps: Keeps| {
        if now == new {
            Skip
        } else {
            Coalesce(kind, keeps)
        }
    };
    let field = |now: &str, new: &str, kind: EditKind| typed(now, new, kind, Keeps::Fields);
    let picked = |changes: bool, keeps: Keeps| if changes { Discrete(keeps) } else { Skip };
    let bulk = |open: bool, action: &Action, kind: EditKind| match action {
        _ if !open => Skip,
        Action::Edit(Edit::Paste(_)) => Discrete(Keeps::Fields),
        action if action.is_edit() => Coalesce(kind, Keeps::Fields),
        _ => Skip,
    };
    let form = |id: &str| tab.form_fields.iter().find(|f| f.id == id);
    match msg {
        M::UrlChanged(v) => field(&tab.url, v, K::Url),
        // The edit lands through `UrlChanged`; an imported command
        // checkpoints itself.
        M::UrlEdited(Action::Edit(Edit::Paste(_))) | M::Pasted(_) | M::Send | M::TabSelected(_) => {
            Break
        }
        M::MethodChanged(m) => picked(tab.method != *m, Keeps::Fields),
        M::CustomMethodChanged(v) => field(&tab.custom_method_input, v, K::CustomMethod),
        M::BinaryClear => picked(!tab.binary_body.is_empty(), Keeps::Form),
        M::BinaryMimeChanged(v) => typed(
            tab.binary_body.mime_type.as_deref().unwrap_or(""),
            v.trim(),
            K::BinaryMime,
            Keeps::Form,
        ),
        // Coalesced by the field's own text: compare what the input shows,
        // not the parsed value an in-progress entry has not produced yet.
        M::TimeoutEdited(v) => field(&tab.timeout_input, v, K::Timeout),
        M::HeaderAdded | M::ParamAdded | M::AssertionAdded | M::TagAdded => Discrete(Keeps::Fields),
        M::TagRemoved(index) => picked(*index < tab.tags.len(), Keeps::Fields),
        M::DescriptionChanged(v) => field(&tab.description, v, K::Description),
        M::TagInputChanged(v) => field(&tab.tag_input, v, K::TagInput),
        M::FollowRedirectsToggled | M::EncodeUrlToggled | M::VerifyTlsCycled => {
            Discrete(Keeps::Fields)
        }
        M::MaxRedirectsEdited(v) => field(&tab.max_redirects_input, v, K::Timeout),
        M::ProxyEdited(v) => field(&tab.proxy_input, v, K::Description),
        M::DocsEdited(_) | M::DocsEditToggled => Break,
        M::AssertionRemoved(index) | M::AssertionToggled(index) => {
            picked(*index < tab.assertions.len(), Keeps::Fields)
        }
        M::AssertionExpressionChanged(index, v) => tab.assertions.get(*index).map_or(Skip, |a| {
            field(&a.expression, v, K::AssertionExpression(*index))
        }),
        M::AssertionOperatorChanged(index, v) => picked(
            tab.assertions.get(*index).is_some_and(|a| a.operator != *v),
            Keeps::Fields,
        ),
        M::AssertionValueChanged(index, v) => tab
            .assertions
            .get(*index)
            .map_or(Skip, |a| field(&a.value, v, K::AssertionValue(*index))),
        M::HeaderRemoved(id) | M::HeaderToggled(id) => {
            picked(row(&tab.headers, id).is_some(), Keeps::Fields)
        }
        M::ParamRemoved(id) | M::ParamToggled(id) => {
            picked(row(&tab.params, id).is_some(), Keeps::Fields)
        }
        M::HeaderKeyChanged(id, v) => {
            row(&tab.headers, id).map_or(Skip, |r| field(&r.key, v, K::HeaderKey(id.clone())))
        }
        M::HeaderValueChanged(id, v) => {
            row(&tab.headers, id).map_or(Skip, |r| field(&r.value, v, K::HeaderValue(id.clone())))
        }
        M::ParamKeyChanged(id, v) => {
            row(&tab.params, id).map_or(Skip, |r| field(&r.key, v, K::ParamKey(id.clone())))
        }
        M::ParamValueChanged(id, v) => {
            row(&tab.params, id).map_or(Skip, |r| field(&r.value, v, K::ParamValue(id.clone())))
        }
        M::HeadersBulkEdited(action) => bulk(tab.headers_bulk.is_some(), action, K::HeadersBulk),
        M::ParamsBulkEdited(action) => bulk(tab.params_bulk.is_some(), action, K::ParamsBulk),
        M::BearerTokenChanged(v) => field(&tab.bearer_token, v, K::Bearer),
        M::BasicUserChanged(v) => field(&tab.basic_user, v, K::BasicUser),
        M::BasicPassChanged(v) => field(&tab.basic_pass, v, K::BasicPass),
        M::ApiKeyNameChanged(v) => field(&tab.api_key_name, v, K::ApiKeyName),
        M::ApiKeyValueChanged(v) => field(&tab.api_key_value, v, K::ApiKeyValue),
        M::CookieStringChanged(v) => field(&tab.cookie_string, v, K::Cookie),
        M::JwtSecretChanged(v) => field(&tab.jwt_secret, v, K::JwtSecret),
        M::OAuthTokenUrlChanged(v) => field(&tab.oauth_token_url, v, K::OAuthTokenUrl),
        M::OAuthAuthUrlChanged(v) => field(&tab.oauth_auth_url, v, K::OAuthAuthUrl),
        M::OAuthClientIdChanged(v) => field(&tab.oauth_client_id, v, K::OAuthClientId),
        M::OAuthClientSecretChanged(v) => field(&tab.oauth_client_secret, v, K::OAuthClientSecret),
        M::OAuthScopesChanged(v) => field(&tab.oauth_scopes, v, K::OAuthScopes),
        M::OAuthAccessTokenChanged(v) => field(&tab.oauth_access_token, v, K::OAuthAccessToken),
        M::AuthFieldChanged(f, v) => field(tab.auth_field(*f), v, K::AuthField(*f)),
        M::OAuthTokenReceived(Ok(token)) => {
            picked(tab.oauth_access_token != token.access_token, Keeps::Fields)
        }
        M::JwtSubjectChanged(v) => field(&tab.jwt_subject, v, K::JwtSubject),
        M::JwtAlgoChanged(v) => picked(tab.jwt_algo != *v, Keeps::Fields),
        M::AuthTypeChanged(v) => picked(
            v.parse::<AuthType>().is_ok_and(|a| a != tab.auth_type),
            Keeps::Fields,
        ),
        M::ApiKeyLocationChanged(v) => picked(
            v.parse::<ApiKeyLocation>()
                .is_ok_and(|l| l != tab.api_key_location),
            Keeps::Fields,
        ),
        M::BodyTypeChanged(b) => picked(tab.body_type != *b, Keeps::Fields),
        M::BodyEdited(m) | M::GraphQLVariablesEdited(m) if m.edits_content() => EditClass::BodyText,
        M::FormatBody => EditClass::BodyText,
        M::CommentToggle
            if tab.active_request_tab == crate::message::RequestTab::Body
                && tab.body_editor.has_keyboard_focus() =>
        {
            EditClass::BodyText
        }
        M::FormFieldAdded => Discrete(Keeps::Form),
        M::FormFieldRemoved(id) | M::FormFieldTypeToggled(id) | M::FormFieldEnabledToggled(id) => {
            picked(form(id).is_some(), Keeps::Form)
        }
        M::FormFieldKeyChanged(id, v) => form(id).map_or(Skip, |f| {
            typed(&f.key, v, K::FormKey(id.clone()), Keeps::Form)
        }),
        M::FormFieldValueChanged(id, v) => form(id).map_or(Skip, |f| {
            typed(&f.value, v, K::FormValue(id.clone()), Keeps::Form)
        }),
        M::FormValueEdited(id, crate::ui::widgets::nyawit_editor::Msg::Paste(_)) => {
            picked(form(id).is_some(), Keeps::Form)
        }
        M::FormValueEdited(id, m) if m.edits_content() => {
            form(id).map_or(Skip, |_| Coalesce(K::FormValue(id.clone()), Keeps::Form))
        }
        // Imports and picked files checkpoint the tab they land in
        // (`import_into`, `attach_upload`): it may not be the active one.
        _ => Skip,
    }
}

/// Toggle `// ` comments on every non-empty line. If ALL non-empty lines already
/// start with `//` they are removed; otherwise `// ` is prepended to each.
fn toggle_js_comments(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let all_commented = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l.trim_start().starts_with("//"));
    lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                l.to_string()
            } else if all_commented {
                let trimmed = l.trim_start();
                let without = trimmed
                    .strip_prefix("// ")
                    .or_else(|| trimmed.strip_prefix("//"))
                    .unwrap_or(trimmed);
                let leading = &l[..l.len() - trimmed.len()];
                format!("{leading}{without}")
            } else {
                format!("// {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse a bulk-edit text block into key/value rows. One entry per line,
/// `Key: Value` (params also accept `key=value`, and spell line breaks
/// `%0A`/`%0D`); a leading `#` disables the row.
pub(super) fn parse_bulk_kv(text: &str, params: bool) -> Vec<crate::domain::request::KeyValue> {
    let unescape = |s: &str| {
        if params {
            unescape_line_breaks(s)
        } else {
            s.to_owned()
        }
    };
    text.lines()
        .filter_map(|raw| {
            let line = raw.trim();
            if line.is_empty() {
                return None;
            }
            let (enabled, line) = match line.strip_prefix('#') {
                Some(rest) => (false, rest.trim()),
                None => (true, line),
            };
            let sep = if params {
                line.find([':', '='])
            } else {
                line.find(':')
            };
            let (key, value) = match sep {
                Some(i) => (line[..i].trim(), line[i + 1..].trim()),
                None => (line, ""),
            };
            if key.is_empty() {
                return None;
            }
            Some(crate::domain::request::KeyValue {
                id: uuid::Uuid::new_v4().to_string(),
                key: unescape(key),
                value: unescape(value),
                enabled,
            })
        })
        .collect()
}

pub(super) fn serialize_bulk_kv(
    items: &[crate::domain::request::KeyValue],
    params: bool,
) -> String {
    let escape = |s: &str| {
        if params {
            escape_line_breaks(s)
        } else {
            s.to_owned()
        }
    };
    items
        .iter()
        .filter(|kv| !kv.key.is_empty() || !kv.value.is_empty())
        .map(|kv| {
            let prefix = if kv.enabled { "" } else { "# " };
            format!("{prefix}{}: {}", escape(&kv.key), escape(&kv.value))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `s` for one line of the params bulk text: a query value can decode to a
/// line break, which would split its row in two. A `%` that would read as
/// an escape is written `%25`.
fn escape_line_breaks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        match c {
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            '%' if line_escape(&s[i..]).is_some() => out.push_str("%25"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_line_breaks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (c, len) = line_escape(rest).map_or(('%', 1), |c| (c, 3));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// The character the bulk-text escape at the start of `s` stands for.
fn line_escape(s: &str) -> Option<char> {
    match s.get(..3)?.to_ascii_uppercase().as_str() {
        "%0A" => Some('\n'),
        "%0D" => Some('\r'),
        "%25" => Some('%'),
        _ => None,
    }
}

/// Resolve a WebSocket or SSE tab's handshake URL and headers against `env`,
/// including enabled header rows and every auth scheme supported by
/// `nyawit_http::auth::handshake_auth_headers` (Bearer, Basic, `ApiKey`, Cookie,
/// JWT, `OAuth2`, AWS `SigV4`, `OAuth1`, NTLM Type 1) plus API Key in query params.
pub(super) fn resolve_stream_url_and_headers(
    tab: &RequestTabState,
    env: Option<&nyawit_core::domain::environment::AppEnvironment>,
) -> Result<(String, Vec<(String, String)>), String> {
    use nyawit_core::domain::model::Auth;
    use nyawit_core::domain::request::ApiKeyLocation;

    let mut url = nyawit_core::template::resolve_url(&tab.url, env);
    let user_headers: Vec<(String, String)> = tab
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| {
            (
                nyawit_core::template::substitute(&h.key, env),
                nyawit_core::template::substitute(&h.value, env),
            )
        })
        .collect();
    let auth = tab.to_request().resolve(env).auth;
    if let Auth::ApiKey {
        name,
        value,
        location: ApiKeyLocation::Query,
    } = &auth
        && !name.trim().is_empty()
    {
        let sep = if url.contains('?') { '&' } else { '?' };
        url.push(sep);
        url.push_str(&nyawit_core::url::percent_encode(name));
        url.push('=');
        url.push_str(&nyawit_core::url::percent_encode(value));
    }
    let headers = nyawit_http::auth::handshake_auth_headers("GET", &url, &user_headers, &auth)
        .map_err(|e| e.clone())?;
    // An invalid header must be reported here, naming it — the dial
    // used to skip it silently and the user debugged a phantom 401.
    for (name, value) in &headers {
        if name.trim().is_empty()
            || name.chars().any(|c| {
                !(c.is_ascii_graphic()
                    && !matches!(
                        c,
                        ':' | '('
                            | ')'
                            | '<'
                            | '>'
                            | '@'
                            | ','
                            | ';'
                            | '\\'
                            | '"'
                            | '/'
                            | '['
                            | ']'
                            | '?'
                            | '='
                            | '{'
                            | '}'
                    ))
            })
        {
            return Err(format!("invalid header name '{name}'"));
        }
        if value
            .chars()
            .any(|c| c == '\n' || c == '\r' || (c.is_control() && c != '\t'))
        {
            return Err(format!("invalid value for header '{name}'"));
        }
    }
    Ok((url, headers))
}

/// Captures Settings network behaviour for a streaming dial: the
/// tab's proxy (or the environment's), TLS overrides with their PEM
/// files read, and the cookie jar's header for the target added to
/// `headers` when the user did not set Cookie themselves. Streaming
/// used to ignore all three while HTTP sends honoured them.
pub(super) fn capture_stream_network(
    tls: &crate::services::http::TlsOptions,
    cookie_jar: &crate::services::http::SharedCookieJar,
    tab_proxy: Option<String>,
    url: &str,
    headers: &mut Vec<(String, String)>,
) -> nyawit_http::websocket::WsNetworkOptions {
    let mut proxy = tab_proxy;
    if proxy.is_none() && !is_loopback_url(url) {
        proxy = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
            .iter()
            .find_map(|name| std::env::var(name).ok())
            .filter(|value| value.starts_with("http://"));
    }
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("cookie"))
    {
        let http_url = url
            .replacen("wss://", "https://", 1)
            .replacen("ws://", "http://", 1);
        if let Some(cookie) = cookie_jar.header_for_url(&http_url) {
            headers.push(("Cookie".to_owned(), cookie));
        }
    }
    let read =
        |path: &Option<std::path::PathBuf>| path.as_ref().and_then(|path| std::fs::read(path).ok());
    nyawit_http::websocket::WsNetworkOptions {
        proxy_url: proxy,
        accept_invalid_certs: tls.accept_invalid_certs,
        ca_cert_pem: read(&tls.ca_cert_path),
        client_cert_pem: read(&tls.client_cert_path),
        client_key_pem: read(&tls.client_key_path),
    }
}

fn is_loopback_url(url: &str) -> bool {
    let authority = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .trim_start_matches('[')
        .split([':', ']'])
        .next()
        .unwrap_or("");
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

/// A binary draft is hex, spaces allowed: `de ad be ef`.
fn parse_hex_draft(draft: &str) -> Result<Vec<u8>, String> {
    let compact: String = draft.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() || !compact.len().is_multiple_of(2) {
        return Err("Binary draft must be hex bytes, e.g. de ad be ef".to_owned());
    }
    (0..compact.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&compact[i..i + 2], 16)
                .map_err(|_| "Binary draft must be hex bytes, e.g. de ad be ef".to_owned())
        })
        .collect()
}

#[cfg(test)]
mod import_guard_tests {
    use super::*;

    /// A big markdown doc as a form value: brackets, newlines, tabs, well
    /// past any sane input size.
    fn big_markdown() -> String {
        let paragraph = "# Title\n\nSome **bold** text\twith tabs and [links](https://x.test/y).\n\n- item 1\n- item 2\n";
        paragraph.repeat(20_000) // ~2 MB
    }

    #[test]
    fn huge_blob_without_url_is_dropped_from_url_bar() {
        // No URL anywhere: without the guard the multi-MB command would sit
        // in the single-line URL input and freeze layout every frame. The
        // parsed content still applies — only the bar is cleared.
        let cmd = format!(
            "curl -F \"doc={}\" --header \"X-Nothing: 1\"",
            big_markdown()
        );
        assert!(curl::parse(&cmd).url.is_none());

        let mut tab = RequestTabState::new();
        tab.url = cmd.clone();
        apply_parsed_command(&mut tab, curl::parse(&cmd), cmd.len());

        assert!(
            tab.url.is_empty(),
            "unparseable blob must not linger in the URL bar"
        );
        assert_eq!(tab.form_fields.len(), 1, "parsed fields still apply");
        assert!(tab.form_fields[0].value.len() > 1_000_000);
    }

    #[test]
    fn curl_prefix_match_is_case_insensitive() {
        let parsed = curl::parse("  CURL https://api.example.com/u -F \"a=b\"");
        assert_eq!(parsed.url.as_deref(), Some("https://api.example.com/u"));
        assert_eq!(parsed.form.len(), 1);
    }

    #[test]
    fn short_commands_behave_exactly_as_before() {
        // A normal typed command still imports, including mid-typing states
        // with no URL yet (guard only fires past 4 KB).
        let mut tab = RequestTabState::new();
        let cmd = "curl -X POST https://api.example.com/u -F \"a=b\"";
        apply_parsed_command(&mut tab, curl::parse(cmd), cmd.len());
        assert_eq!(tab.url, "https://api.example.com/u");
        assert_eq!(tab.form_fields.len(), 1);
        assert_eq!(tab.form_fields[0].value, "b");

        let mut typing = RequestTabState::new();
        typing.url = "curl -X POST".to_owned();
        apply_parsed_command(
            &mut typing,
            curl::parse("curl -X POST"),
            "curl -X POST".len(),
        );
        assert_eq!(
            typing.url, "curl -X POST",
            "mid-typing text must be left alone"
        );
    }

    #[test]
    fn multiple_fields_survive_a_huge_middle_value() {
        // Several -F fields, one of them enormous, with apostrophes,
        // expansions and escapes in the mix.
        let big = format!(
            "don't stop $(believin') ${{x}} `code` C:\\path\\ [a](b) {}",
            "z".repeat(500_000)
        );
        let cmd = format!(
            "curl https://api.example.com/multi -F \"first=1\" -F \"doc={big}\" -F \"third=3\""
        );
        let parsed = curl::parse(&cmd);
        let keys: Vec<&str> = parsed.form.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["first", "doc", "third"],
            "all fields must survive"
        );
        assert_eq!(parsed.form[1].value, big);
        assert_eq!(parsed.form[2].value, "3");
    }

    #[test]
    fn nasty_mixed_content_round_trips_byte_identical() {
        // Prompt-template-shaped: markdown, brackets, tabs, CRLF, unicode,
        // emoji and multi-KB single-line runs — the exact shape that broke
        // single-line inputs.
        //
        // `raw` is the value curl must deliver; the shell text carries it
        // backslash-escaped (as devtools "copy as cURL" emits — bare quotes
        // would end quoting even in bash, so expecting them verbatim would
        // be testing invalid shell).
        let raw = "# Tïtle 🎉\n\nSystem: [ASSISTANT] {tools: [x]}.\n\n```json\n{\"k\": [1,\t2]}\r\n```\n\ncafé naïve 日本語 [l](https://x.test/?a[b]=c) &amp;\n\n";
        let shell_doc = raw.replace('"', "\\\"");
        let doc = shell_doc.repeat(2_000); // ~200 KB
        let cmd = format!("curl -X POST https://api.example.com/t -F \"prompt={doc}\"");
        let mut tab = RequestTabState::new();
        apply_parsed_command(&mut tab, curl::parse(&cmd), cmd.len());

        assert_eq!(tab.url, "https://api.example.com/t");
        assert_eq!(tab.form_fields.len(), 1);
        assert_eq!(tab.form_fields[0].value, raw.repeat(2_000));
        // And the preview classification agrees it must not go in an input.
        assert!(!crate::ui::request::cell::is_inline(&doc));
    }
}

#[cfg(test)]
mod curl_export_tests {
    use super::*;
    use crate::domain::environment::AppEnvironment;
    use crate::domain::request::{ApiKeyLocation, AuthType, HttpMethod, KeyValue};

    fn export(tab: &RequestTabState) -> String {
        curl::export(&tab.to_request().resolve(None)).unwrap()
    }

    #[test]
    fn header_api_keys_are_exported() {
        let mut tab = RequestTabState::new();
        tab.set_url("https://x.io".into());
        tab.auth_type = AuthType::ApiKey;
        tab.api_key_location = ApiKeyLocation::Header;
        tab.api_key_name = "X-Api-Key".into();
        tab.api_key_value = "k1".into();
        assert!(
            export(&tab).contains("--header 'X-Api-Key: k1'"),
            "{}",
            export(&tab)
        );
    }

    #[test]
    fn cookie_auth_is_exported() {
        let mut tab = RequestTabState::new();
        tab.set_url("https://x.io".into());
        tab.auth_type = AuthType::Cookie;
        tab.cookie_string = "sid=abc; theme=dark".into();
        assert!(
            export(&tab).contains("--cookie 'sid=abc; theme=dark'"),
            "{}",
            export(&tab)
        );
    }

    #[test]
    fn jwt_auth_is_exported_as_a_signed_bearer_token() {
        let mut tab = RequestTabState::new();
        tab.set_url("https://x.io".into());
        tab.auth_type = AuthType::JwtUser;
        tab.jwt_subject = "user-1".into();
        tab.jwt_secret = "s3cret".into();
        let cmd = export(&tab);
        assert!(cmd.contains("Authorization: Bearer ey"), "{cmd}");
    }

    #[test]
    fn jwt_is_signed_with_environment_values() {
        use crate::services::http::make_jwt_at;
        use base64::Engine as _;

        let mut tab = RequestTabState::new();
        tab.set_url("https://x.io".into());
        tab.auth_type = AuthType::JwtUser;
        tab.jwt_subject = "{{user}}".into();
        tab.jwt_secret = "{{jwt_key}}".into();
        let env = AppEnvironment {
            id: "env".into(),
            name: "env".into(),
            variables: [("user", "user-1"), ("jwt_key", "s3cret")]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };

        let cmd = curl::export(&tab.to_request().resolve(Some(&env))).unwrap();
        let token = cmd
            .split("Bearer ")
            .nth(1)
            .and_then(|rest| rest.split('\'').next())
            .unwrap_or_else(|| panic!("no bearer token in {cmd}"));
        // The token carries the second it was issued: read that back rather
        // than race the clock.
        let payload = token.split('.').nth(1).expect("a JWT has three parts");
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        let issued_at = claims["iat"].as_u64().expect("an iat claim");
        assert_eq!(token, make_jwt_at("user-1", "s3cret", issued_at), "{cmd}");
    }

    #[test]
    fn json_bodies_export_their_content_type() {
        let mut tab = RequestTabState::new();
        tab.method = HttpMethod::Post;
        tab.set_url("https://x.io".into());
        tab.body_type = BodyType::Raw(RawBodyType::Json);
        tab.reset_body_editor("{\"a\":1}");
        let cmd = export(&tab);
        assert!(
            cmd.contains("--header 'Content-Type: application/json'"),
            "{cmd}"
        );

        tab.headers.push(KeyValue {
            id: "ct".into(),
            key: "content-type".into(),
            value: "application/vnd.api+json".into(),
            enabled: true,
        });
        let cmd = export(&tab);
        assert_eq!(
            cmd.to_ascii_lowercase().matches("content-type").count(),
            1,
            "{cmd}"
        );
        assert!(cmd.contains("application/vnd.api+json"), "{cmd}");
    }

    #[test]
    fn exported_commands_import_back_to_the_same_request() {
        let mut tab = RequestTabState::new();
        tab.method = "POST".parse().unwrap();
        tab.set_url("https://x.io/a".into());
        tab.auth_type = AuthType::Bearer;
        tab.bearer_token = "tok".into();
        tab.body_type = BodyType::Raw(RawBodyType::Json);
        tab.body_editor = crate::state::tabs::make_nyawit_editor("{\"a\":1}", "json");

        let mut back = RequestTabState::new();
        apply_parsed_command(&mut back, curl::parse(&export(&tab)), 0);
        assert_eq!(back.url, "https://x.io/a");
        assert_eq!(back.method.as_str(), "POST");
        assert_eq!(back.auth_type, AuthType::Bearer);
        assert_eq!(back.bearer_token, "tok");
        assert_eq!(back.body_editor.content(), "{\"a\":1}");
    }
}

#[cfg(test)]
mod command_import_tests {
    use super::*;
    use crate::domain::request::{AuthType, HttpMethod};
    use crate::test_support::TempDir;
    use iced::widget::text_editor::{Action, Edit};

    fn import(tab: &mut RequestTabState, cmd: &str) -> Vec<String> {
        apply_parsed_command(tab, curl::parse(cmd), cmd.len()).notes
    }

    /// A state booted from an empty data dir. Bind as `let (_dir, state)`
    /// so the state drops before its directory.
    fn app() -> (TempDir, AppState) {
        let dir = TempDir::new("request-import");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        (dir, state)
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(future)
    }

    fn url_paste(text: String) -> RequestMsg {
        RequestMsg::UrlEdited(Action::Edit(Edit::Paste(Arc::new(text))))
    }

    #[test]
    fn pasted_commands_skip_the_url_bar() {
        assert!(paste_bypasses_url_bar("curl https://x.io \\\n  -H 'a: b'"));
        assert!(paste_bypasses_url_bar("  CURL https://x.io"));
        assert!(paste_bypasses_url_bar("http POST example.org a=1"));
        assert!(!paste_bypasses_url_bar("https://x.io/a?b=1"));
        assert!(!paste_bypasses_url_bar("curling.example.com"));
    }

    #[test]
    fn a_new_command_replaces_the_previous_request() {
        let mut tab = RequestTabState::new();
        import(
            &mut tab,
            "curl -X POST https://a.io -H 'X-Old: 1' -H 'Authorization: Bearer old' -d '{\"a\":1}'",
        );
        assert_eq!(tab.body_type, BodyType::Raw(RawBodyType::Json));

        import(&mut tab, "curl https://b.io/list");
        assert_eq!(tab.url, "https://b.io/list");
        assert_eq!(tab.method.as_str(), "GET");
        assert!(
            tab.headers.is_empty(),
            "old headers leaked: {:?}",
            tab.headers
        );
        assert_eq!(tab.body_type, BodyType::None);
        assert!(tab.body_editor.content().is_empty());
        assert_eq!(tab.auth_type, AuthType::None);
    }

    #[test]
    fn a_command_without_a_method_resets_it_to_get() {
        let mut tab = RequestTabState::new();
        tab.method = HttpMethod::Delete;
        import(&mut tab, "curl https://x.io");
        assert_eq!(tab.method, HttpMethod::Get);

        tab.method = HttpMethod::Delete;
        let cmd = "http example.org";
        apply_parsed_command(&mut tab, httpie::parse(cmd), cmd.len());
        assert_eq!(tab.method, HttpMethod::Get);
    }

    #[test]
    fn a_custom_method_is_kept() {
        let mut tab = RequestTabState::new();
        tab.method = HttpMethod::Delete;
        let _notes = import(&mut tab, "curl -X purge https://x.io");
        assert_eq!(tab.method, HttpMethod::Custom("PURGE".into()));
    }

    #[test]
    fn auth_detection_ignores_case_and_keeps_cookies() {
        let mut tab = RequestTabState::new();
        import(
            &mut tab,
            "curl https://x.io -H 'authorization: bearer tok' -b 'sid=a+b/c=='",
        );
        assert_eq!(tab.auth_type, AuthType::Bearer);
        assert_eq!(tab.bearer_token, "tok");
        // Bearer holds the auth slot, so cookies travel as a header.
        let cookie: Vec<_> = tab
            .headers
            .iter()
            .map(|h| (h.key.as_str(), h.value.as_str()))
            .collect();
        assert_eq!(cookie, [("Cookie", "sid=a+b/c==")]);
    }

    #[test]
    fn unrecognized_auth_stays_a_header() {
        let mut tab = RequestTabState::new();
        import(
            &mut tab,
            "curl https://x.io -H 'Authorization: Basic {{token}}'",
        );
        assert_eq!(tab.auth_type, AuthType::None);
        assert_eq!(tab.headers[0].value, "Basic {{token}}");
    }

    #[test]
    fn headers_import_in_command_order() {
        let mut tab = RequestTabState::new();
        import(
            &mut tab,
            "curl https://x.io -H 'C: 3' -H 'A: 1' -H 'B: 2' -H 'A: 4'",
        );
        let keys: Vec<_> = tab.headers.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(keys, ["C", "A", "B", "A"]);
    }

    #[test]
    fn notes_reach_the_status_line() {
        assert_eq!(import_status(&[]), "Command imported.");
        let mut tab = RequestTabState::new();
        let notes = import(&mut tab, "curl -d @body.json https://x.io");
        assert!(import_status(&notes).contains("body.json"));
    }

    #[test]
    fn undo_after_an_import_brings_the_old_body_back() {
        let (_dir, mut state) = app();
        let tab = state.tabs.active_tab_mut();
        tab.set_url("https://old.io".into());
        tab.body_type = BodyType::GraphQL;
        tab.reset_body_editor("query { me }");
        tab.graphql_variables_editor = crate::state::tabs::make_nyawit_editor("{\"v\":1}", "json");

        let _ = handle(
            &mut state,
            RequestMsg::ImportCurl("curl https://new.io -F a=b".into()),
        );
        assert_eq!(state.tabs.active_tab().body_type, BodyType::FormData);

        let _ = handle(&mut state, RequestMsg::Undo);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.url, "https://old.io");
        assert_eq!(tab.body_type, BodyType::GraphQL);
        assert_eq!(tab.body_editor.content(), "query { me }");
        assert_eq!(tab.graphql_variables_editor.content(), "{\"v\":1}");
        assert!(tab.form_fields.is_empty());

        let _ = handle(&mut state, RequestMsg::Redo);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.url, "https://new.io");
        assert_eq!(tab.body_type, BodyType::FormData);
        assert_eq!(tab.form_fields[0].value, "b");
        assert!(tab.body_editor.content().is_empty());
        assert!(tab.graphql_variables_editor.content().is_empty());
    }

    #[test]
    fn httpie_imports_are_undoable() {
        let (_dir, mut state) = app();
        let _ = handle(
            &mut state,
            RequestMsg::ImportHttpie("http POST example.org a=1".into()),
        );
        assert_eq!(state.tabs.active_tab().method, HttpMethod::Post);

        let _ = handle(&mut state, RequestMsg::Undo);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.method, HttpMethod::Get);
        assert!(tab.url.is_empty());
        assert_eq!(tab.body_type, BodyType::None);
    }

    #[test]
    fn a_background_parse_checkpoints_its_own_tab() {
        let (_dir, mut state) = app();
        let background = state.tabs.active_tab().id.clone();
        state.tabs.new_tab();
        let cmd = "curl https://x.io";
        let _ = handle(
            &mut state,
            RequestMsg::ImportCommandParsed {
                tab_id: background.clone(),
                parsed: curl::parse(cmd),
                cmd_len: cmd.len(),
            },
        );

        assert!(state.tabs.active_tab().undo.is_empty());
        let target = state.tabs.get_mut(&background).unwrap();
        assert_eq!(target.url, "https://x.io");
        assert_eq!(target.undo.len(), 1);
    }

    #[test]
    fn a_url_bar_paste_records_one_undo_entry() {
        let (_dir, mut state) = app();
        let _ = handle(&mut state, url_paste("curl https://x.io -H 'a: b'".into()));
        assert_eq!(state.tabs.active_tab().url, "https://x.io");
        assert_eq!(state.tabs.active_tab().undo.len(), 1);

        let big = format!("curl https://y.io -d '{}'", "z".repeat(ASYNC_IMPORT_LEN));
        let tab_id = state.tabs.active_tab().id.clone();
        let _ = handle(&mut state, url_paste(big.clone()));
        assert_eq!(
            state.tabs.active_tab().undo.len(),
            1,
            "nothing is recorded before the parse lands"
        );
        let _ = handle(
            &mut state,
            RequestMsg::ImportCommandParsed {
                tab_id,
                parsed: curl::parse(&big),
                cmd_len: big.len(),
            },
        );
        assert_eq!(state.tabs.active_tab().undo.len(), 2);
    }

    #[test]
    fn form_files_are_read_after_the_import_and_announced() {
        let files = TempDir::new("import-form-file");
        let path = files.path().join("pic.png");
        std::fs::write(&path, b"PNGDATA").unwrap();
        let (_dir, mut state) = app();
        let cmd = format!(
            "curl https://x.io -F 'a=@{};type=image/x-raw' -F 'b=@rel/x.txt'",
            path.display()
        );

        let tab = state.tabs.active_tab_mut();
        let Applied { notes, mut uploads } =
            apply_parsed_command(tab, curl::parse(&cmd), cmd.len());
        assert_eq!(notes.len(), 1, "the relative path is noted: {notes:?}");
        assert_eq!(uploads.len(), 1);
        let upload = uploads.remove(0);
        let field = &tab.form_fields[0];
        assert_eq!(upload.field_id, field.id);
        assert_eq!(field.file_name.as_deref(), Some("pic.png"));
        assert!(
            field.file_data.is_none(),
            "applying a command reads no files"
        );
        let tab_id = tab.id.clone();
        state.status_message = Some(import_status(&notes));

        let file = block_on(read_upload(&upload.path));
        let _ = handle(
            &mut state,
            RequestMsg::FormFieldFilePicked {
                tab_id,
                field_id: upload.field_id,
                pasted_path: Some(upload.written),
                file,
            },
        );

        let field = &state.tabs.active_tab().form_fields[0];
        assert!(field.file_data.is_none(), "streamed from its path");
        assert_eq!(
            field.file_path.as_deref(),
            Some(path.to_string_lossy().as_ref())
        );
        assert_eq!(
            field.mime_type.as_deref(),
            Some("image/x-raw"),
            "the command's type is kept"
        );
        let status = state.status_message.unwrap_or_default();
        assert!(status.starts_with("Command imported."), "{status}");
        assert!(
            status.contains(&format!("Attached {} (7 B).", path.display())),
            "{status}"
        );
    }

    #[test]
    fn a_form_file_that_is_not_a_regular_file_is_refused_unread() {
        let not_a_file = TempDir::new("import-form-dir");
        let (_dir, mut state) = app();
        let cmd = format!("curl https://x.io -F 'a=@{}'", not_a_file.path().display());
        let tab = state.tabs.active_tab_mut();
        let Applied { mut uploads, .. } = apply_parsed_command(tab, curl::parse(&cmd), cmd.len());
        let upload = uploads.remove(0);
        let tab_id = tab.id.clone();

        let file = block_on(read_upload(&upload.path));
        let _ = handle(
            &mut state,
            RequestMsg::FormFieldFilePicked {
                tab_id,
                field_id: upload.field_id,
                pasted_path: Some(upload.written),
                file,
            },
        );

        let status = state.status_message.unwrap_or_default();
        assert!(
            status.starts_with("Field a:") && status.contains("not a file"),
            "{status}"
        );
        assert!(state.tabs.active_tab().form_fields[0].file_data.is_none());
    }

    #[test]
    fn a_picked_file_lands_in_its_row_after_rows_move() {
        let (_dir, mut state) = app();
        let _ = handle(&mut state, RequestMsg::FormFieldAdded);
        let _ = handle(&mut state, RequestMsg::FormFieldAdded);
        let tab = state.tabs.active_tab();
        let (tab_id, first, second) = (
            tab.id.clone(),
            tab.form_fields[0].id.clone(),
            tab.form_fields[1].id.clone(),
        );
        let _ = handle(&mut state, RequestMsg::FormFieldRemoved(first));

        let file = Ok(PickedFile {
            name: "notes.txt".into(),
            path: "/tmp/notes.txt".into(),
            size: 2,
        });
        let _ = handle(
            &mut state,
            RequestMsg::FormFieldFilePicked {
                tab_id,
                field_id: second.clone(),
                pasted_path: None,
                file,
            },
        );

        let field = &state.tabs.active_tab().form_fields[0];
        assert_eq!(field.id, second);
        assert_eq!(field.file_name.as_deref(), Some("notes.txt"));
        assert_eq!(field.mime_type.as_deref(), Some("text/plain"));
        assert_eq!(field.file_path.as_deref(), Some("/tmp/notes.txt"));
        assert_eq!(field.file_data, None, "bytes are not inlined");
    }

    #[test]
    fn picked_file_sizes_come_from_metadata() {
        let file = PickedFile {
            name: String::new(),
            path: "/tmp/huge.bin".into(),
            size: 100_000_000_000,
        };
        assert_eq!(file.size(), 100_000_000_000);
    }

    #[test]
    fn a_crashed_parse_ends_the_import_with_a_status() {
        let failed = block_on(parse_off_thread("tab".into(), "curl x".into(), |_| {
            panic!("parser bug")
        }));
        let RequestMsg::ImportCommandFailed(reason) = failed else {
            panic!("expected a failure, got {failed:?}");
        };

        let (_dir, mut state) = app();
        state.importing = true;
        let _ = handle(&mut state, RequestMsg::ImportCommandFailed(reason));
        assert!(!state.importing);
        let status = state.status_message.unwrap_or_default();
        assert!(status.contains("parser bug"), "{status}");
    }

    /// Notepad on Windows saves UTF-8 with a byte order mark.
    #[test]
    fn a_command_file_with_a_byte_order_mark_imports() {
        let (_dir, mut state) = app();
        let bytes = "\u{feff}curl https://bom.example/a".as_bytes().to_vec();
        let tab_id = state.tabs.active_tab().id.clone();
        let task = handle(
            &mut state,
            RequestMsg::ImportFileReady {
                tab_id,
                file: Some(("cmd.txt".into(), Ok(bytes))),
            },
        );
        crate::app::settle(&mut state, task);
        assert_eq!(
            state.tabs.active_tab().url,
            "https://bom.example/a",
            "{:?}",
            state.status_message
        );
    }
}

#[cfg(test)]
mod undo_tests {
    use super::*;
    use crate::domain::request::KeyValue;

    /// Bind as `let (_dir, state)` so the state drops before its directory.
    fn app() -> (crate::test_support::TempDir, AppState) {
        let dir = crate::test_support::TempDir::new("undo");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        (dir, state)
    }

    fn send(state: &mut AppState, msg: RequestMsg) {
        let _ = handle(state, msg);
    }

    /// Makes the active tab show a request saved in a collection.
    fn saved_tab(state: &mut AppState, url: &str) {
        use crate::domain::collection::{Collection, SavedRequest};
        let collection = Collection::new("c".into());
        let mut saved = SavedRequest::new_in(collection.id.clone(), "r".into());
        saved.url = url.into();
        saved.params = sync_params_from_url(url, &[]);
        state
            .requests
            .entry(collection.id.clone())
            .or_default()
            .push(saved.clone());
        state.collections.push(collection);
        state.tabs.open_request(&saved);
    }

    fn row(id: &str) -> KeyValue {
        KeyValue {
            id: id.into(),
            ..KeyValue::new_empty()
        }
    }

    /// Gives `editor` the keyboard, as a click into it would.
    fn focus(editor: &mut crate::ui::widgets::nyawit_editor::NyawitEditor) {
        editor.request_focus();
    }

    /// Bulk edit shows its own text, which becomes the rows again when it
    /// closes; undo and redo must change that text too.
    #[test]
    fn undo_in_bulk_edit_shows_and_keeps_the_undone_rows() {
        use iced::widget::text_editor::{Action, Edit};
        let dir = crate::test_support::TempDir::new("bulk-undo");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let typed = |text: &str| Action::Edit(Edit::Paste(Arc::new(text.to_owned())));
        let _ = handle(&mut state, RequestMsg::HeadersBulkToggle);
        let _ = handle(&mut state, RequestMsg::HeadersBulkEdited(typed("X-A: 1")));
        let _ = handle(&mut state, RequestMsg::Undo);
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        let _ = handle(&mut state, RequestMsg::ParamsBulkEdited(typed("q=1")));
        let _ = handle(&mut state, RequestMsg::Undo);
        let tab = state.tabs.active_tab();
        let shown = |bulk: &Option<iced::widget::text_editor::Content>| {
            bulk.as_ref().map(|c| c.text().trim().to_owned())
        };
        assert_eq!(shown(&tab.headers_bulk).as_deref(), Some(""));
        assert_eq!(shown(&tab.params_bulk).as_deref(), Some(""));
        let _ = handle(&mut state, RequestMsg::HeadersBulkToggle);
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        let tab = state.tabs.active_tab();
        assert!(
            tab.headers.is_empty() && tab.params.is_empty(),
            "{:?} {:?}",
            tab.headers,
            tab.params
        );

        let _ = handle(&mut state, RequestMsg::HeadersBulkToggle);
        let _ = handle(&mut state, RequestMsg::HeadersBulkEdited(typed("X-B: 2")));
        let _ = handle(&mut state, RequestMsg::Undo);
        let _ = handle(&mut state, RequestMsg::Redo);
        let tab = state.tabs.active_tab();
        assert_eq!(shown(&tab.headers_bulk).as_deref(), Some("X-B: 2"));
    }

    #[test]
    fn mime_guessed_from_extension() {
        assert_eq!(guess_mime("photo.PNG").as_deref(), Some("image/png"));
        assert_eq!(
            guess_mime("archive.tar.gz").as_deref(),
            Some("application/gzip")
        );
        assert_eq!(guess_mime("noext").as_deref(), None); // falls back to octet-stream
        assert_eq!(guess_mime("weird.xyz").as_deref(), None);
    }

    #[test]
    fn mime_guessed_for_office_documents() {
        assert_eq!(
            guess_mime("report.xlsx").as_deref(),
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
        );
        assert_eq!(
            guess_mime("legacy.xls").as_deref(),
            Some("application/vnd.ms-excel")
        );
        assert_eq!(
            guess_mime("doc.docx").as_deref(),
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        );
        assert_eq!(
            guess_mime("legacy.doc").as_deref(),
            Some("application/msword")
        );
        assert_eq!(
            guess_mime("slides.pptx").as_deref(),
            Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
        );
        assert_eq!(
            guess_mime("legacy.ppt").as_deref(),
            Some("application/vnd.ms-powerpoint")
        );
    }

    #[test]
    fn coalesces_a_run_in_one_field() {
        let mut tab = RequestTabState::new();
        tab.headers.push(row("h"));
        record_undo(
            &mut tab,
            &RequestMsg::HeaderValueChanged("h".into(), "a".into()),
        );
        record_undo(
            &mut tab,
            &RequestMsg::HeaderValueChanged("h".into(), "ab".into()),
        );
        assert_eq!(tab.undo.len(), 1, "same field keystrokes collapse");

        record_undo(&mut tab, &RequestMsg::UrlChanged("x".into()));
        assert_eq!(tab.undo.len(), 2, "a different field starts a new entry");
    }

    #[test]
    fn structural_edits_each_get_an_entry() {
        let mut tab = RequestTabState::new();
        tab.params.push(row("p"));
        record_undo(&mut tab, &RequestMsg::HeaderAdded);
        record_undo(&mut tab, &RequestMsg::HeaderAdded);
        record_undo(&mut tab, &RequestMsg::ParamRemoved("p".into()));
        assert_eq!(tab.undo.len(), 3);
        record_undo(&mut tab, &RequestMsg::ParamRemoved("gone".into()));
        assert_eq!(tab.undo.len(), 3, "a row already removed changes nothing");
    }

    /// Picking what is already picked, or acting on a row already gone,
    /// is no step: it must not clear what redo would bring back either.
    #[test]
    fn edits_that_change_nothing_record_nothing() {
        use crate::domain::request::HttpMethod;
        let mut tab = RequestTabState::new();
        tab.redo.push(tab.edit_snapshot(Keeps::Fields));
        for msg in [
            RequestMsg::MethodChanged(HttpMethod::Get),
            RequestMsg::AuthTypeChanged("none".into()),
            RequestMsg::ApiKeyLocationChanged("header".into()),
            RequestMsg::JwtAlgoChanged("HS256".into()),
            RequestMsg::BodyTypeChanged(BodyType::None),
            RequestMsg::HeaderRemoved("gone".into()),
            RequestMsg::HeaderToggled("gone".into()),
            RequestMsg::HeaderKeyChanged("gone".into(), "x".into()),
            RequestMsg::ParamToggled("gone".into()),
            RequestMsg::FormFieldRemoved("gone".into()),
            RequestMsg::FormFieldKeyChanged("gone".into(), "x".into()),
            RequestMsg::HeadersBulkToggle,
            RequestMsg::ParamsBulkToggle,
            RequestMsg::UrlChanged(String::new()),
        ] {
            record_undo(&mut tab, &msg);
            assert!(tab.undo.is_empty(), "{msg:?} recorded a step");
        }
        assert_eq!(tab.redo.len(), 1);

        let (_dir, mut state) = app();
        send(&mut state, RequestMsg::JwtAlgoChanged("HS256".into()));
        assert!(
            !state.tabs.active_tab().modified,
            "picking the algorithm in use edits nothing"
        );
    }

    /// Moving the cursor, selecting or clicking in a bulk editor edits
    /// nothing, and neither does opening and closing it: rows keep their
    /// ids, a value without a key survives, the tab stays unmodified.
    #[test]
    fn a_bulk_editor_opened_and_closed_unedited_changes_nothing() {
        use iced::widget::text_editor::{Action, Motion};
        let (_dir, mut state) = app();
        let tab = state.tabs.active_tab_mut();
        tab.headers.push(KeyValue {
            value: "keyless".into(),
            ..row("h")
        });
        tab.set_url("https://x.io/?b=2&a=1".into());
        tab.params = sync_params_from_url(&tab.url, &[]);
        let (headers, params, url) = (tab.headers.clone(), tab.params.clone(), tab.url.clone());
        for (toggle, edited) in [
            (
                RequestMsg::HeadersBulkToggle,
                RequestMsg::HeadersBulkEdited as fn(Action) -> RequestMsg,
            ),
            (RequestMsg::ParamsBulkToggle, RequestMsg::ParamsBulkEdited),
        ] {
            send(&mut state, toggle.clone());
            for action in [
                Action::Move(Motion::Right),
                Action::SelectAll,
                Action::Move(Motion::DocumentEnd),
            ] {
                send(&mut state, edited(action));
            }
            send(&mut state, toggle);
        }
        let tab = state.tabs.active_tab();
        assert_eq!(
            (&tab.headers, &tab.params, &tab.url),
            (&headers, &params, &url)
        );
        assert!(!tab.modified);
        assert!(tab.undo.is_empty());
    }

    #[test]
    fn a_send_or_a_sub_tab_switch_ends_a_run_of_typing() {
        let mut tab = RequestTabState::new();
        for (url, end) in [
            ("a", RequestMsg::Send),
            (
                "ab",
                RequestMsg::TabSelected(crate::message::RequestTab::Headers),
            ),
        ] {
            record_undo(&mut tab, &RequestMsg::UrlChanged(url.into()));
            tab.url = url.into();
            record_undo(&mut tab, &end);
        }
        record_undo(&mut tab, &RequestMsg::UrlChanged("abc".into()));
        assert_eq!(tab.undo.len(), 3);
    }

    #[test]
    fn typing_after_a_save_is_a_step_of_its_own() {
        let (_dir, mut state) = app();
        saved_tab(&mut state, "https://x.io");
        send(&mut state, RequestMsg::UrlChanged("https://x.io/a".into()));
        send(&mut state, RequestMsg::SaveRequest);
        assert!(!state.tabs.active_tab().modified);
        send(&mut state, RequestMsg::UrlChanged("https://x.io/ab".into()));
        send(&mut state, RequestMsg::Undo);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.url, "https://x.io/a", "undo stops where the save was");
        assert!(!tab.modified, "back to what was saved");
    }

    #[test]
    fn a_paste_is_a_step_of_its_own() {
        use iced::widget::text_editor::{Action, Edit};
        let (_dir, mut state) = app();
        state.tabs.active_tab_mut().headers.push(row("h"));
        for value in ["a", "a-pasted", "a-pastedb"] {
            let edit = RequestMsg::HeaderKeyChanged("h".into(), value.into());
            send(
                &mut state,
                if value == "a-pasted" {
                    RequestMsg::Pasted(Box::new(edit))
                } else {
                    edit
                },
            );
        }
        assert_eq!(
            state.tabs.active_tab().undo.len(),
            3,
            "typing, the paste, typing"
        );
        for action in [
            Edit::Insert('x'),
            Edit::Paste(Arc::new("yz".into())),
            Edit::Insert('w'),
        ] {
            send(&mut state, RequestMsg::UrlEdited(Action::Edit(action)));
        }
        let tab = state.tabs.active_tab();
        assert_eq!(tab.url, "xyzw");
        assert_eq!(tab.undo.len(), 6, "the URL bar paste is one step too");
    }

    #[test]
    fn typing_a_long_url_then_pasting_appends_at_the_end() {
        use iced::widget::text_editor::{Action, Edit};
        let (_dir, mut state) = app();
        let long = format!("https://example.com/{}", "segment/".repeat(40));
        send(&mut state, RequestMsg::UrlChanged(long.clone()));
        send(
            &mut state,
            RequestMsg::UrlEdited(Action::Edit(Edit::Paste(Arc::new(
                "?CompanyId=6&Page=2".into(),
            )))),
        );
        assert_eq!(
            state.tabs.active_tab().url,
            format!("{long}?CompanyId=6&Page=2"),
            "the tail stays reachable and paste lands at the end"
        );
    }

    #[test]
    fn typing_into_the_placeholder_row_is_one_step() {
        let (_dir, mut state) = app();
        send(
            &mut state,
            RequestMsg::HeaderAppended(crate::message::KvField::Key, "a".into()),
        );
        let id = state.tabs.active_tab().headers[0].id.clone();
        send(&mut state, RequestMsg::HeaderKeyChanged(id, "ab".into()));
        assert_eq!(state.tabs.active_tab().undo.len(), 1);
        send(&mut state, RequestMsg::Undo);
        assert!(
            state.tabs.active_tab().headers.is_empty(),
            "one undo takes the row and its typing"
        );
    }

    #[test]
    fn body_type_and_form_edits_are_undone_one_step_at_a_time() {
        let (_dir, mut state) = app();
        let tab_id = state.tabs.active_tab().id.clone();
        send(&mut state, RequestMsg::BodyTypeChanged(BodyType::FormData));
        send(&mut state, RequestMsg::FormFieldAdded);
        let id = state.tabs.active_tab().form_fields[0].id.clone();
        send(
            &mut state,
            RequestMsg::FormFieldKeyChanged(id.clone(), "a".into()),
        );
        send(
            &mut state,
            RequestMsg::FormFieldKeyChanged(id.clone(), "ab".into()),
        );
        send(
            &mut state,
            RequestMsg::FormFieldValueChanged(id.clone(), "1".into()),
        );
        send(&mut state, RequestMsg::FormFieldTypeToggled(id.clone()));
        let file = Ok(PickedFile {
            name: "a.txt".into(),
            path: "/tmp/a.txt".into(),
            size: 2,
        });
        send(
            &mut state,
            RequestMsg::FormFieldFilePicked {
                tab_id,
                field_id: id,
                pasted_path: None,
                file,
            },
        );
        send(&mut state, RequestMsg::FormFieldAdded);
        let added = state.tabs.active_tab().form_fields[1].id.clone();
        send(&mut state, RequestMsg::FormFieldRemoved(added));

        let field = |state: &AppState| state.tabs.active_tab().form_fields.first().cloned();
        let mut undo = |check: &dyn Fn(&AppState) -> bool, what: &str| {
            send(&mut state, RequestMsg::Undo);
            assert!(check(&state), "undo brought back {what}");
        };
        undo(
            &|s| s.tabs.active_tab().form_fields.len() == 2,
            "the removed row",
        );
        undo(&|s| s.tabs.active_tab().form_fields.len() == 1, "one row");
        undo(
            &|s| field(s).is_some_and(|f| f.file_name.is_none()),
            "no file",
        );
        undo(
            &|s| {
                field(s)
                    .is_some_and(|f| f.field_type == crate::domain::request::FormFieldType::Text)
            },
            "a text row",
        );
        undo(
            &|s| field(s).is_some_and(|f| f.value.is_empty() && f.key == "ab"),
            "the typed key alone",
        );
        undo(
            &|s| field(s).is_some_and(|f| f.key.is_empty()),
            "an empty key",
        );
        undo(&|s| s.tabs.active_tab().form_fields.is_empty(), "no rows");
        undo(
            &|s| s.tabs.active_tab().body_type == BodyType::None,
            "no body",
        );
        assert!(state.tabs.active_tab().is_pristine());
    }

    #[test]
    fn an_edit_in_an_expanded_form_value_is_undoable() {
        let (_dir, mut state) = app();
        send(&mut state, RequestMsg::FormFieldAdded);
        let id = state.tabs.active_tab().form_fields[0].id.clone();
        send(
            &mut state,
            RequestMsg::FormFieldValueChanged(id.clone(), "line\nvalue".into()),
        );
        send(&mut state, RequestMsg::FormValueExpandToggled(id.clone()));
        send(
            &mut state,
            RequestMsg::FormValueEdited(
                id.clone(),
                crate::ui::widgets::nyawit_editor::Msg::Action(nyawit_editor::Action::SelectAll),
            ),
        );
        send(
            &mut state,
            RequestMsg::FormValueEdited(
                id,
                crate::ui::widgets::nyawit_editor::Msg::Paste("edited".into()),
            ),
        );
        assert_eq!(state.tabs.active_tab().form_fields[0].value, "edited");
        send(&mut state, RequestMsg::Undo);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.form_fields[0].value, "line\nvalue");
        let viewer = &tab.form_viewers[&tab.form_fields[0].id];
        assert_eq!(
            viewer.editor().content(),
            "line\nvalue",
            "the open editor shows the restored value"
        );
    }

    /// Body typed after an import is a step of its own: undoing the import
    /// never takes it along, so it can't be lost to the next edit.
    #[test]
    fn body_typed_after_an_import_is_undone_before_the_import() {
        let (_dir, mut state) = app();
        state.tabs.active_tab_mut().reset_body_editor("old");
        send(
            &mut state,
            RequestMsg::ImportCurl("curl https://new.io -d 'imported'".into()),
        );
        send(
            &mut state,
            RequestMsg::BodyEdited(crate::ui::widgets::nyawit_editor::Msg::Action(
                nyawit_editor::Action::SelectAll,
            )),
        );
        send(
            &mut state,
            RequestMsg::BodyEdited(crate::ui::widgets::nyawit_editor::Msg::Paste(
                "typed".into(),
            )),
        );
        let body = |state: &AppState| state.tabs.active_tab().body_editor.content();

        send(&mut state, RequestMsg::Undo);
        assert_eq!(body(&state), "imported", "the typing goes first");
        assert_eq!(state.tabs.active_tab().url, "https://new.io");
        send(&mut state, RequestMsg::Undo);
        assert_eq!(body(&state), "old");
        send(&mut state, RequestMsg::Redo);
        send(&mut state, RequestMsg::Redo);
        assert_eq!(body(&state), "typed");
    }

    #[test]
    fn steps_that_would_change_nothing_are_skipped() {
        let (_dir, mut state) = app();
        send(&mut state, RequestMsg::UrlChanged("a".into()));
        send(
            &mut state,
            RequestMsg::TabSelected(crate::message::RequestTab::Headers),
        );
        send(&mut state, RequestMsg::UrlChanged("ab".into()));
        send(&mut state, RequestMsg::UrlChanged("a".into()));
        send(&mut state, RequestMsg::Undo);
        assert!(
            state.tabs.active_tab().url.is_empty(),
            "one undo, one visible change"
        );
    }

    #[test]
    fn undoing_back_to_what_was_saved_clears_modified() {
        let (_dir, mut state) = app();
        saved_tab(&mut state, "https://x.io/users?page=1&q=a");
        send(
            &mut state,
            RequestMsg::UrlChanged("https://x.io/users?page=2&q=a".into()),
        );
        assert!(state.tabs.active_tab().modified);
        send(&mut state, RequestMsg::Undo);
        assert!(
            !state.tabs.active_tab().modified,
            "params rebuilt on open still match the saved ones"
        );
        send(&mut state, RequestMsg::Redo);
        assert!(state.tabs.active_tab().modified);

        send(&mut state, RequestMsg::Undo);
        send(
            &mut state,
            RequestMsg::BodyEdited(crate::ui::widgets::nyawit_editor::Msg::Paste(
                "typed".into(),
            )),
        );
        send(&mut state, RequestMsg::HeaderAdded);
        send(&mut state, RequestMsg::Undo);
        assert!(state.tabs.active_tab().modified, "the body still differs");
    }

    #[test]
    fn undoing_every_edit_of_a_new_tab_leaves_it_pristine() {
        let (_dir, mut state) = app();
        send(&mut state, RequestMsg::UrlChanged("https://x.io".into()));
        send(
            &mut state,
            RequestMsg::MethodChanged(crate::domain::request::HttpMethod::Post),
        );
        send(&mut state, RequestMsg::Undo);
        send(&mut state, RequestMsg::Undo);
        assert!(state.tabs.active_tab().is_pristine());
    }

    /// With the body editor focused but holding no history of its own (an
    /// import just rebuilt it), undo goes to the request and takes the
    /// import back; once the editor has history, undo is the editor's.
    #[test]
    fn undo_in_a_body_editor_rebuilt_by_an_import_undoes_the_import() {
        let (_dir, mut state) = app();
        send(
            &mut state,
            RequestMsg::ImportCurl("curl https://new.io -d 'imported'".into()),
        );
        let tab = state.tabs.active_tab_mut();
        assert_eq!(tab.active_request_tab, crate::message::RequestTab::Body);
        focus(&mut tab.body_editor);
        assert!(
            !state.code_editor_keeps_history_key(false),
            "the request undoes the import"
        );
        assert!(
            state.code_editor_keeps_history_key(true),
            "nothing to redo: the editor keeps the key"
        );

        send(
            &mut state,
            RequestMsg::BodyEdited(crate::ui::widgets::nyawit_editor::Msg::Paste(
                "typed".into(),
            )),
        );
        focus(&mut state.tabs.active_tab_mut().body_editor);
        assert!(
            state.code_editor_keeps_history_key(false),
            "the editor undoes its own typing"
        );
    }

    /// A format too large to paste through the editor rebuilds it behind a
    /// request step, as an import does: undo in the body takes it back.
    #[test]
    fn undo_in_a_body_editor_rebuilt_by_a_large_format_undoes_the_format() {
        let (_dir, mut state) = app();
        let tab = state.tabs.active_tab_mut();
        tab.active_request_tab = crate::message::RequestTab::Body;
        tab.reset_body_editor("{}");
        let _ = tab.replace_body_text(format!(
            "{{}}{}",
            " ".repeat(crate::consts::BODY_PASTE_LIMIT)
        ));
        focus(&mut tab.body_editor);
        assert!(!state.code_editor_keeps_history_key(false));
        send(&mut state, RequestMsg::Undo);
        assert_eq!(state.tabs.active_tab().body_editor.content(), "{}");
    }

    #[test]
    fn an_expanded_form_value_keeps_undo_for_itself() {
        let (_dir, mut state) = app();
        send(&mut state, RequestMsg::BodyTypeChanged(BodyType::FormData));
        send(&mut state, RequestMsg::FormFieldAdded);
        let id = state.tabs.active_tab().form_fields[0].id.clone();
        send(&mut state, RequestMsg::FormValueExpandToggled(id.clone()));
        let tab = state.tabs.active_tab_mut();
        tab.active_request_tab = crate::message::RequestTab::Body;
        tab.form_viewers
            .get_mut(&id)
            .unwrap()
            .editor_mut()
            .request_focus();
        let _ = tab.update_form_viewer(&id, &crate::ui::widgets::nyawit_editor::Msg::FocusGained);
        assert!(state.any_visible_code_editor_focused());
        assert!(state.code_editor_keeps_history_key(false));
    }

    #[test]
    fn non_edits_record_nothing() {
        let mut tab = RequestTabState::new();
        record_undo(&mut tab, &RequestMsg::Send);
        record_undo(&mut tab, &RequestMsg::Undo);
        record_undo(
            &mut tab,
            &RequestMsg::TabSelected(crate::message::RequestTab::Headers),
        );
        assert!(tab.undo.is_empty());
    }

    #[test]
    fn snapshot_restores_all_fields() {
        let mut tab = RequestTabState::new();
        tab.url = "first".into();
        tab.bearer_token = "tok1".into();
        record_undo(&mut tab, &RequestMsg::UrlChanged("ignored".into()));
        tab.url = "second".into();
        tab.bearer_token = "tok2".into();
        let prev = tab.undo.pop().unwrap();
        tab.restore_edit(prev);
        assert_eq!(tab.url, "first");
        assert_eq!(tab.bearer_token, "tok1");
    }
}

/// Import a command pasted into the active tab, parsing it off the UI thread
/// when it is large.
fn import_command(
    state: &mut AppState,
    cmd: String,
    parse: fn(&str) -> curl::ParsedCurl,
) -> Task<Message> {
    let tab = state.tabs.active_tab_mut();
    if cmd.len() > ASYNC_IMPORT_LEN {
        let tab_id = tab.id.clone();
        state.status_message = Some(format!("Parsing {} command…", human_size(cmd.len())));
        state.importing = true;
        return parse_command_off_thread(tab_id, cmd, parse);
    }
    let (status, reads) = import_into(tab, parse(&cmd), cmd.len());
    state.status_message = Some(status);
    reads
}

/// Load a parsed command into `tab` as one undoable step, body included.
/// Returns the status line and the reads of the files the command attaches.
fn import_into(
    tab: &mut RequestTabState,
    parsed: curl::ParsedCurl,
    cmd_len: usize,
) -> (String, Task<Message>) {
    tab.checkpoint(Keeps::Body);
    tab.last_edit = None;
    if parsed.url.is_some() || parsed.body.is_some() {
        // The command replaces the body a running format started from.
        tab.jobs.cancel(JobKind::Format);
    }
    let Applied { notes, uploads } = apply_parsed_command(tab, parsed, cmd_len);
    show_rows_in_bulk_editors(tab);
    (import_status(&notes), read_uploads(&tab.id, uploads))
}

/// Parse a command on the blocking pool, then apply it via
/// `ImportCommandParsed`. Used for large URL-bar pastes and always for the
/// clipboard/file import path, whose bytes never enter a text widget.
fn parse_command_off_thread(
    tab_id: String,
    cmd: String,
    parse: fn(&str) -> curl::ParsedCurl,
) -> Task<Message> {
    Task::perform(parse_off_thread(tab_id, cmd, parse), Message::Request)
}

async fn parse_off_thread(
    tab_id: String,
    cmd: String,
    parse: fn(&str) -> curl::ParsedCurl,
) -> RequestMsg {
    let cmd_len = cmd.len();
    match tokio::task::spawn_blocking(move || parse(&cmd)).await {
        Ok(parsed) => RequestMsg::ImportCommandParsed {
            tab_id,
            parsed,
            cmd_len,
        },
        Err(e) => RequestMsg::ImportCommandFailed(e.to_string()),
    }
}

/// Apply command text obtained without a text widget (clipboard/file import)
/// to tab `tab_id`. Unrecognized text is reported, never stored: only
/// commands produce tabs.
fn import_pasted_text(state: &mut AppState, tab_id: String, text: String) -> Task<Message> {
    let parse: fn(&str) -> curl::ParsedCurl = match classify_pasted_command(&text) {
        PastedCommand::Curl => curl::parse,
        PastedCommand::Httpie => httpie::parse,
        PastedCommand::Other => {
            state.importing = false;
            state.status_message =
                Some("That isn't a curl or HTTPie command — nothing imported.".to_owned());
            return Task::none();
        }
    };
    state.status_message = Some(format!("Parsing {} command…", human_size(text.len())));
    parse_command_off_thread(tab_id, text, parse)
}

/// Stat a file for upload. Only its path and size are kept; the bytes
/// stream from disk at send time, so a 100 GB file attaches as cheaply
/// as a small one and never enters autosave or history.
async fn read_upload(path: &Path) -> Result<PickedFile, String> {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("{name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name}: not a file"));
    }
    Ok(PickedFile {
        name,
        path: path.display().to_string(),
        size: meta.len(),
    })
}

/// One read per file a command attaches, each landing through
/// `FormFieldFilePicked`.
fn read_uploads(tab_id: &str, uploads: Vec<PendingUpload>) -> Task<Message> {
    Task::batch(uploads.into_iter().map(
        |PendingUpload {
             field_id,
             written,
             path,
         }| {
            let tab_id = tab_id.to_owned();
            Task::perform(async move { read_upload(&path).await }, move |file| {
                Message::Request(RequestMsg::FormFieldFilePicked {
                    tab_id,
                    field_id,
                    pasted_path: Some(written),
                    file,
                })
            })
        },
    ))
}

/// Land a file read for form field `field_id`. A file a pasted command named
/// is announced with its size, so a snippet can't attach one unnoticed.
fn attach_upload(
    state: &mut AppState,
    tab_id: &str,
    field_id: &str,
    pasted_path: Option<String>,
    file: Result<PickedFile, String>,
) {
    let Some(tab) = state.tabs.get_mut(tab_id) else {
        return;
    };
    let Some(index) = tab.form_fields.iter().position(|f| f.id == field_id) else {
        return;
    };
    if file.is_ok() && pasted_path.is_none() {
        tab.checkpoint(Keeps::Form);
        tab.last_edit = None;
    }
    let field = &mut tab.form_fields[index];
    let note = match (file, pasted_path) {
        (Ok(file), None) => {
            field.mime_type = guess_mime(&file.name);
            field.file_name = Some(file.name);
            field.file_data = None;
            field.file_path = Some(file.path);
            field.file_size = Some(file.size);
            tab.modified = true;
            return;
        }
        (Err(reason), None) => {
            state.status_message = Some(reason);
            return;
        }
        (Ok(file), Some(path)) => {
            let note = format!("Attached {path} ({}).", human_size(file.size()));
            field.file_data = None;
            field.file_path = Some(file.path);
            field.file_size = Some(file.size);
            tab.modified = true;
            note
        }
        (Err(reason), Some(_)) => format!("Field {}: {reason}. Pick the file again.", field.key),
    };
    // A command's files land one by one after its import status: add to it.
    state.status_message = Some(match state.status_message.take() {
        Some(status) => format!("{status} {note}"),
        None => note,
    });
}

/// Whether a paste skips the URL bar: commands go to the importer with their
/// newlines intact, and anything huge is too big for a single-line input.
fn paste_bypasses_url_bar(text: &str) -> bool {
    text.len() > URL_GUARD_LEN || classify_pasted_command(text) != PastedCommand::Other
}

/// Status line for a finished import: anything that could not be carried
/// over is worth reading before sending.
fn import_status(notes: &[String]) -> String {
    if notes.is_empty() {
        "Command imported.".to_owned()
    } else {
        format!("Command imported. {}", notes.join(" "))
    }
}

/// What applying a command leaves to do.
struct Applied {
    /// What didn't make it across, phrased for the user.
    notes: Vec<String>,
    uploads: Vec<PendingUpload>,
}

/// A file a `-F field=@path` attaches, read after the command is applied.
struct PendingUpload {
    field_id: String,
    /// The path as the command wrote it.
    written: String,
    path: PathBuf,
}

/// Load a parsed command into `tab`.
///
/// A command with a URL describes a whole request, so it replaces the tab's
/// request rather than merging into it: an old method, body, headers or auth
/// must not ride along with the new URL. A command without one is still
/// being typed, and only what it does hold is applied.
fn apply_parsed_command(
    tab: &mut RequestTabState,
    parsed: curl::ParsedCurl,
    cmd_len: usize,
) -> Applied {
    use crate::domain::request::{AuthType, HttpMethod, KeyValue};
    use crate::message::RequestTab;
    use crate::state::tabs::make_nyawit_editor;

    let curl::ParsedCurl {
        method,
        url,
        header: mut headers,
        body,
        cookies,
        form,
        binary_file,
        auth: curl_auth,
        mut notes,
    } = parsed;

    // A paste that parses to no URL must not linger in the URL bar: a
    // multi-MB command would sit in the single-line input and freeze layout
    // every frame.
    if url.is_none() && cmd_len > PASTE_GUARD_LEN {
        tab.set_url(String::new());
        tab.modified = true;
    }

    if let Some(url) = url {
        tab.set_url(url);
        tab.method = HttpMethod::Get;
        tab.params = sync_params_from_url(&tab.url, &[]);
        tab.headers.clear();
        tab.body_type = BodyType::None;
        tab.body_editor = make_nyawit_editor("", "json");
        tab.graphql_variables_editor = make_nyawit_editor("", "json");
        tab.form_fields.clear();
        tab.binary_body = Default::default();
        tab.form_viewers.clear();
        tab.auth_type = AuthType::None;
        tab.cookie_string.clear();
    }
    if let Some(method) = method {
        match method.parse() {
            Ok(m) => tab.method = m,
            Err(_) => notes.push(format!(
                "Nyawit API can't send {method} requests, so this one is {}.",
                tab.method.as_str()
            )),
        }
    }

    let has_auth = apply_auth(tab, &mut headers, &cookies, curl_auth);

    let content_type = headers.get("content-type").map(str::to_ascii_lowercase);
    if !headers.is_empty() {
        tab.headers = headers
            .into_iter()
            .map(|(key, value)| KeyValue {
                id: uuid::Uuid::new_v4().to_string(),
                key,
                value,
                enabled: true,
            })
            .collect();
    }

    let has_body = body.is_some();
    if let Some(body) = body {
        let is_json = content_type
            .as_deref()
            .is_some_and(|ct| ct.contains("json"))
            || nyawit_core::text::is_json_document(&body);
        let (body_type, syntax) = if is_json {
            (BodyType::Raw(RawBodyType::Json), "json")
        } else {
            (BodyType::Raw(RawBodyType::Text), "txt")
        };
        tab.body_type = body_type;
        tab.body_editor = make_nyawit_editor(&body, syntax);
    }

    if let Some(file) = binary_file {
        tab.body_type = BodyType::Binary;
        tab.binary_body.file_name = Some(file);
        tab.binary_body.data = None;
        content_type.clone_into(&mut tab.binary_body.mime_type);
    }

    let mut uploads = Vec::new();
    if !form.is_empty() {
        tab.body_type = BodyType::FormData;
        // Fresh rows, fresh ids: any expanded viewers point at dead rows.
        tab.form_viewers.clear();
        tab.form_fields = form
            .into_iter()
            .map(|f| form_field_from_command(f, &mut notes, &mut uploads))
            .collect();
    }

    let focus = if has_body || !tab.form_fields.is_empty() || tab.body_type == BodyType::Binary {
        Some(RequestTab::Body)
    } else if has_auth {
        Some(RequestTab::Auth)
    } else if !tab.params.is_empty() {
        Some(RequestTab::Params)
    } else if !tab.headers.is_empty() {
        Some(RequestTab::Headers)
    } else {
        None
    };
    if let Some(focus) = focus {
        tab.active_request_tab = focus;
    }
    tab.modified = true;
    Applied { notes, uploads }
}

/// Move a recognized `Authorization` header, a challenge/signing
/// scheme (`--digest`/`--ntlm`/`--aws-sigv4`) and the command's cookies
/// into the auth tab. Returns whether auth was taken.
fn apply_auth(
    tab: &mut RequestTabState,
    headers: &mut curl::Headers,
    cookies: &[(String, String)],
    curl_auth: Option<curl::CurlAuth>,
) -> bool {
    use crate::domain::request::AuthType;

    if let Some(curl_auth) = curl_auth {
        match curl_auth {
            curl::CurlAuth::Digest { user, pass } => {
                tab.auth_type = AuthType::Digest;
                tab.digest_user = user;
                tab.digest_pass = pass;
            }
            curl::CurlAuth::Ntlm { user, pass, domain } => {
                tab.auth_type = AuthType::Ntlm;
                tab.ntlm_user = user;
                tab.ntlm_pass = pass;
                tab.ntlm_domain = domain;
            }
            curl::CurlAuth::AwsV4 {
                access_key_id,
                secret_access_key,
                region,
                service,
            } => {
                tab.auth_type = AuthType::AwsV4;
                tab.aws_access_key_id = access_key_id;
                tab.aws_secret_access_key = secret_access_key;
                tab.aws_region = region;
                tab.aws_service = service;
            }
        }
        if !cookies.is_empty() {
            let cookie_string = cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            headers.push("Cookie", cookie_string);
        }
        return true;
    }

    let auth = headers.get("authorization").and_then(detect_auth);
    let has_auth = auth.is_some();
    if let Some(auth) = auth {
        headers.remove("authorization");
        match auth {
            DetectedAuth::Bearer(token) => {
                tab.auth_type = AuthType::Bearer;
                tab.bearer_token = token;
            }
            DetectedAuth::Basic { user, pass } => {
                tab.auth_type = AuthType::Basic;
                tab.basic_user = user;
                tab.basic_pass = pass;
            }
        }
    }

    if !cookies.is_empty() {
        let cookie_string = cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if has_auth {
            // Auth is taken, and cookie auth is the only other place the app
            // sends cookies from: a Cookie header keeps them on the wire.
            headers.push("Cookie", cookie_string);
        } else {
            tab.auth_type = AuthType::Cookie;
            tab.cookie_string = cookie_string;
        }
    }
    has_auth
}

#[derive(Debug, PartialEq, Eq)]
enum DetectedAuth {
    Bearer(String),
    Basic { user: String, pass: String },
}

/// Recognize an `Authorization` value the auth tab can represent. Anything
/// else (other schemes, `Basic {{token}}` that isn't base64) stays a header.
fn detect_auth(value: &str) -> Option<DetectedAuth> {
    let (scheme, credentials) = value.trim().split_once(' ')?;
    let credentials = credentials.trim();
    if credentials.is_empty() {
        return None;
    }
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(DetectedAuth::Bearer(credentials.to_owned()));
    }
    if scheme.eq_ignore_ascii_case("basic") {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(credentials)
            .ok()?;
        let decoded = String::from_utf8(decoded).ok()?;
        let (user, pass) = decoded.split_once(':').unwrap_or((&decoded, ""));
        return Some(DetectedAuth::Basic {
            user: user.to_owned(),
            pass: pass.to_owned(),
        });
    }
    None
}

/// A form row for one `-F` field. A file field is applied with its file still
/// to read: queued in `uploads` when the path is absolute or `~/`, noted
/// otherwise, since a relative path was relative to a shell we never saw.
fn form_field_from_command(
    f: curl::CurlForm,
    notes: &mut Vec<String>,
    uploads: &mut Vec<PendingUpload>,
) -> crate::domain::request::FormField {
    use crate::domain::request::{FormField, FormFieldType};

    let mut field = FormField {
        id: uuid::Uuid::new_v4().to_string(),
        key: f.key,
        value: String::new(),
        field_type: FormFieldType::Text,
        enabled: true,
        file_name: None,
        file_data: None,
        file_path: None,
        file_size: None,
        mime_type: f.content_type,
    };
    if !f.is_file {
        field.value = f.value;
        return field;
    }

    let path = expand_home(&f.value);
    let name = path
        .file_name()
        .map_or_else(|| f.value.clone(), |n| n.to_string_lossy().into_owned());
    field.field_type = FormFieldType::File;
    if field.mime_type.is_none() {
        field.mime_type = guess_mime(&name);
    }
    field.file_name = Some(name);
    if path.is_absolute() {
        uploads.push(PendingUpload {
            field_id: field.id.clone(),
            written: f.value,
            path,
        });
    } else {
        notes.push(format!(
            "Field {}: {} is a relative path; pick the file again.",
            field.key, f.value
        ));
    }
    field
}

fn expand_home(path: &str) -> std::path::PathBuf {
    match path.strip_prefix("~/").zip(dirs::home_dir()) {
        Some((rest, home)) => home.join(rest),
        None => std::path::PathBuf::from(path),
    }
}

/// Best-effort Content-Type from a file extension for multipart uploads.
fn guess_mime(name: &str) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let m = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "xml" => "application/xml",
        "csv" => "text/csv",
        "txt" | "log" => "text/plain",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "doc" => "application/msword",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "ppt" => "application/vnd.ms-powerpoint",
        _ => return None,
    };
    Some(m.to_owned())
}

#[cfg(test)]
mod close_tab_tests {
    use super::*;
    use crate::test_support::TempDir;

    /// Tabs A, B and a modified C.
    fn three_tabs(dir: &TempDir) -> (AppState, Vec<String>) {
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.new_tab();
        state.tabs.new_tab();
        state.tabs.tabs[2].modified = true;
        let ids = ids(&state);
        (state, ids)
    }

    fn ids(state: &AppState) -> Vec<String> {
        state.tabs.tabs.iter().map(|t| t.id.clone()).collect()
    }

    #[test]
    fn closes_wait_for_the_discard_answer_and_then_close_the_asked_tab() {
        let dir = TempDir::new("close-confirm");
        let (mut state, before) = three_tabs(&dir);
        let _ = handle(&mut state, RequestMsg::CloseTab(before[2].clone()));
        assert_eq!(state.close_confirm_tab.as_deref(), Some(before[2].as_str()));
        assert!(state.modal_open(), "the question is a modal: app keys stop");
        state.tabs.switch_to(0);
        let _ = handle(&mut state, RequestMsg::CloseCurrentTab);
        let _ = handle(&mut state, RequestMsg::CloseTab(before[1].clone()));
        assert_eq!(ids(&state), before, "nothing closes under the question");
        let _ = handle(&mut state, RequestMsg::ConfirmCloseTab);
        assert_eq!(ids(&state), before[..2]);
        assert_eq!(state.tabs.active_tab().id, before[0]);
        let _ = handle(&mut state, RequestMsg::ConfirmCloseTab);
        assert_eq!(
            ids(&state),
            before[..2],
            "a second confirm has nothing to close"
        );
    }

    #[test]
    fn batch_close_prompts_each_dirty_tab_in_turn() {
        // Postman's prompt, walked over every dirty tab a batch
        // close (Bruno's Close All) picks: clean tabs close at once,
        // dirty ones ask one by one, Cancel stops the batch.
        let dir = TempDir::new("batch-close");
        let (mut state, before) = three_tabs(&dir);
        state.tabs.tabs[1].modified = true;
        let _ = handle(&mut state, RequestMsg::CloseAllTabs);
        assert_eq!(
            ids(&state),
            before[1..],
            "the clean tab closed, both dirty tabs wait"
        );
        assert_eq!(state.close_confirm_tab.as_deref(), Some(before[1].as_str()));
        let _ = handle(&mut state, RequestMsg::ConfirmCloseTab);
        assert_eq!(ids(&state), before[2..]);
        assert_eq!(
            state.close_confirm_tab.as_deref(),
            Some(before[2].as_str()),
            "the prompt walks to the next dirty tab"
        );
        let _ = handle(&mut state, RequestMsg::CancelCloseTab);
        assert_eq!(ids(&state), before[2..], "cancel keeps the rest open");
        assert!(state.close_confirm_tab.is_none());
        assert!(state.close_confirm_queue.is_empty());
    }

    #[test]
    fn binary_clear_removes_mime_and_tus_with_the_file() {
        let dir = TempDir::new("binary-clear");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let tab = state.tabs.active_tab_mut();
        tab.body_file_path = "/tmp/a.bin".into();
        tab.body_file_name = "a.bin".into();
        tab.body_file_mime = "application/octet-stream".into();
        tab.body_file_tus = true;
        let _ = handle(&mut state, RequestMsg::BinaryClear);
        let tab = state.tabs.active_tab();
        assert!(tab.body_file_path.is_empty());
        assert!(
            tab.body_file_mime.is_empty(),
            "mime describes the removed file"
        );
        assert!(!tab.body_file_tus, "tus describes the removed file");
    }

    #[test]
    fn ctrl_slash_outside_a_code_editor_comments_nothing() {
        let dir = TempDir::new("comment-unfocused");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let tab = state.tabs.active_tab_mut();
        tab.active_request_tab = crate::message::RequestTab::Body;
        tab.body_editor = crate::state::tabs::make_nyawit_editor("{\"a\": 1}", "json");
        let _ = handle(&mut state, RequestMsg::CommentToggle);
        let tab = state.tabs.active_tab();
        assert_eq!(
            tab.body_editor.content(),
            "{\"a\": 1}",
            "focus is in the URL bar, not the body"
        );
        assert!(!tab.modified);
    }

    #[test]
    fn new_tab_from_start_reveals_single_tab_without_duplicating() {
        let dir = TempDir::new("new-tab-from-start");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        assert!(state.tabs.shows_start());
        let focus = handle(&mut state, RequestMsg::NewTab);
        assert!(focus.units() > 0, "the URL bar is focused");
        assert!(!state.tabs.shows_start());
        assert_eq!(
            state.tabs.tabs.len(),
            1,
            "reveals the single startup tab instead of creating two"
        );
        let _ = handle(&mut state, RequestMsg::NewTab);
        assert_eq!(
            state.tabs.tabs.len(),
            2,
            "a subsequent NewTab opens a second tab"
        );
    }

    #[test]
    fn a_new_tab_opens_with_the_focus_in_its_url_bar() {
        let dir = TempDir::new("new-tab-focus");
        let (mut state, before) = three_tabs(&dir);
        let focus = handle(&mut state, RequestMsg::NewTab);
        assert!(focus.units() > 0, "the URL bar is focused");
        let tab = state.tabs.active_tab();
        assert!(!before.contains(&tab.id), "the new tab is the active one");
        assert!(tab.revealed && !tab.body_editor.has_keyboard_focus());
    }

    #[test]
    fn a_restart_does_not_save_pending_edits() {
        // Neither the session autosave nor save-on-exit writes request
        // files: an edit that was never saved with Ctrl+S is not
        // written to any request file. The session snapshot restores
        // the tab with its pending edit, still marked unsaved, as in
        // Bruno.
        let dir = TempDir::new("close-after-restart");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let edit = Message::Request(RequestMsg::UrlChanged("https://typed.test".into()));
        let _ = crate::app::update::update(&mut state, edit);
        assert!(state.tabs.active_tab().modified, "the edit is pending");
        crate::app::session::save_before_exit(&mut state);
        drop(state);
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(state.tabs.active_tab().url, "https://typed.test");
        assert!(
            state.tabs.active_tab().modified,
            "restored from the session, still unsaved"
        );
        let _ = handle(&mut state, RequestMsg::CloseCurrentTab);
        assert!(
            state.close_confirm_tab.is_some(),
            "closing asks about the pending edit"
        );
    }

    #[test]
    fn a_double_click_on_close_closes_one_tab() {
        let dir = TempDir::new("close-twice");
        let (mut state, before) = three_tabs(&dir);
        for _ in 0..2 {
            let _ = handle(&mut state, RequestMsg::CloseTab(before[1].clone()));
        }
        assert_eq!(ids(&state), [before[0].clone(), before[2].clone()]);
    }
}

#[cfg(test)]
mod format_race_tests {
    use super::*;
    use crate::message::{AppMsg, FormatTarget};
    use crate::test_support::TempDir;

    #[test]
    fn typing_after_format_drops_the_formatted_body() {
        let dir = TempDir::new("format-race");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.active_tab_mut().body_editor =
            crate::state::tabs::make_nyawit_editor("{\"a\":1}", "json");
        let tab_id = state.tabs.active_tab().id.clone();
        let _ = handle(&mut state, RequestMsg::FormatBody);
        let _ = handle(
            &mut state,
            RequestMsg::BodyEdited(crate::ui::widgets::nyawit_editor::Msg::Paste(
                "x".to_owned(),
            )),
        );
        let typed = state.tabs.active_tab().body_editor.content();
        let formatted = AppMsg::Formatted {
            generation: 1,
            tab_id,
            target: FormatTarget::RequestBody,
            text: "{\n  \"a\": 1\n}".to_owned(),
        };
        let _ = crate::app::update::update(&mut state, Message::App(formatted));
        assert_eq!(
            state.tabs.active_tab().body_editor.content(),
            typed,
            "the edit wins"
        );
    }

    /// A command pasted, or an import undone, while Format runs replaces the
    /// body the format started from: the late result must not land on the
    /// new one.
    #[test]
    fn a_body_replaced_while_formatting_keeps_its_new_text() {
        let dir = TempDir::new("format-race-import");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let tab_id = state.tabs.active_tab().id.clone();
        let formatted = |generation| {
            Message::App(AppMsg::Formatted {
                generation,
                tab_id: tab_id.clone(),
                target: FormatTarget::RequestBody,
                text: "{\n  \"old\": 1\n}".to_owned(),
            })
        };
        state.tabs.active_tab_mut().body_editor =
            crate::state::tabs::make_nyawit_editor("{\"old\":1}", "json");

        let _ = handle(&mut state, RequestMsg::FormatBody);
        let _ = handle(
            &mut state,
            RequestMsg::ImportCurl("curl https://x.io -d '{\"new\":2}'".into()),
        );
        let _ = crate::app::update::update(&mut state, formatted(1));
        assert_eq!(
            state.tabs.active_tab().body_editor.content(),
            "{\"new\":2}",
            "an import"
        );

        let _ = handle(&mut state, RequestMsg::FormatBody);
        let _ = handle(&mut state, RequestMsg::Undo);
        let _ = crate::app::update::update(&mut state, formatted(3));
        assert_eq!(
            state.tabs.active_tab().body_editor.content(),
            "{\"old\":1}",
            "an undo"
        );
    }
}

#[cfg(test)]
mod stale_row_tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn a_message_for_a_removed_row_never_lands_on_another() {
        let dir = TempDir::new("stale-rows");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        for _ in 0..2 {
            let _ = handle(&mut state, RequestMsg::HeaderAdded);
            let _ = handle(&mut state, RequestMsg::ParamAdded);
        }
        let tab = state.tabs.active_tab();
        let (header, param) = (tab.headers[0].id.clone(), tab.params[0].id.clone());
        for _ in 0..2 {
            let _ = handle(&mut state, RequestMsg::HeaderRemoved(header.clone()));
            let _ = handle(&mut state, RequestMsg::ParamRemoved(param.clone()));
        }
        for msg in [
            RequestMsg::HeaderToggled(header.clone()),
            RequestMsg::HeaderKeyChanged(header.clone(), "k".into()),
            RequestMsg::HeaderValueChanged(header, "v".into()),
            RequestMsg::ParamToggled(param.clone()),
            RequestMsg::ParamKeyChanged(param.clone(), "k".into()),
            RequestMsg::ParamValueChanged(param, "v".into()),
        ] {
            let _ = handle(&mut state, msg);
        }
        let tab = state.tabs.active_tab();
        assert_eq!(
            (tab.headers.len(), tab.params.len()),
            (1, 1),
            "the double remove took one row each"
        );
        let untouched = |r: &crate::domain::request::KeyValue| {
            r.enabled && r.key.is_empty() && r.value.is_empty()
        };
        assert!(
            untouched(&tab.headers[0]) && untouched(&tab.params[0]),
            "the next row was left alone"
        );
    }

    #[test]
    fn a_message_for_a_removed_form_row_never_lands_on_another() {
        use crate::domain::request::FormFieldType;
        let dir = TempDir::new("stale-form-rows");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        for _ in 0..2 {
            let _ = handle(&mut state, RequestMsg::FormFieldAdded);
        }
        let first = state.tabs.active_tab().form_fields[0].id.clone();
        for _ in 0..2 {
            let _ = handle(&mut state, RequestMsg::FormFieldRemoved(first.clone()));
        }
        for msg in [
            RequestMsg::FormFieldKeyChanged(first.clone(), "k".into()),
            RequestMsg::FormFieldValueChanged(first.clone(), "v".into()),
            RequestMsg::FormFieldTypeToggled(first),
        ] {
            let _ = handle(&mut state, msg);
        }
        let fields = &state.tabs.active_tab().form_fields;
        assert_eq!(fields.len(), 1, "the double remove took one row");
        let next = &fields[0];
        assert!(
            next.key.is_empty() && next.value.is_empty() && next.field_type == FormFieldType::Text
        );
    }
}

#[cfg(test)]
mod append_tests {
    use super::*;
    use crate::message::KvField;
    use crate::test_support::TempDir;

    /// Types `text` into a table's placeholder `field` the way the cells
    /// see it: the first key appends a row, the rest edit that row.
    fn type_into_placeholder(
        state: &mut AppState,
        text: &str,
        append: fn(KvField, String) -> RequestMsg,
        edit: fn(String, String) -> RequestMsg,
        rows: fn(&RequestTabState) -> &[crate::domain::request::KeyValue],
        field: KvField,
    ) {
        let mut typed = String::new();
        for (i, c) in text.chars().enumerate() {
            typed.push(c);
            if i == 0 {
                let focus = handle(state, append(field, typed.clone()));
                assert!(focus.units() > 0, "the append moves the focus");
            } else {
                let id = rows(state.tabs.active_tab()).last().unwrap().id.clone();
                let _ = handle(state, edit(id, typed.clone()));
            }
        }
    }

    #[test]
    fn typing_into_the_placeholder_builds_one_row_and_follows_it() {
        let dir = TempDir::new("kv-append");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        type_into_placeholder(
            &mut state,
            "abc",
            RequestMsg::ParamAppended,
            RequestMsg::ParamKeyChanged,
            |t| &t.params,
            KvField::Key,
        );
        type_into_placeholder(
            &mut state,
            "xyz",
            RequestMsg::HeaderAppended,
            RequestMsg::HeaderValueChanged,
            |t| &t.headers,
            KvField::Value,
        );
        let tab = state.tabs.active_tab();
        assert_eq!(tab.params.len(), 1);
        assert_eq!(tab.params[0].key, "abc");
        assert_eq!(tab.headers.len(), 1);
        assert_eq!(tab.headers[0].value, "xyz");
        assert!(tab.url.ends_with("?abc"), "the URL follows: {}", tab.url);
    }
}

#[cfg(test)]
mod tab_routing_tests {
    use super::*;
    use crate::test_support::TempDir;

    /// The messages `task` ends with, as the runtime would deliver them with
    /// `clipboard` on the clipboard.
    fn with_clipboard(task: Task<Message>, clipboard: &str) -> Vec<Message> {
        use futures_util::StreamExt;
        use iced_runtime::{Action, clipboard::Action as Clipboard};
        let Some(stream) = iced_runtime::task::into_stream(task) else {
            return Vec::new();
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(
                stream
                    .filter_map(|action| async move {
                        match action {
                            Action::Output(message) => Some(message),
                            Action::Clipboard(Clipboard::Read { channel, .. }) => {
                                let _ = channel.send(Some(clipboard.to_owned()));
                                None
                            }
                            _ => None,
                        }
                    })
                    .collect(),
            )
    }

    fn deliver(state: &mut AppState, messages: Vec<Message>) {
        for message in messages {
            let next = crate::app::update::update(state, message);
            crate::app::settle(state, next);
        }
    }

    #[test]
    fn a_clipboard_import_lands_in_the_tab_it_was_asked_from() {
        let dir = TempDir::new("import-clipboard-tab");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let read = handle(&mut state, RequestMsg::ImportFromClipboard);
        state.tabs.new_tab();
        deliver(
            &mut state,
            with_clipboard(read, "curl https://imported.test/a"),
        );
        assert_eq!(state.tabs.tabs[0].url, "https://imported.test/a");
        assert!(state.tabs.active_tab().url.is_empty());
    }

    #[test]
    fn a_file_import_lands_in_the_tab_it_was_asked_from_or_nowhere() {
        let dir = TempDir::new("import-file-tab");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let origin = state.tabs.active_tab().id.clone();
        state.tabs.new_tab();
        let ready = |tab_id: &str| RequestMsg::ImportFileReady {
            tab_id: tab_id.to_owned(),
            file: Some(("cmd.sh".into(), Ok(b"curl https://file.test".to_vec()))),
        };
        let parse = handle(&mut state, ready(&origin));
        crate::app::settle(&mut state, parse);
        assert_eq!(state.tabs.tabs[0].url, "https://file.test");
        assert!(state.tabs.active_tab().url.is_empty());

        state.tabs.close(&origin);
        let parse = handle(&mut state, ready(&origin));
        crate::app::settle(&mut state, parse);
        assert!(
            state.tabs.active_tab().url.is_empty(),
            "a closed tab's import lands nowhere"
        );
    }

    fn ctrl_v() -> crate::ui::widgets::nyawit_editor::Msg {
        crate::ui::widgets::nyawit_editor::Msg::Paste(String::new())
    }

    fn ctrl_v_nyawit() -> crate::ui::widgets::nyawit_editor::Msg {
        ctrl_v()
    }

    #[test]
    fn a_paste_lands_in_the_tab_it_was_made_in_after_a_switch() {
        type Editor = (fn() -> RequestMsg, fn(&RequestTabState) -> String);
        let editors: [Editor; 4] = [
            (
                || RequestMsg::BodyEdited(ctrl_v()),
                |t| t.body_editor.content(),
            ),
            (
                || RequestMsg::GraphQLVariablesEdited(ctrl_v()),
                |t| t.graphql_variables_editor.content(),
            ),
            (
                || RequestMsg::PreRequestScriptEdited(ctrl_v_nyawit()),
                |t| t.pre_request_editor.content(),
            ),
            (
                || RequestMsg::TestScriptEdited(ctrl_v_nyawit()),
                |t| t.test_editor.content(),
            ),
        ];
        let dir = TempDir::new("paste-tab");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.new_tab();
        for (edited, text) in editors {
            state.tabs.switch_to(0);
            let read = handle(&mut state, edited());
            state.tabs.switch_to(1);
            deliver(&mut state, with_clipboard(read, "pasted"));
            assert_eq!(text(&state.tabs.tabs[0]), "pasted");
            assert!(!text(&state.tabs.tabs[1]).contains("pasted"));
        }
    }

    #[test]
    fn a_paste_into_an_expanded_form_value_lands_in_its_tab() {
        let dir = TempDir::new("paste-form-tab");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let _ = handle(&mut state, RequestMsg::FormFieldAdded);
        let id = state.tabs.active_tab().form_fields[0].id.clone();
        let _ = handle(
            &mut state,
            RequestMsg::FormFieldValueChanged(id.clone(), "line 1\nline 2".into()),
        );
        let _ = handle(&mut state, RequestMsg::FormValueExpandToggled(id.clone()));
        let read = handle(&mut state, RequestMsg::FormValueEdited(id, ctrl_v()));
        state.tabs.new_tab();
        deliver(&mut state, with_clipboard(read, "pasted"));
        assert!(state.tabs.tabs[0].form_fields[0].value.contains("pasted"));
    }
}

#[cfg(test)]
mod bulk_edit_tests {
    use super::*;
    use crate::test_support::TempDir;
    use iced::widget::text_editor::{Action, Edit, Motion};

    #[test]
    fn params_bulk_edit_keeps_a_value_holding_a_line_break() {
        let dir = TempDir::new("bulk-line-break");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let url = "https://x.test/?q=a%0Ab&flag";
        let _ = handle(&mut state, RequestMsg::UrlChanged(url.into()));
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        assert_eq!(
            state.tabs.active_tab().url,
            url,
            "opening and closing changes nothing"
        );

        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        for action in [
            Action::Move(Motion::DocumentEnd),
            Action::Edit(Edit::Insert('1')),
        ] {
            let _ = handle(&mut state, RequestMsg::ParamsBulkEdited(action));
        }
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        assert_eq!(
            state.tabs.active_tab().url,
            "https://x.test/?q=a%0Ab&flag=1",
            "an edit on another line"
        );
    }

    fn bulk_text(bulk: Option<&iced::widget::text_editor::Content>) -> String {
        bulk.map_or_else(String::new, iced::widget::text_editor::Content::text)
    }

    #[test]
    fn a_url_edit_shows_in_an_open_params_bulk_editor() {
        let dir = TempDir::new("bulk-url-edit");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let _ = handle(
            &mut state,
            RequestMsg::UrlChanged("https://x.test/?q=a".into()),
        );
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        let _ = handle(
            &mut state,
            RequestMsg::UrlChanged("https://x.test/?q=a&page=2".into()),
        );
        assert_eq!(
            bulk_text(state.tabs.active_tab().params_bulk.as_ref()),
            "q: a\npage: 2"
        );
        let _ = handle(
            &mut state,
            RequestMsg::ParamsBulkEdited(Action::Move(Motion::DocumentEnd)),
        );
        let _ = handle(
            &mut state,
            RequestMsg::ParamsBulkEdited(Action::Edit(Edit::Insert('0'))),
        );
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        assert_eq!(state.tabs.active_tab().url, "https://x.test/?q=a&page=20");
    }

    #[test]
    fn a_pasted_command_shows_in_open_bulk_editors() {
        let dir = TempDir::new("bulk-import");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let _ = handle(&mut state, RequestMsg::HeaderAdded);
        let id = state.tabs.active_tab().headers[0].id.clone();
        let _ = handle(&mut state, RequestMsg::HeaderKeyChanged(id, "X-Old".into()));
        let _ = handle(&mut state, RequestMsg::HeadersBulkToggle);
        let _ = handle(&mut state, RequestMsg::ParamsBulkToggle);
        let _ = handle(
            &mut state,
            RequestMsg::ImportCurl("curl 'https://y.test/?a=1' -H 'X-New: 1'".into()),
        );
        let tab = state.tabs.active_tab();
        assert_eq!(
            (
                bulk_text(tab.headers_bulk.as_ref()).as_str(),
                bulk_text(tab.params_bulk.as_ref()).as_str()
            ),
            ("X-New: 1", "a: 1")
        );
        let _ = handle(
            &mut state,
            RequestMsg::HeadersBulkEdited(Action::Move(Motion::DocumentEnd)),
        );
        let _ = handle(
            &mut state,
            RequestMsg::HeadersBulkEdited(Action::Edit(Edit::Insert('0'))),
        );
        let _ = handle(&mut state, RequestMsg::HeadersBulkToggle);
        let headers: Vec<_> = state
            .tabs
            .active_tab()
            .headers
            .iter()
            .map(|h| (h.key.as_str(), h.value.as_str()))
            .collect();
        assert_eq!(headers, [("X-New", "10")]);
    }

    #[test]
    fn line_break_escapes_round_trip() {
        assert_eq!(escape_line_breaks("a\r\nb"), "a%0D%0Ab");
        assert_eq!(escape_line_breaks("100% %41"), "100% %41");
        for s in ["a\nb", "%0A", "%250a", "%%0D", "50%2", "%25\n", "é%"] {
            assert_eq!(unescape_line_breaks(&escape_line_breaks(s)), s);
        }
    }
}
