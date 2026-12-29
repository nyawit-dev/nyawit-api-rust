use crate::state::response_view::{ResponseView, Sent};
use iced::widget::text_editor;

use crate::ui::widgets::nyawit_editor::NyawitEditor;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::consts::{BODY_PASTE_LIMIT, VIEWER_PAGE_BYTES, VIEWER_PAGE_LINES};
#[cfg(test)]
use crate::domain::request::RawBodyType;
use crate::domain::{
    collection::SavedRequest,
    request::{ApiKeyLocation, AuthType, BinaryBody, BodyType, FormField, HttpMethod, KeyValue},
    response::HttpResponse,
};
use crate::jobs::{JobKind, JobManager};

mod protocols;
pub use protocols::*;
/// A rich preview for a binary response body, populated asynchronously once
/// the response arrives (see `AppMsg::SpreadsheetPreviewReady`). `None` means
/// either the response isn't binary, the binary type has no richer preview,
/// or the preview hasn't finished parsing yet.
#[derive(Default)]
pub enum ResponsePreview {
    #[default]
    None,
    Spreadsheet(Result<crate::services::spreadsheet::ParsedSheet, String>),
}

/// One `test(name, condition)` call's outcome from a test script run.
#[derive(Debug, Clone)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    /// Why it failed, when the script said (an `expect` message).
    pub error: Option<String>,
}

/// A saved response example open read-only in its own tab, as Bruno
/// opens examples: the tab's request fields mirror the example's
/// request (so cURL export and Try see the same thing), `saved_as`
/// stays `None` so the request itself never resolves to this tab, and
/// the identity of the example it shows lives here.
pub struct ExampleTab {
    pub collection_id: String,
    pub request_id: String,
    /// The owning request's name, for the "Request / Example" breadcrumb.
    pub request_name: String,
    pub index: usize,
    pub example: crate::domain::collection::RequestExample,
    /// The right pane shows response headers instead of the body.
    pub show_headers: bool,
    /// The example request's body, read-only with syntax highlighting.
    pub request_body_editor: NyawitEditor,
    /// Bruno's inline Edit Example draft, while editing.
    pub edit: Option<ExampleEdit>,
}

/// The draft behind Bruno's inline Edit Example: name and description
/// over the request (method, URL, query, headers, body) and the
/// response (status, headers, body), saved or cancelled as a whole.
pub struct ExampleEdit {
    pub name: String,
    pub description_editor: text_editor::Content,
    pub method: HttpMethod,
    pub url: String,
    pub params: Vec<KeyValue>,
    pub headers: Vec<KeyValue>,
    pub body_type: BodyType,
    pub request_body_editor: NyawitEditor,
    pub status: u16,
    pub status_text: String,
    pub response_headers: Vec<KeyValue>,
    pub response_body_type: String,
    pub response_body_editor: NyawitEditor,
    /// The table currently in Bulk Edit, with its text.
    pub bulk: Option<(crate::message::ExampleKvSection, text_editor::Content)>,
}

impl ExampleEdit {
    fn new(example: &crate::domain::collection::RequestExample) -> Self {
        let request_syntax = body_syntax_for(example.request.body_type, &example.request.body);
        let response_syntax = if example.response.body_type == "json" {
            "json"
        } else {
            "txt"
        };
        Self {
            name: example.name.clone(),
            description_editor: text_editor::Content::with_text(&example.description),
            method: example.request.method.clone(),
            url: example.request.url.clone(),
            params: example.request.params.clone(),
            headers: example.request.headers.clone(),
            body_type: example.request.body_type,
            request_body_editor: NyawitEditor::new(&example.request.body, request_syntax, false),
            status: example.response.status,
            status_text: example.response.status_text.clone(),
            response_headers: example.response.headers.clone(),
            response_body_type: example.response.body_type.clone(),
            response_body_editor: NyawitEditor::new(
                &example_display(example).0,
                response_syntax,
                false,
            ),
            bulk: None,
        }
    }

    /// The draft as the example it saves to.
    pub fn into_example(self) -> crate::domain::collection::RequestExample {
        use crate::domain::collection::{ExampleRequest, ExampleResponse, RequestExample};
        let keep = |rows: Vec<KeyValue>| {
            rows.into_iter()
                .filter(|row| !row.key.trim().is_empty())
                .collect()
        };
        RequestExample {
            name: self.name.trim().to_owned(),
            description: self.description_editor.text(),
            request: ExampleRequest {
                method: self.method,
                url: self.url,
                headers: keep(self.headers),
                params: keep(self.params),
                body_type: self.body_type,
                body: self.request_body_editor.content(),
            },
            response: ExampleResponse {
                status: self.status,
                status_text: self.status_text,
                headers: keep(self.response_headers),
                body_type: self.response_body_type,
                body: self.response_body_editor.content(),
            },
        }
    }

    /// One table's rows, by section.
    pub fn rows_mut(&mut self, section: crate::message::ExampleKvSection) -> &mut Vec<KeyValue> {
        use crate::message::ExampleKvSection;
        match section {
            ExampleKvSection::Params => &mut self.params,
            ExampleKvSection::RequestHeaders => &mut self.headers,
            ExampleKvSection::ResponseHeaders => &mut self.response_headers,
        }
    }
}

impl ExampleTab {
    pub fn new(
        collection_id: String,
        request_id: String,
        request_name: String,
        index: usize,
        example: crate::domain::collection::RequestExample,
    ) -> Self {
        let syntax = body_syntax_for(example.request.body_type, &example.request.body);
        let request_body_editor = NyawitEditor::new(&example.request.body, syntax, true);
        Self {
            collection_id,
            request_id,
            request_name,
            index,
            example,
            show_headers: false,
            request_body_editor,
            edit: None,
        }
    }

    /// Enter Bruno's inline Edit Example with a fresh draft.
    pub fn begin_edit(&mut self) {
        self.edit = Some(ExampleEdit::new(&self.example));
    }

    /// Takes a fresh copy of the example (renamed, or shifted by a
    /// deletion before it). Returns whether the response half changed,
    /// so the caller rebuilds the viewer only then and a rename keeps
    /// the reader's scroll and selection.
    pub fn refresh(&mut self, example: crate::domain::collection::RequestExample) -> bool {
        let response_changed = self.example.response != example.response;
        if self.example.request.body != example.request.body
            || self.example.request.body_type != example.request.body_type
        {
            let syntax = body_syntax_for(example.request.body_type, &example.request.body);
            self.request_body_editor = NyawitEditor::new(&example.request.body, syntax, true);
        }
        self.example = example;
        response_changed
    }
}

/// What an example tab's response viewer shows: the body pretty-printed
/// when it is JSON (declared or sniffed), else verbatim, and whether it
/// highlights as JSON.
pub fn example_display(example: &crate::domain::collection::RequestExample) -> (String, bool) {
    let body = &example.response.body;
    if let Some(pretty) = crate::services::format::pretty_json(body, false) {
        return (pretty, true);
    }
    (body.clone(), example.response.body_type == "json")
}

/// What the device flow shows the person while it polls (RFC 8628
/// §3.3): the code to type and where. The `device_code` credential
/// itself never lands here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthDevicePrompt {
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
}

pub struct RequestTabState {
    pub id: String,
    pub title: String,
    pub method: HttpMethod,
    pub url: String,
    /// Live content of the URL bar. The bar is a multi-line editor
    /// constrained to one line (see `RequestMsg::UrlEdited`): unlike the old
    /// single-line input it never shapes megabytes on paste, because huge
    /// pastes are routed to import before they can land. `url` stays the
    /// canonical value — every writer goes through `set_url` so the two can
    /// never disagree.
    pub url_editor: text_editor::Content,
    pub headers: Vec<KeyValue>,
    pub params: Vec<KeyValue>,
    pub body_type: BodyType,
    pub body_editor: NyawitEditor,
    /// GraphQL variables pane. Holds JSON text; only sent when `body_type` is
    /// `GraphQL` (the query lives in `body_editor`).
    pub graphql_variables_editor: NyawitEditor,
    /// The schema fetched from this tab's GraphQL endpoint (runtime
    /// only, never snapshotted), driving query completion.
    pub gql_schema: Option<crate::domain::graphql_schema::GqlSchema>,
    /// The completion menu state for the query editor.
    pub gql_overlay: GraphQlOverlay,
    /// An introspection fetch is in flight for this tab.
    pub gql_fetching: bool,
    pub form_fields: Vec<FormField>,
    /// Raw-file body: streamed from this path, never read into memory.
    pub body_file_path: String,
    pub body_file_name: String,
    pub body_file_mime: String,
    pub body_file_size: Option<u64>,
    pub body_file_tus: bool,
    /// Live large-transfer progress while sending, for the loading pane.
    pub transfer: Option<nyawit_core::run::TransferProgress>,
    pub transfer_cancel: Option<nyawit_core::run::TransferCancel>,
    /// The binary/file body (sent when `body_type` is `Binary`).
    pub binary_body: BinaryBody,
    /// The custom-method field's text while a custom method is being
    /// typed; mirrors `method` when it is `Custom`, kept verbatim so an
    /// in-progress (invalid) entry survives focus changes.
    pub custom_method_input: String,
    /// The custom-method field is open ("Custom…" was picked), even
    /// before a valid method is typed. Runtime-only.
    pub custom_method_open: bool,
    /// Expanded editors for big form values, by field id. A value too big for
    /// an inline cell gets a preview row; expanding opens one bounded page in
    /// the same code-editor UI as the response viewer, fully editable with
    /// write-back into the field value. Not persisted: entries die with the
    /// tab, and stale ids are harmless (looked up per render).
    pub form_viewers: std::collections::HashMap<String, FormValueEditor>,
    pub auth_type: AuthType,
    pub bearer_token: String,
    pub basic_user: String,
    pub basic_pass: String,
    pub api_key_name: String,
    pub api_key_value: String,
    pub api_key_location: ApiKeyLocation,
    pub cookie_string: String,
    pub cookies: Vec<KeyValue>,
    pub jwt_secret: String,
    pub jwt_subject: String,
    pub jwt_algo: String,
    pub oauth_token_url: String,
    pub oauth_auth_url: String,
    pub oauth_device_url: String,
    pub oauth_revoke_url: String,
    pub oauth_client_id: String,
    pub oauth_client_secret: String,
    pub oauth_scopes: String,
    pub oauth_access_token: String,
    /// Traded for a fresh access token when the current one is missing or
    /// expired (see `app::request_ops::send_request`). Mirrors
    /// `SavedRequest::oauth_refresh_token`.
    pub oauth_refresh_token: String,
    /// When `oauth_access_token` expires, in seconds since the Unix epoch;
    /// `None` when the provider never said. Mirrors
    /// `SavedRequest::oauth_expires_at`.
    pub oauth_expires_at: Option<u64>,
    pub digest_user: String,
    pub digest_pass: String,
    pub ntlm_user: String,
    pub ntlm_pass: String,
    pub ntlm_domain: String,
    pub aws_access_key_id: String,
    pub aws_secret_access_key: String,
    pub aws_session_token: String,
    pub aws_service: String,
    pub aws_region: String,
    pub aws_profile_name: String,
    pub oauth1_consumer_key: String,
    pub oauth1_consumer_secret: String,
    pub oauth1_access_token: String,
    pub oauth1_access_token_secret: String,
    pub oauth1_callback_url: String,
    pub oauth1_verifier: String,
    pub oauth1_signature_method: String,
    pub oauth1_private_key: String,
    pub oauth1_private_key_type: String,
    pub oauth1_timestamp: String,
    pub oauth1_nonce: String,
    pub oauth1_version: String,
    pub oauth1_realm: String,
    pub oauth1_placement: String,
    pub oauth_grant: String,
    pub oauth_credentials_placement: String,
    pub oauth_username: String,
    pub oauth_password: String,
    pub oauth1_include_body_hash: bool,
    /// Saved response examples on this request, as Bruno keeps them.
    pub examples: Vec<crate::domain::collection::RequestExample>,
    /// Declarative assertions (Bruno's Assert tab).
    pub assertions: Vec<crate::domain::collection::Assertion>,
    /// Markdown documentation (Bruno's Docs tab).
    pub docs: String,
    /// Short description (`info.description`).
    pub description: String,
    /// Tags (Bruno's request Settings).
    pub tags: Vec<String>,
    /// Per-request network settings (Bruno's `settings:` block).
    pub network: nyawit_core::domain::network::NetworkSettings,
    /// The max-redirects field as typed; empty/invalid keeps the value.
    pub max_redirects_input: String,
    /// The proxy field as typed (empty = inherit).
    pub proxy_input: String,
    /// The Docs markdown editor; `docs` mirrors its content.
    pub docs_editor: NyawitEditor,
    /// Docs shows the editor (true) or the preview (false), as Bruno.
    pub docs_editing: bool,
    /// The tag being typed in Settings.
    pub tag_input: String,
    /// Set when this tab shows one saved example read-only instead of
    /// editing a request; see [`ExampleTab`].
    pub example: Option<ExampleTab>,
    /// Set when this tab is the Git diff editor tab (`IntelliJ`'s Diff
    /// Viewer as an editor tab): the repository path whose diff it
    /// shows. One such tab at a time; clicking another changed file
    /// retitles it instead of piling up diff tabs.
    pub git_diff_path: Option<String>,
    /// An interactive `OAuth2` flow (browser or device) started from
    /// this tab is still running. Runtime-only (never persisted):
    /// clicks while it runs are ignored, Cancel sets `oauth_cancel`.
    pub oauth_in_flight: bool,
    /// Whether the `OAuth2` form's Advanced fields are unfolded.
    /// Runtime-only; the main fields show first.
    pub oauth_advanced_open: bool,
    /// Set by Cancel to stop the running flow's wait/poll loop.
    /// Runtime-only; reset when a flow starts.
    pub oauth_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The device code prompt to show while polling: user code and
    /// verification URI (never the device code itself). Runtime-only.
    pub oauth_device_prompt: Option<OAuthDevicePrompt>,
    /// Editor script buatan Nyawit Dev (adapter iced di atas library
    /// `nyawit-editor`), bukan widget `iced-code-editor` lama.
    pub pre_request_editor: NyawitEditor,
    pub test_editor: NyawitEditor,
    pub active_request_tab: crate::message::RequestTab,
    pub active_response_tab: crate::message::ResponseTab,
    pub response: Option<HttpResponse>,
    /// The response this tab showed before `response`, for diffing the
    /// current run against the previous one. Runtime-only.
    pub previous_response: Option<HttpResponse>,
    /// Table / JSONPath / diff state for the response body pane.
    pub response_tools: crate::state::response_tools::ResponseTools,
    /// Display strings for `response`, derived when it is set.
    pub response_view: Option<ResponseView>,
    /// The request last put on the wire, for the loading state and the
    /// failure card.
    pub sent: Option<Sent>,
    /// Whether the failure card shows the raw error.
    pub failure_details_open: bool,
    /// What the tab strip shows, refreshed after every update.
    pub strip_label: StripLabel,
    /// The user has worked with this tab (opened it, focused or pasted into
    /// its URL). Until then a lone pristine tab shows the Start card.
    pub revealed: bool,
    pub is_loading: bool,
    pub modified: bool,
    /// A transient tab Bruno names after its request (an example's Try:
    /// "Untitled 1"): the strip shows that name, not the URL.
    pub named_transient: bool,
    /// Pinned tabs survive Close Others / Close to the Right and show a
    /// pin in the strip; persisted with the session.
    pub pinned: bool,
    pub body_indent_tabs: bool,
    /// Viewer response read-only buatan Nyawit Dev, sama seperti editor
    /// script di atas.
    pub response_editor: NyawitEditor,
    pub response_viewer_lines: usize,
    /// `Some(full_len)` when the body shown in `response_editor` is only part
    /// of the real response body (see `set_viewer_content`), so the UI can
    /// say so instead of silently showing partial data.
    pub response_truncated_bytes: Option<usize>,
    /// The full display text (pretty JSON when applicable, else raw), paged
    /// into `response_editor` a page at a time — see `VIEWER_PAGE_BYTES`.
    /// Kept whole so any page is viewable; the editor only ever holds one.
    pub viewer_full: String,
    /// Byte offsets where each viewer page starts (first is always 0).
    /// More than one entry means the body is paged.
    pub viewer_page_starts: Vec<usize>,
    /// Readable-text rendering of an HTML body (`None` for non-HTML).
    /// Set alongside the viewer content; cleared on every new response.
    pub html_fallback_text: Option<String>,
    /// Currently shown page into `viewer_page_starts`.
    pub viewer_page: usize,
    /// Find bar over the whole of `viewer_full` (not just the shown page).
    /// Rescanned in `set_viewer_content`; driven by `ResponseMsg::Search*`.
    pub viewer_search: crate::services::format::BodySearch,
    pub viewer_full_is_json: bool,
    pub viewer_processing: bool,
    pub response_preview: ResponsePreview,
    /// Results of the last test-script run against this tab's response.
    pub test_results: Vec<TestResult>,
    /// Results of the last declarative-assertion run, in row order.
    pub assertion_results: Vec<nyawit_core::script::AssertionResult>,
    /// Set if the pre-request or test script itself failed to run (syntax
    /// error, unknown function, etc.) — distinct from a test *assertion*
    /// failing, which shows up as a normal failed `TestResult` instead.
    pub script_error: Option<String>,
    /// `print(...)` calls from the last pre-request + test script run,
    /// in order, for debugging a script without needing an assertion.
    pub script_logs: Vec<nyawit_core::script::ScriptLog>,
    /// `script_logs` as one selectable `text_editor`'s content, capped (see
    /// `console::shown_text`) and kept in sync wherever `script_logs` is
    /// set. A plain `text` widget can't be selected or copied in this iced
    /// version, and there's no read-only mode, so only non-edit actions are
    /// performed on it.
    pub console_editor: text_editor::Content,
    /// WebSocket state; see [`WsState`] for the persisted half.
    pub ws: WsState,
    /// SSE stream state; see [`SseState`] for the persisted half.
    pub sse: SseState,
    /// Runtime-only GraphQL subscription state; see [`GqlSubState`].
    pub gql_sub: GqlSubState,
    /// gRPC panel state; see [`GrpcState`] for the persisted half.
    pub grpc: GrpcState,
    pub saved_as: Option<(String, String)>,
    pub jobs: JobManager,
    pub undo: Vec<EditSnapshot>,
    pub redo: Vec<EditSnapshot>,
    pub last_edit: Option<EditKind>,
    pub headers_bulk: Option<text_editor::Content>,
    pub params_bulk: Option<text_editor::Content>,
    pub show_basic_pass: bool,
    /// Per-request send timeout in milliseconds; `None` uses the app-wide
    /// default. Mirrors `SavedRequest::timeout_ms`.
    pub timeout_ms: Option<u64>,
    /// What the timeout field shows, kept verbatim so an in-progress or
    /// invalid entry survives focus changes; empty means "use the default".
    pub timeout_input: String,
    /// Editor texts a restored inactive tab has not built editors for
    /// yet (lazy startup, see [`DeferredEditors`]). `None` once built.
    pub deferred_editors: Option<DeferredEditors>,
}

/// The texts of a restored tab whose code editors are built lazily:
/// boot restores every session tab through
/// [`RequestTabState::from_snapshot_deferred`], which keeps the texts
/// here and leaves empty placeholder editors in the tab fields, then
/// builds the real editors on first activation
/// ([`RequestTabState::materialize_editors`]). Reads that must see the
/// text before then (`to_request`, the session snapshot) go through the
/// `*_text` accessors, never the placeholder editors.
#[derive(Debug, Clone)]
pub struct DeferredEditors {
    pub body: String,
    pub body_syntax: String,
    pub graphql_variables: String,
    pub pre_request_script: String,
    pub test_script: String,
    pub docs: String,
}

/// Identifies the field an edit targets, so a run of keystrokes in one field
/// coalesces into a single undo entry instead of one per character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditKind {
    Url,
    /// A row's field, by the row's id.
    HeaderKey(String),
    HeaderValue(String),
    AssertionExpression(usize),
    AssertionValue(usize),
    ParamKey(String),
    ParamValue(String),
    HeadersBulk,
    ParamsBulk,
    Bearer,
    BasicUser,
    BasicPass,
    ApiKeyName,
    ApiKeyValue,
    Cookie,
    JwtSecret,
    JwtSubject,
    OAuthTokenUrl,
    OAuthAuthUrl,
    OAuthClientId,
    OAuthClientSecret,
    OAuthScopes,
    OAuthAccessToken,
    /// An enterprise-auth field, by which field it is.
    AuthField(crate::message::AuthField),
    /// A form row's field, by the row's id.
    FormKey(String),
    FormValue(String),
    /// The body or GraphQL variables editor, which keep their own history.
    Body,
    /// The per-request timeout field.
    Timeout,
    /// The custom-method field.
    CustomMethod,
    /// The binary body's Content-Type field.
    BinaryMime,
    Description,
    TagInput,
}

/// What a checkpoint keeps besides the request line, params, headers, auth
/// and body type. Form rows and body text can each run to megabytes, so only
/// the checkpoints of edits that change them copy them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeps {
    Fields,
    Form,
    /// The form rows and the body and GraphQL variables text too.
    Body,
}

/// A restorable checkpoint of the request fields. Form rows and body text
/// are kept only by the checkpoints of edits that change them (see
/// [`Keeps`]); body and script typing otherwise goes through the editors'
/// own undo history.
#[derive(Clone, PartialEq)]
pub struct EditSnapshot {
    url: String,
    method: HttpMethod,
    params: Vec<KeyValue>,
    headers: Vec<KeyValue>,
    auth_type: AuthType,
    bearer_token: String,
    basic_user: String,
    basic_pass: String,
    api_key_name: String,
    api_key_value: String,
    api_key_location: ApiKeyLocation,
    cookie_string: String,
    jwt_secret: String,
    jwt_subject: String,
    jwt_algo: String,
    oauth_token_url: String,
    oauth_auth_url: String,
    oauth_device_url: String,
    oauth_revoke_url: String,
    oauth_client_id: String,
    oauth_client_secret: String,
    oauth_scopes: String,
    oauth_access_token: String,
    oauth_refresh_token: String,
    oauth_expires_at: Option<u64>,
    digest_user: String,
    digest_pass: String,
    ntlm_user: String,
    ntlm_pass: String,
    ntlm_domain: String,
    aws_access_key_id: String,
    aws_secret_access_key: String,
    aws_session_token: String,
    aws_service: String,
    aws_region: String,
    aws_profile_name: String,
    oauth1_consumer_key: String,
    oauth1_consumer_secret: String,
    oauth1_access_token: String,
    oauth1_access_token_secret: String,
    oauth1_callback_url: String,
    oauth1_verifier: String,
    oauth1_signature_method: String,
    oauth1_private_key: String,
    oauth1_private_key_type: String,
    oauth1_timestamp: String,
    oauth1_nonce: String,
    oauth1_version: String,
    oauth1_realm: String,
    oauth1_placement: String,
    oauth_grant: String,
    oauth_credentials_placement: String,
    oauth_username: String,
    oauth_password: String,
    oauth1_include_body_hash: bool,
    timeout_ms: Option<u64>,
    body_type: BodyType,
    body_file_path: String,
    body_file_name: String,
    body_file_mime: String,
    body_file_size: Option<u64>,
    body_file_tus: bool,
    assertions: Vec<crate::domain::collection::Assertion>,
    docs: String,
    description: String,
    tags: Vec<String>,
    network: nyawit_core::domain::network::NetworkSettings,
    form_fields: Option<Vec<FormField>>,
    binary_body: Option<BinaryBody>,
    body: Option<Box<BodySnapshot>>,
}

impl EditSnapshot {
    /// Whether restoring it brings body text back.
    pub fn keeps_body(&self) -> bool {
        self.body.is_some()
    }

    fn keeps(&self) -> Keeps {
        match (&self.body, &self.form_fields) {
            (Some(_), _) => Keeps::Body,
            (None, Some(_)) => Keeps::Form,
            (None, None) => Keeps::Fields,
        }
    }

    /// About how much text it holds.
    fn bytes(&self) -> usize {
        let rows = |rows: &[KeyValue]| {
            rows.iter()
                .map(|r| r.key.len() + r.value.len())
                .sum::<usize>()
        };
        let fields = [
            &self.url,
            &self.bearer_token,
            &self.basic_user,
            &self.basic_pass,
            &self.api_key_name,
            &self.api_key_value,
            &self.cookie_string,
            &self.jwt_secret,
            &self.jwt_subject,
            &self.jwt_algo,
            &self.oauth_refresh_token,
        ];
        let form = self.form_fields.as_ref().map_or(0, |form| {
            form.iter()
                .map(|f| f.key.len() + f.value.len() + f.file_data.as_ref().map_or(0, String::len))
                .sum()
        });
        let body = self
            .body
            .as_ref()
            .map_or(0, |b| b.text.len() + b.graphql_variables.len());
        fields.iter().map(|f| f.len()).sum::<usize>()
            + rows(&self.params)
            + rows(&self.headers)
            + form
            + body
    }
}

/// Undo checkpoints a tab keeps, and the bytes they may hold together: one
/// taken before an import carries the whole body, files included.
const UNDO_ENTRIES: usize = 200;
const UNDO_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, PartialEq)]
struct BodySnapshot {
    text: String,
    graphql_variables: String,
}

/// The tab strip's label for one tab: the title fitted to the tab, and the
/// tab's width. `key` identifies the inputs it was derived from, so it is
/// only recomputed when the title, URL or method change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StripLabel {
    pub key: u64,
    pub text: String,
    pub width: f32,
    pub cut: bool,
}

impl RequestTabState {
    /// The tab as a request: the one conversion from editor state to the
    /// model. Identity is the tab's own; saving sets the collection.
    /// The current text of an enterprise-auth `field` (the body-hash
    /// toggle reads as `"true"`/`"false"`).
    pub fn auth_field(&self, field: crate::message::AuthField) -> &str {
        use crate::message::AuthField as F;
        match field {
            F::DigestUser => &self.digest_user,
            F::DigestPass => &self.digest_pass,
            F::NtlmUser => &self.ntlm_user,
            F::NtlmPass => &self.ntlm_pass,
            F::NtlmDomain => &self.ntlm_domain,
            F::AwsAccessKeyId => &self.aws_access_key_id,
            F::AwsSecretAccessKey => &self.aws_secret_access_key,
            F::AwsSessionToken => &self.aws_session_token,
            F::AwsService => &self.aws_service,
            F::AwsRegion => &self.aws_region,
            F::AwsProfileName => &self.aws_profile_name,
            F::Oauth1ConsumerKey => &self.oauth1_consumer_key,
            F::Oauth1ConsumerSecret => &self.oauth1_consumer_secret,
            F::Oauth1AccessToken => &self.oauth1_access_token,
            F::Oauth1AccessTokenSecret => &self.oauth1_access_token_secret,
            F::Oauth1CallbackUrl => &self.oauth1_callback_url,
            F::Oauth1Verifier => &self.oauth1_verifier,
            F::Oauth1SignatureMethod => &self.oauth1_signature_method,
            F::Oauth1PrivateKey => &self.oauth1_private_key,
            F::Oauth1PrivateKeyType => &self.oauth1_private_key_type,
            F::Oauth1Timestamp => &self.oauth1_timestamp,
            F::Oauth1Nonce => &self.oauth1_nonce,
            F::Oauth1Version => &self.oauth1_version,
            F::Oauth1Realm => &self.oauth1_realm,
            F::Oauth1Placement => &self.oauth1_placement,
            F::OauthDeviceUrl => &self.oauth_device_url,
            F::OauthRevokeUrl => &self.oauth_revoke_url,
            F::OauthGrant => &self.oauth_grant,
            F::OauthCredentialsPlacement => &self.oauth_credentials_placement,
            F::OauthUsername => &self.oauth_username,
            F::OauthPassword => &self.oauth_password,
            F::OAuth1IncludeBodyHash => {
                if self.oauth1_include_body_hash {
                    "true"
                } else {
                    "false"
                }
            }
        }
    }

    /// Sets an enterprise-auth `field` to `value`.
    pub fn set_auth_field(&mut self, field: crate::message::AuthField, value: String) {
        use crate::message::AuthField as F;
        match field {
            F::DigestUser => self.digest_user = value,
            F::DigestPass => self.digest_pass = value,
            F::NtlmUser => self.ntlm_user = value,
            F::NtlmPass => self.ntlm_pass = value,
            F::NtlmDomain => self.ntlm_domain = value,
            F::AwsAccessKeyId => self.aws_access_key_id = value,
            F::AwsSecretAccessKey => self.aws_secret_access_key = value,
            F::AwsSessionToken => self.aws_session_token = value,
            F::AwsService => self.aws_service = value,
            F::AwsRegion => self.aws_region = value,
            F::AwsProfileName => self.aws_profile_name = value,
            F::Oauth1ConsumerKey => self.oauth1_consumer_key = value,
            F::Oauth1ConsumerSecret => self.oauth1_consumer_secret = value,
            F::Oauth1AccessToken => self.oauth1_access_token = value,
            F::Oauth1AccessTokenSecret => self.oauth1_access_token_secret = value,
            F::Oauth1CallbackUrl => self.oauth1_callback_url = value,
            F::Oauth1Verifier => self.oauth1_verifier = value,
            F::Oauth1SignatureMethod => self.oauth1_signature_method = value,
            F::Oauth1PrivateKey => self.oauth1_private_key = value,
            F::Oauth1PrivateKeyType => self.oauth1_private_key_type = value,
            F::Oauth1Timestamp => self.oauth1_timestamp = value,
            F::Oauth1Nonce => self.oauth1_nonce = value,
            F::Oauth1Version => self.oauth1_version = value,
            F::Oauth1Realm => self.oauth1_realm = value,
            F::Oauth1Placement => self.oauth1_placement = value,
            F::OauthDeviceUrl => self.oauth_device_url = value,
            F::OauthRevokeUrl => self.oauth_revoke_url = value,
            F::OauthGrant => self.oauth_grant = value,
            F::OauthCredentialsPlacement => self.oauth_credentials_placement = value,
            F::OauthUsername => self.oauth_username = value,
            F::OauthPassword => self.oauth_password = value,
            F::OAuth1IncludeBodyHash => {
                self.oauth1_include_body_hash = value == "true";
            }
        }
    }

    pub fn to_request(&self) -> nyawit_core::domain::model::Request {
        use nyawit_core::domain::model::{
            ApiKeyAuth, AuthSettings, BasicAuth, BearerAuth, BodySettings, CookieAuth, JwtAuth,
            OAuth2Auth, Request, Scripts,
        };
        Request {
            id: self.id.clone().into(),
            collection_id: String::new().into(),
            group_id: None,
            sort_order: 0,
            name: self.title.clone(),
            method: self.method.clone(),
            url: self.url.clone(),
            params: self.params.clone(),
            headers: self.headers.clone(),
            body: BodySettings {
                kind: self.body_type.into(),
                text: self.body_text(),
                graphql_variables: self.graphql_variables_text(),
                form: self.form_fields.clone(),
                file_path: self.body_file_path.clone(),
                file_name: self.body_file_name.clone(),
                file_mime: self.body_file_mime.clone(),
                file_tus: self.body_file_tus,
                binary: self.binary_body.clone(),
            },
            auth: AuthSettings {
                active: self.auth_type.clone().into(),
                basic: BasicAuth {
                    user: self.basic_user.clone(),
                    pass: self.basic_pass.clone(),
                },
                bearer: BearerAuth {
                    token: self.bearer_token.clone(),
                },
                api_key: ApiKeyAuth {
                    name: self.api_key_name.clone(),
                    value: self.api_key_value.clone(),
                    location: self.api_key_location,
                },
                cookie: CookieAuth {
                    cookies: self.cookie_string.clone(),
                },
                jwt: JwtAuth {
                    secret: self.jwt_secret.clone(),
                    subject: self.jwt_subject.clone(),
                },
                oauth2: OAuth2Auth {
                    token_url: self.oauth_token_url.clone(),
                    auth_url: self.oauth_auth_url.clone(),
                    device_url: self.oauth_device_url.clone(),
                    revoke_url: self.oauth_revoke_url.clone(),
                    client_id: self.oauth_client_id.clone(),
                    client_secret: self.oauth_client_secret.clone(),
                    scopes: self.oauth_scopes.clone(),
                    access_token: self.oauth_access_token.clone(),
                    refresh_token: self.oauth_refresh_token.clone(),
                    expires_at: self.oauth_expires_at,
                    grant: self.oauth_grant.clone(),
                    credentials_placement: self.oauth_credentials_placement.clone(),
                    username: self.oauth_username.clone(),
                    password: self.oauth_password.clone(),
                },
                digest: nyawit_core::domain::model::DigestAuth {
                    user: self.digest_user.clone(),
                    pass: self.digest_pass.clone(),
                },
                ntlm: nyawit_core::domain::model::NtlmAuth {
                    user: self.ntlm_user.clone(),
                    pass: self.ntlm_pass.clone(),
                    domain: self.ntlm_domain.clone(),
                },
                aws_v4: nyawit_core::domain::model::AwsV4Auth {
                    access_key_id: self.aws_access_key_id.clone(),
                    secret_access_key: self.aws_secret_access_key.clone(),
                    session_token: self.aws_session_token.clone(),
                    service: self.aws_service.clone(),
                    region: self.aws_region.clone(),
                    profile_name: self.aws_profile_name.clone(),
                },
                oauth1: nyawit_core::domain::model::OAuth1Auth {
                    consumer_key: self.oauth1_consumer_key.clone(),
                    consumer_secret: self.oauth1_consumer_secret.clone(),
                    access_token: self.oauth1_access_token.clone(),
                    access_token_secret: self.oauth1_access_token_secret.clone(),
                    callback_url: self.oauth1_callback_url.clone(),
                    verifier: self.oauth1_verifier.clone(),
                    signature_method: self.oauth1_signature_method.clone(),
                    private_key: self.oauth1_private_key.clone(),
                    private_key_type: self.oauth1_private_key_type.clone(),
                    timestamp: self.oauth1_timestamp.clone(),
                    nonce: self.oauth1_nonce.clone(),
                    version: self.oauth1_version.clone(),
                    realm: self.oauth1_realm.clone(),
                    placement: self.oauth1_placement.clone(),
                    include_body_hash: self.oauth1_include_body_hash,
                },
            },
            script_cookies: self.cookies.clone(),
            scripts: Scripts {
                pre_request: self.pre_request_script_text(),
                test: self.test_script_text(),
            },
            timeout_ms: self.timeout_ms,
            examples: self.examples.clone(),
            assertions: self.assertions.clone(),
            docs: self.docs.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            network: self.network.clone(),
        }
    }

    /// Whether the tab holds `saved` as it was saved or, given `None`, a
    /// blank request. The name doesn't count, and rows count by content:
    /// params are rebuilt from the URL under fresh ids when a request
    /// opens, and every header/form/cookie row read back from a
    /// collection file gets a fresh id too (the file carries none), so
    /// a tab restored from the session never shares row ids with the
    /// request on disk even when nothing was edited.
    pub fn matches_saved(&self, saved: Option<&SavedRequest>) -> bool {
        fn rows(rows: &[KeyValue]) -> Vec<(&str, &str, bool)> {
            rows.iter()
                .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
                .collect()
        }
        fn blank_row_ids(request: &mut nyawit_core::domain::model::Request) {
            for row in request
                .headers
                .iter_mut()
                .chain(&mut request.params)
                .chain(&mut request.script_cookies)
            {
                row.id.clear();
            }
            for field in &mut request.body.form {
                field.id.clear();
            }
            for example in &mut request.examples {
                for row in example
                    .request
                    .headers
                    .iter_mut()
                    .chain(&mut example.request.params)
                    .chain(&mut example.response.headers)
                {
                    row.id.clear();
                }
            }
        }
        let saved = saved
            .cloned()
            .unwrap_or_else(|| SavedRequest::new_in(String::new(), String::new()));
        let (opened_url, opened_params) =
            crate::domain::request::reconcile_url_params(&saved.url, &saved.params);
        let query = (self.url.as_str(), rows(&self.params));
        if query != (saved.url.as_str(), rows(&saved.params))
            && query != (opened_url.as_str(), rows(&opened_params))
        {
            return false;
        }
        if self.jwt_algo != saved.jwt_algo {
            return false;
        }
        let mut saved = nyawit_core::domain::model::Request::from(saved);
        let mut mine = self.to_request();
        mine.id.clone_from(&saved.id);
        mine.collection_id.clone_from(&saved.collection_id);
        mine.group_id.clone_from(&saved.group_id);
        mine.sort_order = saved.sort_order;
        mine.name.clone_from(&saved.name);
        mine.url.clone_from(&saved.url);
        mine.params.clone_from(&saved.params);
        // Row ids are session-local (see above): blank them on both
        // sides so only row content counts.
        blank_row_ids(&mut mine);
        blank_row_ids(&mut saved);
        mine == saved
    }

    /// Never saved, no URL, no edits, no response.
    /// Whether this tab shows a saved example read-only.
    pub fn is_example(&self) -> bool {
        self.example.is_some()
    }

    /// Whether this tab is the Git diff editor tab.
    pub fn is_git_diff(&self) -> bool {
        self.git_diff_path.is_some()
    }

    pub fn is_pristine(&self) -> bool {
        self.example.is_none()
            && self.git_diff_path.is_none()
            && self.saved_as.is_none()
            && self.url.trim().is_empty()
            && !self.modified
            && self.response.is_none()
    }

    /// Show `resp` and derive what the header and failure card say.
    pub fn set_response(&mut self, resp: HttpResponse, timeout_ms: u64) {
        let elapsed = self
            .sent
            .as_ref()
            .map_or_else(Default::default, |s| s.started.elapsed());
        self.response_view = Some(ResponseView::of(
            &resp,
            self.sent.as_ref(),
            elapsed,
            timeout_ms,
        ));
        self.failure_details_open = false;
        if let Some(old) = self.response.take()
            && old.error.is_none()
        {
            self.previous_response = Some(old);
        }
        self.response_tools.refresh(&resp.body);
        self.response = Some(resp);
    }

    pub fn new() -> Self {
        Self::from_parts(EditorText::EMPTY)
    }

    /// A fresh tab whose editors open on `text`. Every editor is built here
    /// and only here: each one costs font measurement, so building one only
    /// to replace it doubles the cost of opening a tab.
    fn from_parts(text: EditorText<'_>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: "New Request".to_owned(),
            method: HttpMethod::Get,
            url_editor: text_editor::Content::with_text(&text.url),
            url: text.url,
            headers: Vec::new(),
            params: Vec::new(),
            body_type: BodyType::None,
            body_editor: make_nyawit_editor(text.body, text.body_syntax),
            graphql_variables_editor: make_nyawit_editor(text.graphql_variables, "json"),
            gql_schema: None,
            gql_overlay: GraphQlOverlay::default(),
            gql_fetching: false,
            form_fields: Vec::new(),
            body_file_path: String::new(),
            body_file_name: String::new(),
            body_file_mime: String::new(),
            body_file_size: None,
            body_file_tus: false,
            transfer: None,
            transfer_cancel: None,
            binary_body: BinaryBody::default(),
            custom_method_input: String::new(),
            custom_method_open: false,
            form_viewers: std::collections::HashMap::new(),
            auth_type: AuthType::None,
            bearer_token: String::new(),
            basic_user: String::new(),
            basic_pass: String::new(),
            api_key_name: String::new(),
            api_key_value: String::new(),
            api_key_location: ApiKeyLocation::Header,
            cookie_string: String::new(),
            cookies: Vec::new(),
            jwt_secret: String::new(),
            jwt_subject: String::new(),
            jwt_algo: "HS256".to_owned(),
            oauth_token_url: String::new(),
            oauth_auth_url: String::new(),
            oauth_device_url: String::new(),
            oauth_revoke_url: String::new(),
            oauth_client_id: String::new(),
            oauth_client_secret: String::new(),
            oauth_scopes: String::new(),
            oauth_access_token: String::new(),
            oauth_refresh_token: String::new(),
            oauth_expires_at: None,
            digest_user: String::new(),
            digest_pass: String::new(),
            ntlm_user: String::new(),
            ntlm_pass: String::new(),
            ntlm_domain: String::new(),
            aws_access_key_id: String::new(),
            aws_secret_access_key: String::new(),
            aws_session_token: String::new(),
            aws_service: String::new(),
            aws_region: String::new(),
            aws_profile_name: String::new(),
            oauth1_consumer_key: String::new(),
            oauth1_consumer_secret: String::new(),
            oauth1_access_token: String::new(),
            oauth1_access_token_secret: String::new(),
            oauth1_callback_url: String::new(),
            oauth1_verifier: String::new(),
            oauth1_signature_method: String::new(),
            oauth1_private_key: String::new(),
            oauth1_private_key_type: String::new(),
            oauth1_timestamp: String::new(),
            oauth1_nonce: String::new(),
            oauth1_version: String::new(),
            oauth1_realm: String::new(),
            oauth1_placement: String::new(),
            oauth_grant: String::new(),
            oauth_credentials_placement: String::new(),
            oauth_username: String::new(),
            oauth_password: String::new(),
            oauth1_include_body_hash: false,
            examples: Vec::new(),
            assertions: Vec::new(),
            docs: text.docs.to_owned(),
            description: String::new(),
            tags: Vec::new(),
            network: Default::default(),
            max_redirects_input: String::new(),
            proxy_input: String::new(),
            docs_editor: NyawitEditor::new(text.docs, "md", false),
            docs_editing: false,
            tag_input: String::new(),
            example: None,
            git_diff_path: None,
            oauth_in_flight: false,
            oauth_advanced_open: false,
            oauth_cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            oauth_device_prompt: None,
            pre_request_editor: NyawitEditor::new(text.pre_request_script, "nyawit", false),
            test_editor: NyawitEditor::new(text.test_script, "nyawit", false),
            active_request_tab: crate::message::RequestTab::Params,
            active_response_tab: crate::message::ResponseTab::Body,
            ws: WsState::default(),
            sse: SseState::default(),
            gql_sub: GqlSubState::default(),
            grpc: GrpcState::default(),
            response: None,
            previous_response: None,
            response_tools: crate::state::response_tools::ResponseTools::default(),
            response_view: None,
            sent: None,
            failure_details_open: false,
            strip_label: StripLabel::default(),
            revealed: false,
            is_loading: false,
            modified: false,
            named_transient: false,
            pinned: false,
            body_indent_tabs: false,
            response_editor: NyawitEditor::new("", "txt", true),
            response_viewer_lines: 0,
            response_truncated_bytes: None,
            viewer_full: String::new(),
            viewer_page_starts: Vec::new(),
            html_fallback_text: None,
            viewer_page: 0,
            viewer_search: crate::services::format::BodySearch::default(),
            viewer_full_is_json: false,
            viewer_processing: false,
            response_preview: ResponsePreview::default(),
            test_results: Vec::new(),
            assertion_results: Vec::new(),
            script_error: None,
            script_logs: Vec::new(),
            console_editor: text_editor::Content::new(),
            saved_as: None,
            jobs: JobManager::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            headers_bulk: None,
            params_bulk: None,
            show_basic_pass: false,
            timeout_ms: None,
            timeout_input: String::new(),
            deferred_editors: None,
        }
    }

    /// Builds the real code editors from the deferred texts of a lazily
    /// restored tab (see [`DeferredEditors`]), replacing the empty
    /// placeholders. A no-op once built. The URL bar editor already
    /// holds the URL (it is cheap) and `docs` already holds the docs
    /// text, so only the code/script editors are rebuilt here.
    pub fn materialize_editors(&mut self) {
        let Some(deferred) = self.deferred_editors.take() else {
            return;
        };
        self.body_editor = make_nyawit_editor(&deferred.body, &deferred.body_syntax);
        self.graphql_variables_editor = make_nyawit_editor(&deferred.graphql_variables, "json");
        self.pre_request_editor = NyawitEditor::new(&deferred.pre_request_script, "nyawit", false);
        self.test_editor = NyawitEditor::new(&deferred.test_script, "nyawit", false);
        self.docs_editor = NyawitEditor::new(&deferred.docs, "md", false);
    }

    /// The body text, from the deferred texts while this tab's editors
    /// are not built yet, else from the body editor.
    pub fn body_text(&self) -> String {
        self.deferred_editors.as_ref().map_or_else(
            || self.body_editor.content(),
            |deferred| deferred.body.clone(),
        )
    }

    /// The GraphQL variables text (see [`Self::body_text`]).
    pub fn graphql_variables_text(&self) -> String {
        self.deferred_editors.as_ref().map_or_else(
            || self.graphql_variables_editor.content(),
            |deferred| deferred.graphql_variables.clone(),
        )
    }

    /// The pre-request script text (see [`Self::body_text`]).
    pub fn pre_request_script_text(&self) -> String {
        self.deferred_editors.as_ref().map_or_else(
            || self.pre_request_editor.content(),
            |deferred| deferred.pre_request_script.clone(),
        )
    }

    /// The test script text (see [`Self::body_text`]).
    pub fn test_script_text(&self) -> String {
        self.deferred_editors.as_ref().map_or_else(
            || self.test_editor.content(),
            |deferred| deferred.test_script.clone(),
        )
    }

    /// Set the URL and rebuild the bar content to match. Use for every
    /// programmatic replacement (import, param sync, restore) — cursor reset
    /// is correct there. Per-keystroke typing must NOT go through here: it
    /// performs into the existing editor so the cursor survives.
    pub fn set_url(&mut self, url: String) {
        self.url = url;
        self.custom_method_input = if self.method.is_custom() {
            self.method.as_str().to_owned()
        } else {
            String::new()
        };
        self.url_editor = text_editor::Content::with_text(&self.url);
    }

    /// Capture the request fields for the undo history, with what `keeps`
    /// asks for.
    pub fn edit_snapshot(&self, keeps: Keeps) -> EditSnapshot {
        EditSnapshot {
            url: self.url.clone(),
            method: self.method.clone(),
            params: self.params.clone(),
            headers: self.headers.clone(),
            auth_type: self.auth_type.clone(),
            bearer_token: self.bearer_token.clone(),
            basic_user: self.basic_user.clone(),
            basic_pass: self.basic_pass.clone(),
            api_key_name: self.api_key_name.clone(),
            api_key_value: self.api_key_value.clone(),
            api_key_location: self.api_key_location,
            cookie_string: self.cookie_string.clone(),
            jwt_secret: self.jwt_secret.clone(),
            jwt_subject: self.jwt_subject.clone(),
            jwt_algo: self.jwt_algo.clone(),
            oauth_token_url: self.oauth_token_url.clone(),
            oauth_auth_url: self.oauth_auth_url.clone(),
            oauth_device_url: self.oauth_device_url.clone(),
            oauth_revoke_url: self.oauth_revoke_url.clone(),
            oauth_client_id: self.oauth_client_id.clone(),
            oauth_client_secret: self.oauth_client_secret.clone(),
            oauth_scopes: self.oauth_scopes.clone(),
            oauth_access_token: self.oauth_access_token.clone(),
            oauth_refresh_token: self.oauth_refresh_token.clone(),
            oauth_expires_at: self.oauth_expires_at,
            digest_user: self.digest_user.clone(),
            digest_pass: self.digest_pass.clone(),
            ntlm_user: self.ntlm_user.clone(),
            ntlm_pass: self.ntlm_pass.clone(),
            ntlm_domain: self.ntlm_domain.clone(),
            aws_access_key_id: self.aws_access_key_id.clone(),
            aws_secret_access_key: self.aws_secret_access_key.clone(),
            aws_session_token: self.aws_session_token.clone(),
            aws_service: self.aws_service.clone(),
            aws_region: self.aws_region.clone(),
            aws_profile_name: self.aws_profile_name.clone(),
            oauth1_consumer_key: self.oauth1_consumer_key.clone(),
            oauth1_consumer_secret: self.oauth1_consumer_secret.clone(),
            oauth1_access_token: self.oauth1_access_token.clone(),
            oauth1_access_token_secret: self.oauth1_access_token_secret.clone(),
            oauth1_callback_url: self.oauth1_callback_url.clone(),
            oauth1_verifier: self.oauth1_verifier.clone(),
            oauth1_signature_method: self.oauth1_signature_method.clone(),
            oauth1_private_key: self.oauth1_private_key.clone(),
            oauth1_private_key_type: self.oauth1_private_key_type.clone(),
            oauth1_timestamp: self.oauth1_timestamp.clone(),
            oauth1_nonce: self.oauth1_nonce.clone(),
            oauth1_version: self.oauth1_version.clone(),
            oauth1_realm: self.oauth1_realm.clone(),
            oauth1_placement: self.oauth1_placement.clone(),
            oauth_grant: self.oauth_grant.clone(),
            oauth_credentials_placement: self.oauth_credentials_placement.clone(),
            oauth_username: self.oauth_username.clone(),
            oauth_password: self.oauth_password.clone(),
            oauth1_include_body_hash: self.oauth1_include_body_hash,
            timeout_ms: self.timeout_ms,
            body_type: self.body_type,
            body_file_path: self.body_file_path.clone(),
            body_file_name: self.body_file_name.clone(),
            body_file_mime: self.body_file_mime.clone(),
            body_file_size: self.body_file_size,
            body_file_tus: self.body_file_tus,
            assertions: self.assertions.clone(),
            docs: self.docs.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            network: self.network.clone(),
            form_fields: (keeps != Keeps::Fields).then(|| self.form_fields.clone()),
            binary_body: (keeps != Keeps::Fields).then(|| self.binary_body.clone()),
            body: (keeps == Keeps::Body).then(|| {
                Box::new(BodySnapshot {
                    text: self.body_editor.content(),
                    graphql_variables: self.graphql_variables_editor.content(),
                })
            }),
        }
    }

    /// Restore a checkpoint and return one of the state it replaced, for the
    /// opposite stack. Form rows and body text are swapped only if the
    /// checkpoint kept them.
    pub fn restore_edit(&mut self, s: EditSnapshot) -> EditSnapshot {
        use std::mem::replace;
        let timeout_ms = replace(&mut self.timeout_ms, s.timeout_ms);
        self.timeout_input = timeout_text(self.timeout_ms);
        let body_type = replace(&mut self.body_type, s.body_type);
        let form_fields = s
            .form_fields
            .map(|form| replace(&mut self.form_fields, form));
        let binary_body = s
            .binary_body
            .map(|binary| replace(&mut self.binary_body, binary));
        if form_fields.is_some() {
            self.resync_form_viewers();
        }
        let body = s.body.map(|body| Box::new(self.swap_body(*body)));
        if body.is_none() && body_type != self.body_type {
            self.body_editor.set_syntax(body_syntax(self.body_type));
        }
        let replaced = EditSnapshot {
            url: replace(&mut self.url, s.url),
            method: replace(&mut self.method, s.method),
            params: replace(&mut self.params, s.params),
            headers: replace(&mut self.headers, s.headers),
            auth_type: replace(&mut self.auth_type, s.auth_type),
            bearer_token: replace(&mut self.bearer_token, s.bearer_token),
            basic_user: replace(&mut self.basic_user, s.basic_user),
            basic_pass: replace(&mut self.basic_pass, s.basic_pass),
            api_key_name: replace(&mut self.api_key_name, s.api_key_name),
            api_key_value: replace(&mut self.api_key_value, s.api_key_value),
            api_key_location: replace(&mut self.api_key_location, s.api_key_location),
            cookie_string: replace(&mut self.cookie_string, s.cookie_string),
            jwt_secret: replace(&mut self.jwt_secret, s.jwt_secret),
            jwt_subject: replace(&mut self.jwt_subject, s.jwt_subject),
            jwt_algo: replace(&mut self.jwt_algo, s.jwt_algo),
            oauth_token_url: replace(&mut self.oauth_token_url, s.oauth_token_url),
            oauth_auth_url: replace(&mut self.oauth_auth_url, s.oauth_auth_url),
            oauth_device_url: replace(&mut self.oauth_device_url, s.oauth_device_url),
            oauth_revoke_url: replace(&mut self.oauth_revoke_url, s.oauth_revoke_url),
            oauth_client_id: replace(&mut self.oauth_client_id, s.oauth_client_id),
            oauth_client_secret: replace(&mut self.oauth_client_secret, s.oauth_client_secret),
            oauth_scopes: replace(&mut self.oauth_scopes, s.oauth_scopes),
            oauth_access_token: replace(&mut self.oauth_access_token, s.oauth_access_token),
            oauth_refresh_token: replace(&mut self.oauth_refresh_token, s.oauth_refresh_token),
            oauth_expires_at: replace(&mut self.oauth_expires_at, s.oauth_expires_at),
            digest_user: replace(&mut self.digest_user, s.digest_user),
            digest_pass: replace(&mut self.digest_pass, s.digest_pass),
            ntlm_user: replace(&mut self.ntlm_user, s.ntlm_user),
            ntlm_pass: replace(&mut self.ntlm_pass, s.ntlm_pass),
            ntlm_domain: replace(&mut self.ntlm_domain, s.ntlm_domain),
            aws_access_key_id: replace(&mut self.aws_access_key_id, s.aws_access_key_id),
            aws_secret_access_key: replace(
                &mut self.aws_secret_access_key,
                s.aws_secret_access_key,
            ),
            aws_session_token: replace(&mut self.aws_session_token, s.aws_session_token),
            aws_service: replace(&mut self.aws_service, s.aws_service),
            aws_region: replace(&mut self.aws_region, s.aws_region),
            aws_profile_name: replace(&mut self.aws_profile_name, s.aws_profile_name),
            oauth1_consumer_key: replace(&mut self.oauth1_consumer_key, s.oauth1_consumer_key),
            oauth1_consumer_secret: replace(
                &mut self.oauth1_consumer_secret,
                s.oauth1_consumer_secret,
            ),
            oauth1_access_token: replace(&mut self.oauth1_access_token, s.oauth1_access_token),
            oauth1_access_token_secret: replace(
                &mut self.oauth1_access_token_secret,
                s.oauth1_access_token_secret,
            ),
            oauth1_callback_url: replace(&mut self.oauth1_callback_url, s.oauth1_callback_url),
            oauth1_verifier: replace(&mut self.oauth1_verifier, s.oauth1_verifier),
            oauth1_signature_method: replace(
                &mut self.oauth1_signature_method,
                s.oauth1_signature_method,
            ),
            oauth1_private_key: replace(&mut self.oauth1_private_key, s.oauth1_private_key),
            oauth1_private_key_type: replace(
                &mut self.oauth1_private_key_type,
                s.oauth1_private_key_type,
            ),
            oauth1_timestamp: replace(&mut self.oauth1_timestamp, s.oauth1_timestamp),
            oauth1_nonce: replace(&mut self.oauth1_nonce, s.oauth1_nonce),
            oauth1_version: replace(&mut self.oauth1_version, s.oauth1_version),
            oauth1_realm: replace(&mut self.oauth1_realm, s.oauth1_realm),
            oauth1_placement: replace(&mut self.oauth1_placement, s.oauth1_placement),
            oauth_grant: replace(&mut self.oauth_grant, s.oauth_grant),
            oauth_credentials_placement: replace(
                &mut self.oauth_credentials_placement,
                s.oauth_credentials_placement,
            ),
            oauth_username: replace(&mut self.oauth_username, s.oauth_username),
            oauth_password: replace(&mut self.oauth_password, s.oauth_password),
            oauth1_include_body_hash: replace(
                &mut self.oauth1_include_body_hash,
                s.oauth1_include_body_hash,
            ),
            timeout_ms,
            body_type,
            body_file_path: replace(&mut self.body_file_path, s.body_file_path),
            body_file_name: replace(&mut self.body_file_name, s.body_file_name),
            body_file_mime: replace(&mut self.body_file_mime, s.body_file_mime),
            body_file_size: replace(&mut self.body_file_size, s.body_file_size),
            body_file_tus: replace(&mut self.body_file_tus, s.body_file_tus),
            assertions: replace(&mut self.assertions, s.assertions),
            docs: replace(&mut self.docs, s.docs),
            description: replace(&mut self.description, s.description),
            tags: replace(&mut self.tags, s.tags),
            network: replace(&mut self.network, s.network),
            form_fields,
            binary_body,
            body,
        };
        self.url_editor = text_editor::Content::with_text(&self.url);
        if self.docs_editor.content() != self.docs {
            self.docs_editor = NyawitEditor::new(&self.docs, "md", false);
        }
        replaced
    }

    fn swap_body(&mut self, body: BodySnapshot) -> BodySnapshot {
        // A format of the body being swapped out must not land on this one.
        self.jobs.cancel(JobKind::Format);
        let replaced = BodySnapshot {
            text: self.body_editor.content(),
            graphql_variables: self.graphql_variables_editor.content(),
        };
        self.reset_body_editor(&body.text);
        self.graphql_variables_editor = make_nyawit_editor(&body.graphql_variables, "json");
        replaced
    }

    /// Shows restored form rows in the expanded editors still open on them.
    fn resync_form_viewers(&mut self) {
        let fields = &self.form_fields;
        self.form_viewers
            .retain(|id, viewer| match fields.iter().find(|f| &f.id == id) {
                Some(field) => {
                    viewer.show_page(&field.value, viewer.page());
                    true
                }
                None => false,
            });
    }

    /// Push the current state, with what `keeps` asks for, onto the undo
    /// stack (capped) and clear the redo stack.
    pub fn checkpoint(&mut self, keeps: Keeps) {
        self.push_checkpoint(self.edit_snapshot(keeps));
    }

    /// Whether any step, either way, would restore body text: body edits
    /// then need steps of their own, or undoing an import would take them
    /// along.
    pub fn history_restores_body(&self) -> bool {
        self.undo
            .iter()
            .chain(&self.redo)
            .any(EditSnapshot::keeps_body)
    }

    /// Undoes (or, `forward`, redoes) the newest step that still changes
    /// something, dropping the ones that would restore what the tab already
    /// holds. Returns whether one was taken.
    pub fn step_history(&mut self, forward: bool) -> bool {
        loop {
            let Some(step) = (if forward {
                self.redo.pop()
            } else {
                self.undo.pop()
            }) else {
                return false;
            };
            if self.edit_snapshot(step.keeps()) == step {
                continue;
            }
            let replaced = self.restore_edit(step);
            if forward {
                self.undo.push(replaced);
            } else {
                self.redo.push(replaced);
            }
            self.last_edit = None;
            return true;
        }
    }

    /// Pushes `checkpoint`, dropping the oldest ones past the entry and byte
    /// budgets. The newest is always kept, however large.
    fn push_checkpoint(&mut self, checkpoint: EditSnapshot) {
        self.undo.push(checkpoint);
        let mut held: usize = self.undo.iter().map(EditSnapshot::bytes).sum();
        let mut dropped = 0;
        while self.undo.len() - dropped > 1
            && (self.undo.len() - dropped > UNDO_ENTRIES || held > UNDO_BYTES)
        {
            held -= self.undo[dropped].bytes();
            dropped += 1;
        }
        self.undo.drain(..dropped);
        self.redo.clear();
    }

    /// Replaces `script_logs` wholesale and rebuilds `console_editor` to match.
    pub fn set_script_logs(&mut self, logs: Vec<nyawit_core::script::ScriptLog>) {
        self.script_logs = logs;
        self.rebuild_console();
    }

    /// Appends to `script_logs` (e.g. a test script's logs on top of a
    /// pre-request script's) and rebuilds `console_editor` to match.
    pub fn extend_script_logs(&mut self, logs: Vec<nyawit_core::script::ScriptLog>) {
        self.script_logs.extend(logs);
        self.rebuild_console();
    }

    fn rebuild_console(&mut self) {
        self.console_editor =
            text_editor::Content::with_text(&super::console::shown_text(&self.script_logs));
    }

    pub fn set_viewer_content(&mut self, text: String, is_json: bool) {
        // Very large bodies must not go into the editor verbatim.
        //
        // The editor keeps one `VisualLine` per wrapped segment and sizes its
        // canvas at `total_visual_lines * line_height`. A 10 MB pretty-printed
        // JSON body is ~260k lines, i.e. a multi-million-pixel canvas and a
        // full re-wrap of every line on each layout change — which is what made
        // the editor freeze (or render blank) on large responses. So the full
        // text is kept in `viewer_full` and the editor holds one page at a
        // time; page navigation (not a bigger limit) is what makes the whole
        // body inspectable.
        self.viewer_full = text;
        self.viewer_full_is_json = is_json;
        self.viewer_page_starts = page_starts(&self.viewer_full);
        self.viewer_page = 0;
        self.viewer_search.content_changed(&self.viewer_full);
        self.show_viewer_page(0);
    }

    /// Number of viewer pages for the current body (1 when it fits a page).
    pub fn viewer_page_count(&self) -> usize {
        self.viewer_page_starts.len().max(1)
    }

    /// Byte range of the page the editor is currently showing, for "showing
    /// A of B" notes. Always within `viewer_full`.
    pub fn viewer_page_span(&self) -> (usize, usize) {
        let start = self
            .viewer_page_starts
            .get(self.viewer_page)
            .copied()
            .unwrap_or(0);
        let end = self
            .viewer_page_starts
            .get(self.viewer_page + 1)
            .copied()
            .unwrap_or(self.viewer_full.len());
        (start, end.min(self.viewer_full.len()))
    }

    /// Show page `page` (clamped) in the editor.
    pub fn show_viewer_page(&mut self, page: usize) {
        let count = self.viewer_page_count();
        let page = page.min(count.saturating_sub(1));
        self.viewer_page = page;
        let (start, end) = self.viewer_page_span();
        // Copy the slice out first: rebuilding the editor below needs `&mut`.
        let (display, lines) = {
            let slice = &self.viewer_full[start..end];
            (slice.to_owned(), slice.lines().count().max(1))
        };
        self.response_truncated_bytes = if count > 1 {
            Some(self.viewer_full.len())
        } else {
            None
        };
        self.response_viewer_lines = lines;
        let syntax = if self.viewer_full_is_json {
            "json"
        } else {
            "txt"
        };
        self.response_editor = NyawitEditor::new(&display, syntax, true);
    }

    /// Toggle the expanded editor for form field `id`. Expanding computes
    /// page starts once from the current value; preview-mode values have no
    /// inline input, so nothing outside the editor can mutate the value and
    /// stale those starts while it is open.
    pub fn toggle_form_expand(&mut self, id: &str) {
        let Some(field) = self.form_fields.iter().find(|f| f.id == id) else {
            return;
        };
        if self.form_viewers.remove(id).is_none() {
            self.form_viewers
                .insert(field.id.clone(), FormValueEditor::open(&field.value));
        }
    }

    /// Step the expanded viewer for field `id` one page, clamped. The page
    /// editor is rebuilt once per turn — never per frame — so interaction
    /// stays bounded no matter how large the value is.
    pub fn turn_form_page(&mut self, id: &str, next: bool) {
        let Some(field) = self.form_fields.iter().find(|f| f.id == id) else {
            return;
        };
        if let Some(viewer) = self.form_viewers.get_mut(id) {
            viewer.turn(&field.value, next);
        }
    }

    /// Forward an editor event to an expanded editor, writing content edits
    /// back into the field value. Returns the editor's task and whether the
    /// value changed (which marks the tab modified).
    pub fn update_form_viewer(
        &mut self,
        id: &str,
        message: &crate::ui::widgets::nyawit_editor::Msg,
    ) -> (iced::Task<crate::ui::widgets::nyawit_editor::Msg>, bool) {
        let Some(field) = self.form_fields.iter_mut().find(|f| f.id == id) else {
            return (iced::Task::none(), false);
        };
        let Some(viewer) = self.form_viewers.get_mut(id) else {
            return (iced::Task::none(), false);
        };
        let (task, changed) = viewer.update_editor(&mut field.value, message);
        if changed {
            self.modified = true;
        }
        (task, changed)
    }

    /// Drop an expanded viewer (called when its row is deleted).
    pub fn drop_form_expand(&mut self, id: &str) {
        self.form_viewers.remove(id);
    }

    pub fn reset_body_editor(&mut self, text: &str) {
        let syntax = body_syntax_for(self.body_type, text);
        let mut ed = make_nyawit_editor(text, syntax);
        ed.set_indent_tabs(self.body_indent_tabs);
        self.body_editor = ed;
    }

    /// Replace the whole body as one undoable step: through the editor's edit
    /// history (select-all + paste), or for a body past
    /// [`BODY_PASTE_LIMIT`] by rebuilding the editor behind an undo
    /// checkpoint, as an import does.
    pub fn replace_body_text(
        &mut self,
        text: String,
    ) -> iced::Task<crate::ui::widgets::nyawit_editor::Msg> {
        if text.is_empty() {
            self.reset_body_editor(&text);
            return iced::Task::none();
        }
        if text.len() > BODY_PASTE_LIMIT {
            self.checkpoint(Keeps::Body);
            self.last_edit = None;
            self.reset_body_editor(&text);
            return iced::Task::none();
        }
        // This path deliberately keeps the existing editor so the change stays
        // undoable — which also means it keeps the editor's *construction-time*
        // syntax. Re-evaluate it against the incoming text, or replacing a text
        // body with JSON (Format, curl import, a script setting the body) would
        // leave it tokenized as plain text.
        self.body_editor
            .set_syntax(body_syntax_for(self.body_type, &text));
        let _ = self
            .body_editor
            .update(&crate::ui::widgets::nyawit_editor::Msg::Action(
                nyawit_editor::Action::SelectAll,
            ));
        self.body_editor
            .update(&crate::ui::widgets::nyawit_editor::Msg::Paste(text))
    }

    /// Re-applies the current palette to **every** code editor this tab owns.
    ///
    /// All of them must be included. This used to re-theme only `body_editor` and
    /// `response_editor`, so after a theme change the two Scripts-tab editors
    /// kept rendering with the previous palette — wrong background, gutter and
    /// selection colours — until the app was restarted and they were rebuilt
    /// from the persisted theme (issue #38).
    pub fn sync_editor_themes(&mut self) {
        self.grpc.request_editor.sync_theme();
        // Every Nyawit editor follows the app's active theme (built
        // from its tokens in the adapter), body and response alike.
        self.body_editor.sync_theme();
        self.graphql_variables_editor.sync_theme();
        self.response_editor.sync_theme();
        if let Some(example) = &mut self.example {
            example.request_body_editor.sync_theme();
            if let Some(edit) = &mut example.edit {
                edit.request_body_editor.sync_theme();
                edit.response_body_editor.sync_theme();
            }
        }
        self.pre_request_editor.sync_theme();
        self.test_editor.sync_theme();
        self.docs_editor.sync_theme();
        for viewer in self.form_viewers.values_mut() {
            viewer.apply_theme();
        }
    }

    pub fn is_websocket(&self) -> bool {
        let u = self.url.trim_start().to_ascii_lowercase();
        u.starts_with("ws://") || u.starts_with("wss://")
    }

    /// Whether the tab is in Server-Sent Events mode: an `sse://` (plain) or
    /// `sses://` (TLS) URL, the SSE counterpart of [`Self::is_websocket`].
    /// The service maps the scheme back to `http://`/`https://` on the wire.
    pub fn is_sse(&self) -> bool {
        let u = self.url.trim().to_ascii_lowercase();
        u.starts_with("sse://") || u.starts_with("sses://")
    }

    /// Whether the tab is in gRPC mode: a `grpc://` (plain) or `grpcs://`
    /// (TLS) URL, the gRPC counterpart of [`Self::is_sse`]. The service
    /// strips the scheme and passes host[:port] plus the TLS flag to the
    /// `nyawit_http::grpc` engine, which builds its own channel.
    pub fn is_grpc(&self) -> bool {
        let u = self.url.trim().to_ascii_lowercase();
        u.starts_with("grpc://") || u.starts_with("grpcs://")
    }

    /// The protocol this tab speaks, from its URL scheme (see
    /// [`crate::message::RequestKind`]).
    pub fn kind(&self) -> crate::message::RequestKind {
        use crate::message::RequestKind;
        if self.is_websocket() {
            RequestKind::WebSocket
        } else if self.is_sse() {
            RequestKind::Sse
        } else if self.is_grpc() {
            RequestKind::Grpc
        } else {
            RequestKind::Http
        }
    }

    /// Convert this tab to `kind` by rewriting the URL scheme, keeping the
    /// host, port and path. A plain (non-TLS) scheme stays plain when
    /// converting to HTTP (`ws://` becomes `http://`); an empty URL just
    /// gains the kind's preset scheme. Live connections are the caller's
    /// problem: converting never touches `ws`/`sse` runtime state.
    pub fn set_kind(&mut self, kind: crate::message::RequestKind) {
        use crate::message::RequestKind;
        let url = self.url.trim();
        let (scheme, rest) = match url.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => (String::new(), url),
        };
        let next = match kind {
            RequestKind::Http if matches!(scheme.as_str(), "http" | "ws" | "sse" | "grpc") => {
                format!("http://{rest}")
            }
            RequestKind::Http => {
                if rest.is_empty() {
                    String::new()
                } else {
                    format!("https://{rest}")
                }
            }
            kind => {
                let secure = scheme.ends_with('s');
                let base = match kind {
                    RequestKind::WebSocket => "wss",
                    RequestKind::Sse => "sses",
                    RequestKind::Grpc => "grpcs",
                    RequestKind::Http => unreachable!(),
                };
                if secure {
                    format!("{base}://{rest}")
                } else {
                    format!("{}://{rest}", &base[..base.len() - 1])
                }
            }
        };
        self.set_url(next);
    }

    pub fn from_saved(req: &SavedRequest) -> Self {
        let (url, params) = crate::domain::request::reconcile_url_params(&req.url, &req.params);
        Self {
            title: req.name.clone(),
            method: req.method.clone(),
            headers: req.headers.clone(),
            params,
            body_type: req.body_type,
            form_fields: req.form_data_fields.clone(),
            body_file_path: req.body_file_path.clone(),
            body_file_name: req.body_file_name.clone(),
            body_file_mime: req.body_file_mime.clone(),
            body_file_size: std::fs::metadata(&req.body_file_path).ok().map(|m| m.len()),
            body_file_tus: req.body_file_tus,
            binary_body: req.binary_body.clone(),
            custom_method_input: if req.method.is_custom() {
                req.method.as_str().to_owned()
            } else {
                String::new()
            },
            custom_method_open: req.method.is_custom(),
            auth_type: req.auth_type.clone(),
            bearer_token: req.bearer_token.clone(),
            basic_user: req.basic_user.clone(),
            basic_pass: req.basic_pass.clone(),
            api_key_name: req.api_key_name.clone(),
            api_key_value: req.api_key_value.clone(),
            api_key_location: req.api_key_location,
            cookie_string: req.cookie_string.clone(),
            cookies: req.cookies.clone(),
            jwt_secret: req.jwt_secret.clone(),
            jwt_subject: req.jwt_subject.clone(),
            jwt_algo: req.jwt_algo.clone(),
            oauth_token_url: req.oauth_token_url.clone(),
            oauth_auth_url: req.oauth_auth_url.clone(),
            oauth_device_url: req.oauth_device_url.clone(),
            oauth_revoke_url: req.oauth_revoke_url.clone(),
            oauth_client_id: req.oauth_client_id.clone(),
            oauth_client_secret: req.oauth_client_secret.clone(),
            oauth_scopes: req.oauth_scopes.clone(),
            oauth_access_token: req.oauth_access_token.clone(),
            oauth_refresh_token: req.oauth_refresh_token.clone(),
            oauth_expires_at: req.oauth_expires_at,
            digest_user: req.digest_user.clone(),
            digest_pass: req.digest_pass.clone(),
            ntlm_user: req.ntlm_user.clone(),
            ntlm_pass: req.ntlm_pass.clone(),
            ntlm_domain: req.ntlm_domain.clone(),
            aws_access_key_id: req.aws_access_key_id.clone(),
            aws_secret_access_key: req.aws_secret_access_key.clone(),
            aws_session_token: req.aws_session_token.clone(),
            aws_service: req.aws_service.clone(),
            aws_region: req.aws_region.clone(),
            aws_profile_name: req.aws_profile_name.clone(),
            oauth1_consumer_key: req.oauth1_consumer_key.clone(),
            oauth1_consumer_secret: req.oauth1_consumer_secret.clone(),
            oauth1_access_token: req.oauth1_access_token.clone(),
            oauth1_access_token_secret: req.oauth1_access_token_secret.clone(),
            oauth1_callback_url: req.oauth1_callback_url.clone(),
            oauth1_verifier: req.oauth1_verifier.clone(),
            oauth1_signature_method: req.oauth1_signature_method.clone(),
            oauth1_private_key: req.oauth1_private_key.clone(),
            oauth1_private_key_type: req.oauth1_private_key_type.clone(),
            oauth1_timestamp: req.oauth1_timestamp.clone(),
            oauth1_nonce: req.oauth1_nonce.clone(),
            oauth1_version: req.oauth1_version.clone(),
            oauth1_realm: req.oauth1_realm.clone(),
            oauth1_placement: req.oauth1_placement.clone(),
            oauth_grant: req.oauth_grant.clone(),
            oauth_credentials_placement: req.oauth_credentials_placement.clone(),
            oauth_username: req.oauth_username.clone(),
            oauth_password: req.oauth_password.clone(),
            oauth1_include_body_hash: req.oauth1_include_body_hash,
            examples: req.examples.clone(),
            assertions: req.assertions.clone(),
            description: req.description.clone(),
            tags: req.tags.clone(),
            network: req.network.clone(),
            max_redirects_input: req.network.max_redirects.to_string(),
            proxy_input: req.network.proxy.clone().unwrap_or_default(),
            timeout_ms: req.timeout_ms,
            timeout_input: timeout_text(req.timeout_ms),
            saved_as: Some((req.collection_id.clone(), req.id.clone())),
            ..Self::from_parts(EditorText {
                url,
                body: &req.body,
                body_syntax: body_syntax_for(req.body_type, &req.body),
                graphql_variables: &req.graphql_variables,
                pre_request_script: &req.pre_request_script,
                test_script: &req.test_script,
                docs: &req.docs,
            })
        }
    }

    /// The read-only tab Bruno opens for one saved example of `req`:
    /// titled with the example's name, its request half in the tab's
    /// fields, its response in the viewer.
    pub fn from_example(
        req: &SavedRequest,
        index: usize,
        example: crate::domain::collection::RequestExample,
    ) -> Self {
        let (display, is_json) = example_display(&example);
        let mut tab = Self {
            title: example.name.clone(),
            method: example.request.method.clone(),
            headers: example.request.headers.clone(),
            params: example.request.params.clone(),
            body_type: example.request.body_type,
            revealed: true,
            example: Some(ExampleTab::new(
                req.collection_id.clone(),
                req.id.clone(),
                req.name.clone(),
                index,
                example.clone(),
            )),
            ..Self::from_parts(EditorText {
                url: example.request.url.clone(),
                body: &example.request.body,
                body_syntax: body_syntax_for(example.request.body_type, &example.request.body),
                graphql_variables: "",
                pre_request_script: "",
                test_script: "",
                docs: "",
            })
        };
        tab.set_viewer_content(display, is_json);
        tab
    }

    /// Shows `req` as saved in place of the request this tab edits. The tab
    /// itself stays: its id (which in-flight responses are routed by), the
    /// open panels, the response and its viewer, a live socket and running
    /// jobs.
    pub fn reload_saved(&mut self, req: &SavedRequest) {
        let old = std::mem::replace(self, Self::from_saved(req));
        self.id = old.id;
        self.active_request_tab = old.active_request_tab;
        self.active_response_tab = old.active_response_tab;
        self.response = old.response;
        self.previous_response = old.previous_response;
        self.response_tools = old.response_tools;
        self.response_view = old.response_view;
        self.sent = old.sent;
        self.failure_details_open = old.failure_details_open;
        self.revealed = old.revealed;
        self.is_loading = old.is_loading;
        self.body_indent_tabs = old.body_indent_tabs;
        self.response_editor = old.response_editor;
        self.response_viewer_lines = old.response_viewer_lines;
        self.response_truncated_bytes = old.response_truncated_bytes;
        self.viewer_full = old.viewer_full;
        self.viewer_page_starts = old.viewer_page_starts;
        self.html_fallback_text = old.html_fallback_text;
        self.viewer_page = old.viewer_page;
        self.viewer_search = old.viewer_search;
        self.viewer_full_is_json = old.viewer_full_is_json;
        self.viewer_processing = old.viewer_processing;
        self.response_preview = old.response_preview;
        self.test_results = old.test_results;
        self.assertion_results = old.assertion_results;
        self.script_error = old.script_error;
        self.script_logs = old.script_logs;
        self.console_editor = old.console_editor;
        self.ws = old.ws;
        self.sse = old.sse;
        self.grpc = old.grpc;
        self.jobs = old.jobs;
        self.jobs.cancel(JobKind::Format);
        self.show_basic_pass = old.show_basic_pass;
    }

    /// The tab a session snapshot describes, as it was when the app closed.
    /// Restores a snapshot with every editor built, as when the tab's
    /// content is needed right away. Test-only: production restore is
    /// deferred (see [`Self::from_snapshot_deferred`]).
    #[cfg(test)]
    pub fn from_snapshot(snap: TabSnapshot) -> Self {
        Self::from_snapshot_inner(snap, true)
    }

    /// Restores a snapshot without building its code editors: the texts
    /// wait in [`DeferredEditors`] until the tab is activated (lazy
    /// startup — a restored session may hold dozens of tabs nobody
    /// opens). `to_request` and the session snapshot read the deferred
    /// texts, so nothing is lost before then.
    pub fn from_snapshot_deferred(snap: TabSnapshot) -> Self {
        Self::from_snapshot_inner(snap, false)
    }

    fn from_snapshot_inner(snap: TabSnapshot, eager: bool) -> Self {
        // Exhaustive on purpose (no `..`): adding a field to `TabSnapshot`
        // fails to compile until it is restored here, mirroring the
        // snapshot side in `impl From<&RequestTabState> for TabSnapshot`.
        let TabSnapshot {
            id,
            title,
            method,
            url,
            headers,
            params,
            body_type,
            body,
            graphql_variables,
            form_fields,
            body_file_path,
            body_file_name,
            body_file_mime,
            body_file_size,
            body_file_tus,
            binary_body,
            auth_type,
            bearer_token,
            basic_user,
            basic_pass,
            api_key_name,
            api_key_value,
            api_key_location,
            cookie_string,
            cookies,
            jwt_secret,
            jwt_subject,
            jwt_algo,
            oauth_token_url,
            oauth_auth_url,
            oauth_device_url,
            oauth_revoke_url,
            oauth_client_id,
            oauth_client_secret,
            oauth_scopes,
            oauth_access_token,
            oauth_refresh_token,
            oauth_expires_at,
            digest_user,
            digest_pass,
            ntlm_user,
            ntlm_pass,
            ntlm_domain,
            aws_access_key_id,
            aws_secret_access_key,
            aws_session_token,
            aws_service,
            aws_region,
            aws_profile_name,
            oauth1_consumer_key,
            oauth1_consumer_secret,
            oauth1_access_token,
            oauth1_access_token_secret,
            oauth1_callback_url,
            oauth1_verifier,
            oauth1_signature_method,
            oauth1_private_key,
            oauth1_private_key_type,
            oauth1_timestamp,
            oauth1_nonce,
            oauth1_version,
            oauth1_realm,
            oauth1_placement,
            oauth_grant,
            oauth_credentials_placement,
            oauth_username,
            oauth_password,
            oauth1_include_body_hash,
            pre_request_script,
            test_script,
            saved_as,
            active_request_tab,
            active_response_tab,
            modified,
            timeout_ms,
            examples,
            assertions,
            docs,
            description,
            tags,
            network,
            example,
            git_diff_path,
            pinned,
            ws_draft,
            ws_active_tab,
            sse_active_tab,
            grpc_request_json,
            grpc_schema_path,
            grpc_selected_service,
            grpc_selected_method,
        } = snap;
        let body_syntax = body_syntax_for(body_type, &body);
        let (url, params) = crate::domain::request::reconcile_url_params(&url, &params);
        let deferred_editors = (!eager).then(|| DeferredEditors {
            body: body.clone(),
            body_syntax: body_syntax.to_owned(),
            graphql_variables: graphql_variables.clone(),
            pre_request_script: pre_request_script.clone(),
            test_script: test_script.clone(),
            docs: docs.clone(),
        });
        // `docs` mirrors into the tab field even while deferred (the
        // snapshot and `to_request` read the field, not the editor);
        // `from_parts` would set it from the editor text, so a deferred
        // restore puts it back after construction below.
        let deferred_docs = deferred_editors.as_ref().map(|d| d.docs.clone());
        let editor_text = if eager {
            EditorText {
                url,
                body: &body,
                body_syntax,
                graphql_variables: &graphql_variables,
                pre_request_script: &pre_request_script,
                test_script: &test_script,
                docs: &docs,
            }
        } else {
            EditorText {
                url,
                body: "",
                body_syntax: "json",
                graphql_variables: "",
                pre_request_script: "",
                test_script: "",
                docs: "",
            }
        };
        let custom_method_open = method.is_custom();
        let custom_method_input = if custom_method_open {
            method.as_str().to_owned()
        } else {
            String::new()
        };
        let mut tab = Self {
            id,
            title,
            method,
            headers,
            params,
            body_type,
            form_fields,
            body_file_path,
            body_file_name,
            body_file_mime,
            body_file_size,
            body_file_tus,
            binary_body,
            custom_method_input,
            custom_method_open,
            auth_type,
            bearer_token,
            basic_user,
            basic_pass,
            api_key_name,
            api_key_value,
            api_key_location,
            cookie_string,
            cookies,
            jwt_secret,
            jwt_subject,
            jwt_algo,
            oauth_token_url,
            oauth_auth_url,
            oauth_device_url,
            oauth_revoke_url,
            oauth_client_id,
            oauth_client_secret,
            oauth_scopes,
            oauth_access_token,
            oauth_refresh_token,
            oauth_expires_at,
            digest_user,
            digest_pass,
            ntlm_user,
            ntlm_pass,
            ntlm_domain,
            aws_access_key_id,
            aws_secret_access_key,
            aws_session_token,
            aws_service,
            aws_region,
            aws_profile_name,
            oauth1_consumer_key,
            oauth1_consumer_secret,
            oauth1_access_token,
            oauth1_access_token_secret,
            oauth1_callback_url,
            oauth1_verifier,
            oauth1_signature_method,
            oauth1_private_key,
            oauth1_private_key_type,
            oauth1_timestamp,
            oauth1_nonce,
            oauth1_version,
            oauth1_realm,
            oauth1_placement,
            oauth_grant,
            oauth_credentials_placement,
            oauth_username,
            oauth_password,
            oauth1_include_body_hash,
            examples,
            assertions,
            description,
            tags,
            max_redirects_input: network.max_redirects.to_string(),
            proxy_input: network.proxy.clone().unwrap_or_default(),
            network,
            timeout_ms,
            timeout_input: timeout_text(timeout_ms),
            saved_as,
            active_request_tab,
            active_response_tab,
            modified,
            git_diff_path,
            pinned,
            deferred_editors,
            ..Self::from_parts(editor_text)
        };
        if let Some(docs) = deferred_docs {
            tab.docs = docs;
        }
        // The protocol configuration the snapshot kept; the runtime
        // halves (feeds, connection state, discovered services) start
        // fresh in `from_parts`, and an empty `grpc_request_json` is
        // the default `"{}"` editor it already built.
        tab.ws.draft = ws_draft;
        tab.ws.active_tab = ws_active_tab;
        tab.sse.active_tab = sse_active_tab;
        if !grpc_request_json.is_empty() {
            tab.grpc.request_editor = NyawitEditor::new(&grpc_request_json, "json", false);
        }
        tab.grpc.schema_path = grpc_schema_path;
        tab.grpc.selected_service = grpc_selected_service;
        tab.grpc.selected_method = grpc_selected_method;
        tab.with_example_snapshot(example)
    }

    /// Reattaches a snapshot's example identity, rebuilding the
    /// read-only editors from the stored example.
    fn with_example_snapshot(mut self, snap: Option<ExampleTabSnapshot>) -> Self {
        if let Some(snap) = snap {
            let (display, is_json) = example_display(&snap.example);
            let mut example = ExampleTab::new(
                snap.collection_id,
                snap.request_id,
                snap.request_name,
                snap.index,
                snap.example,
            );
            example.show_headers = snap.show_headers;
            self.example = Some(example);
            self.set_viewer_content(display, is_json);
        }
        self
    }
}

/// What a new tab's editors open on.
struct EditorText<'a> {
    url: String,
    body: &'a str,
    body_syntax: &'a str,
    graphql_variables: &'a str,
    pre_request_script: &'a str,
    test_script: &'a str,
    docs: &'a str,
}

impl EditorText<'static> {
    const EMPTY: Self = Self {
        url: String::new(),
        body: "",
        body_syntax: "json",
        graphql_variables: "",
        pre_request_script: "",
        test_script: "",
        docs: "",
    };
}

/// One expanded form-value editor: the current page into `starts`, plus the
/// code editor showing exactly that page.
///
/// The editor never holds the whole value — page turns rebuild it from the
/// current slice — so even a multi-megabyte value only ever costs one bounded
/// page. Edits write straight back into the field value (see
/// [`FormValueEditor::update_editor`]), so this is a real editor, not a
/// preview: what you type is what gets sent, saved and copied.
pub struct FormValueEditor {
    page: usize,
    starts: Vec<usize>,
    /// Byte length of the page the editor currently shows. Tracked instead
    /// of recomputed so the toolbar and write-back never scan the value.
    /// Refreshed on every page turn and every committed edit.
    current_len: usize,
    editor: NyawitEditor,
}

impl FormValueEditor {
    /// Open `value` on its first page, computing page starts once.
    pub fn open(value: &str) -> Self {
        let starts = page_starts(value);
        let (start, end) = Self::span_for(&starts, 0, value);
        let page_text = value.get(start..end).unwrap_or("");
        // Plain text, not sniffed: this is an arbitrary payload, and syntax
        // highlighting would tokenize up to a page for no editing benefit.
        Self {
            page: 0,
            starts,
            current_len: page_text.len(),
            editor: make_nyawit_editor(page_text, "txt"),
        }
    }

    /// Current page, zero-based.
    pub fn page(&self) -> usize {
        self.page
    }

    /// Number of pages (always at least one, even for an empty value).
    ///
    /// Derived from the last page turn, so it can lag the value by edits
    /// made since: cosmetic only, and the next turn recomputes it. Page
    /// turns (not a bigger limit) are what keep every byte reachable.
    pub fn page_count(&self) -> usize {
        self.starts.len().max(1)
    }

    /// Byte range of the current page within `value`, for display sizes.
    /// Clamped defensively; the UI never slices with it.
    pub fn page_span(&self, value: &str) -> (usize, usize) {
        let start = self
            .starts
            .get(self.page)
            .copied()
            .unwrap_or(0)
            .min(value.len());
        let end = start.saturating_add(self.current_len).min(value.len());
        (start, end)
    }

    fn span_for(starts: &[usize], page: usize, value: &str) -> (usize, usize) {
        let page = page.min(starts.len().max(1) - 1);
        let start = starts.get(page).copied().unwrap_or(0).min(value.len());
        let end = starts
            .get(page + 1)
            .copied()
            .unwrap_or(value.len())
            .clamp(start, value.len());
        (start, end)
    }

    /// Show page `page` (clamped), rebuilding the editor for that slice.
    ///
    /// Page starts are recomputed from the value first: edits change page
    /// lengths, so a table from before the edits would mis-slice. The value
    /// itself is always current (every committed edit splices it at once),
    /// so recomputing here — once per turn, never per frame or keystroke —
    /// is both cheap and exact.
    pub fn show_page(&mut self, value: &str, page: usize) {
        self.starts = page_starts(value);
        self.page = page.min(self.page_count() - 1);
        let (start, end) = Self::span_for(&self.starts, self.page, value);
        let page_text = value.get(start..end).unwrap_or("");
        self.current_len = page_text.len();
        self.editor = make_nyawit_editor(page_text, "txt");
    }

    /// Step one page forward or back, clamped at the ends.
    pub fn turn(&mut self, value: &str, next: bool) {
        let last = self.page_count() - 1;
        let page = if next {
            (self.page + 1).min(last)
        } else {
            self.page.saturating_sub(1)
        };
        self.show_page(value, page);
    }

    /// The editor rendering the current page.
    pub fn editor(&self) -> &NyawitEditor {
        &self.editor
    }

    #[cfg(test)]
    pub fn editor_mut(&mut self) -> &mut NyawitEditor {
        &mut self.editor
    }

    /// Forward an editor event, writing content edits back into the field
    /// value. Returns the editor's task and whether the value changed.
    ///
    /// Write-back splices only the current page slice, so a keystroke costs
    /// one page, not the whole value. The span comes from the tracked page
    /// start/length (both refreshed on every turn and commit), and the
    /// splice range is re-validated as a char boundary first — with
    /// `panic = "abort"` a mid-character slice would kill the app, so a
    /// stale table resyncs instead of slicing.
    pub fn update_editor(
        &mut self,
        value: &mut String,
        message: &crate::ui::widgets::nyawit_editor::Msg,
    ) -> (iced::Task<crate::ui::widgets::nyawit_editor::Msg>, bool) {
        let task = self.editor.update(message);
        if !message.edits_content() {
            return (task, false);
        }
        let Some((start, end)) = self.write_span(value) else {
            // The table disagrees with the value (only possible if the value
            // changed behind the viewer's back): rebuild from the value
            // rather than risk a bad splice. Nothing is lost — the value
            // itself is untouched.
            self.show_page(value, self.page);
            return (iced::Task::none(), false);
        };
        let new_page = self.editor.content();
        if value.get(start..end) == Some(new_page.as_str()) {
            return (task, false);
        }
        value.replace_range(start..end, &new_page);
        self.current_len = new_page.len();
        (task, true)
    }

    /// The splice range for the current page, or `None` when the cached
    /// table no longer lines up with the value.
    fn write_span(&self, value: &str) -> Option<(usize, usize)> {
        let start = *self.starts.get(self.page)?;
        let end = start.checked_add(self.current_len)?;
        if end > value.len() || !value.is_char_boundary(start) || !value.is_char_boundary(end) {
            return None;
        }
        Some((start, end))
    }

    fn apply_theme(&mut self) {
        self.editor.sync_theme();
    }
}

/// Byte offsets where each viewer page starts (first is always 0), so the
/// editor can show any slice of a large body without holding it all.
///
/// Each page covers at most `VIEWER_PAGE_BYTES` bytes *and* at most
/// `VIEWER_PAGE_LINES` lines — whichever binds first — so both freeze
/// vectors (one giant wrapped line, or a flood of tiny lines) stay bounded.
/// Pages tile contiguously: nothing is skipped between them.
///
/// Always cuts on a `char` boundary — slicing a `str` by a byte index that
/// lands inside a multi-byte UTF-8 sequence panics, and with `panic = "abort"`
/// that would take the whole app down on any non-ASCII response.
pub fn page_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut start = 0;
    while start < text.len() {
        let end = page_end(text, start);
        if end >= text.len() {
            break;
        }
        starts.push(end);
        start = end;
    }
    starts
}

/// End offset of the page starting at `start`: at most `VIEWER_PAGE_BYTES`
/// ahead and at most `VIEWER_PAGE_LINES` newlines in. Always a `char`
/// boundary, always past `start` (when `start` is inside the text).
fn page_end(text: &str, start: usize) -> usize {
    let end = floor_char_boundary(text, (start + VIEWER_PAGE_BYTES).min(text.len()));
    // Newlines are single bytes that can never hide inside a multi-byte
    // sequence, so these byte offsets are always char boundaries — and byte
    // scanning is far cheaper than decoding chars.
    let mut seen = 0usize;
    for (j, &b) in text.as_bytes()[start..end].iter().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen > VIEWER_PAGE_LINES {
                return start + j;
            }
        }
    }
    end
}

/// Largest `char` boundary in `text` at or below `byte` (`byte` is clamped
/// into range first, so this never panics).
fn floor_char_boundary(text: &str, byte: usize) -> usize {
    let mut candidate = byte.min(text.len());
    while candidate > 0 && !text.is_char_boundary(candidate) {
        candidate -= 1;
    }
    candidate
}

/// Syntax token for a given body type.
pub fn body_syntax(body_type: BodyType) -> &'static str {
    match body_type {
        BodyType::Raw(kind) => kind.syntax(),
        // GraphQL has no syntax in the editor's default set, and its queries
        // are brace-delimited — plain text is the honest answer here.
        _ => "txt",
    }
}

/// Syntax token for a body, preferring what the content actually looks like.
///
/// The declared body type is often out of step with the buffer: a request saved
/// or imported with type `None`/`Text` frequently holds JSON, and until the user
/// happens to flip the picker it would be tokenized as plain text — pasted JSON
/// showing up with no highlighting at all. Sniffing the content means
/// highlighting follows what is really there, while the declared type still
/// decides how the request is *sent*.
pub fn body_syntax_for(body_type: BodyType, content: &str) -> &'static str {
    if body_syntax(body_type) == "json" || looks_like_json_body(body_type, content) {
        "json"
    } else {
        "txt"
    }
}

/// Whether content-based JSON detection applies. A GraphQL query is itself
/// brace-delimited (`{ me { id } }`), so sniffing there would tokenize every
/// query as JSON.
pub fn looks_like_json_body(body_type: BodyType, content: &str) -> bool {
    !matches!(body_type, BodyType::GraphQL) && has_json_shape(content)
}

/// Cheap structural check for JSON: does the text start with `{`/`[` and end
/// with the matching bracket?
///
/// Deliberately not a full parse — this runs while the user is mid-edit, when
/// the body is usually *invalid* JSON, and it should still be highlighted as
/// JSON. Only the outermost shape is considered.
pub fn has_json_shape(content: &str) -> bool {
    let trimmed = content.trim();
    matches!(
        (trimmed.as_bytes().first(), trimmed.as_bytes().last()),
        (Some(b'{'), Some(b'}')) | (Some(b'['), Some(b']'))
    )
}

/// Create a Nyawit library editor for the given content and syntax,
/// themed from the app's active theme by the adapter.
pub fn make_nyawit_editor(content: &str, syntax: &str) -> NyawitEditor {
    NyawitEditor::new(content, syntax, false)
}

pub struct TabManager {
    pub tabs: Vec<RequestTabState>,
    pub active: usize,
    /// Snapshots of recently closed tabs, newest last, for Reopen Closed
    /// Tab. Runtime only: a restart starts with none.
    pub closed: Vec<TabSnapshot>,
}

/// How many closed tabs Reopen Closed Tab remembers.
pub const CLOSED_TABS_KEPT: usize = 20;

impl Default for TabManager {
    fn default() -> Self {
        Self {
            tabs: vec![RequestTabState::new()],
            active: 0,
            closed: Vec::new(),
        }
    }
}

/// Total response bytes (raw body + display text + HTML fallback +
/// find matches) retained across all tabs. Past this, inactive tabs'
/// responses are evicted oldest-cost first — see
/// [`TabManager::enforce_memory_budget`]. Generous enough that ordinary
/// work never notices; bounded at 64 MB so dozens of large responses
/// cannot keep desktop RAM bloated for the life of the window.
pub const TAB_RESPONSE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

impl TabManager {
    /// Response bytes one tab retains.
    fn retained_response_bytes(tab: &RequestTabState) -> usize {
        tab.viewer_full.len()
            + tab.response.as_ref().map_or(0, |r| r.body.len())
            + tab.html_fallback_text.as_ref().map_or(0, String::len)
            + tab.viewer_search.matches.len() * std::mem::size_of::<std::ops::Range<usize>>()
    }

    /// Evict inactive tabs' retained responses until the total fits
    /// `budget`. The active tab is never evicted, however large its
    /// response: what the user is looking at stays. An evicted tab
    /// keeps its status, headers and timing; its body is replaced by a
    /// note saying why, so switching back never shows silent emptiness.
    /// Returns how many tabs were evicted.
    pub fn enforce_memory_budget(&mut self, budget: usize) -> usize {
        let mut total: usize = self.tabs.iter().map(Self::retained_response_bytes).sum();
        let mut evicted = 0;
        while total > budget {
            // Largest inactive holder first: fewest evictions to fit.
            let Some(index) = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != self.active)
                .max_by_key(|(_, tab)| Self::retained_response_bytes(tab))
                .map(|(index, _)| index)
            else {
                break;
            };
            let held = Self::retained_response_bytes(&self.tabs[index]);
            if held == 0 {
                break;
            }
            let tab = &mut self.tabs[index];
            let original = tab
                .response
                .as_ref()
                .map_or(tab.viewer_full.len(), |r| r.body_size.max(r.body.len()));
            if let Some(response) = &mut tab.response {
                response.body = String::new();
                response.body.shrink_to_fit();
            }
            tab.html_fallback_text = None;
            tab.response_preview = ResponsePreview::None;
            tab.response_tools.diff_base = None;
            tab.viewer_search.matches = Vec::new();
            tab.viewer_search.matches.shrink_to_fit();
            tab.viewer_search.unscanned = None;
            tab.viewer_search.scan_ready = false;
            tab.viewer_search.scanning = None;
            tab.set_viewer_content(
                "Response body released to stay within the tab memory budget.\n\
                 Send the request again to fetch it."
                    .to_owned(),
                false,
            );
            tab.viewer_full.shrink_to_fit();
            tab.response_truncated_bytes = Some(original);
            total = total.saturating_sub(held);
            evicted += 1;
        }
        evicted
    }

    pub fn active_tab(&self) -> &RequestTabState {
        &self.tabs[self.active]
    }

    pub fn active_tab_mut(&mut self) -> &mut RequestTabState {
        let tab = &mut self.tabs[self.active];
        tab.materialize_editors();
        tab
    }

    /// The open tab with `id`, for results that arrive after the user may
    /// have switched tabs or closed this one.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut RequestTabState> {
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        tab.materialize_editors();
        Some(tab)
    }

    /// A new tab, always pushed and revealed at once. (The `NewTab`
    /// *message* handler is the one that reveals the start placeholder
    /// instead of duplicating it; this constructor always makes a tab.)
    pub fn new_tab(&mut self) {
        let mut tab = RequestTabState::new();
        crate::message::RequestKind::Http
            .tab_title()
            .clone_into(&mut tab.title);
        tab.revealed = true;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// A new tab preset for `kind`: titled for the protocol and opened on
    /// its URL scheme, ready to type a host into.
    pub fn new_tab_of(&mut self, kind: crate::message::RequestKind) {
        // The untouched startup placeholder becomes the HTTP tab instead of
        // sitting beside a duplicate (the `NewTab` handler does the same);
        // a non-HTTP preset always gets its own tab.
        if kind == crate::message::RequestKind::Http && self.shows_start() {
            self.reveal_active();
            return;
        }
        let mut tab = RequestTabState::new();
        kind.tab_title().clone_into(&mut tab.title);
        if !kind.preset_url().is_empty() {
            tab.set_url(kind.preset_url().to_owned());
        }
        tab.revealed = true;
        if self.shows_start() {
            self.tabs[0] = tab;
            self.active = 0;
        } else {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
        }
    }

    /// The workspace is a single untouched tab: show the Start card in
    /// place of the tab chip, the URL row and the panes.
    pub fn shows_start(&self) -> bool {
        matches!(self.tabs.as_slice(), [tab] if tab.is_pristine() && !tab.revealed)
    }

    /// Mark the active tab as worked with.
    pub fn reveal_active(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.revealed = true;
        }
    }

    /// Closes the tab at `idx`, keeping the active tab active. Closing the
    /// last tab leaves a fresh one.
    pub fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if !self.tabs[idx].is_pristine() {
            self.closed.push(TabSnapshot::from(&self.tabs[idx]));
            if self.closed.len() > CLOSED_TABS_KEPT {
                self.closed.remove(0);
            }
        }
        if self.tabs.len() == 1 {
            self.tabs[0] = RequestTabState::new();
            return;
        }
        self.tabs.remove(idx);
        if idx < self.active || self.active == self.tabs.len() {
            self.active -= 1;
        }
        // The tab that becomes (or stays) active shows its editors now.
        self.tabs[self.active].materialize_editors();
    }

    /// Closes the tab with `id`, if it is still open.
    pub fn close(&mut self, id: &str) {
        if let Some(idx) = self.tabs.iter().position(|t| t.id == id) {
            self.close_tab(idx);
        }
    }

    pub fn switch_to(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.active = idx;
            // A lazily restored tab builds its editors here, on first
            // activation.
            self.tabs[idx].materialize_editors();
        }
    }

    /// Pins or unpins the tab with `id`. Pinning moves it behind the
    /// tabs already pinned, as browsers keep pinned tabs first;
    /// unpinning moves it to just after the pinned block. The active
    /// tab stays active either way.
    pub fn toggle_pin(&mut self, id: &str) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let active_id = self.tabs[self.active].id.clone();
        let mut tab = self.tabs.remove(idx);
        tab.pinned = !tab.pinned;
        // Either way it lands at the edge of the pinned block: last
        // pinned when pinning, first unpinned when unpinning.
        let at = self.tabs.iter().filter(|t| t.pinned).count();
        self.tabs.insert(at, tab);
        self.active = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .unwrap_or(0);
    }

    /// Duplicates the tab with `id` right after it and activates the
    /// copy: same request content, a fresh tab id, unpinned, and no
    /// saved placement, so saving the copy asks where (it never
    /// silently overwrites the original's file). Example and Git diff
    /// tabs are views, not drafts, and are not duplicated.
    pub fn duplicate(&mut self, id: &str) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        if self.tabs[idx].is_example() || self.tabs[idx].is_git_diff() {
            return false;
        }
        let mut snap = TabSnapshot::from(&self.tabs[idx]);
        snap.id = uuid::Uuid::new_v4().to_string();
        snap.saved_as = None;
        snap.pinned = false;
        snap.modified = true;
        let mut tab = RequestTabState::from_snapshot_deferred(snap);
        tab.revealed = true;
        // The copy is unpinned, so duplicating a pinned tab must not
        // drop it inside the pinned block: it lands right after the
        // block (after the original when that is already unpinned).
        let at = if self.tabs[idx].pinned {
            self.tabs.iter().filter(|t| t.pinned).count()
        } else {
            idx + 1
        };
        self.tabs.insert(at, tab);
        self.active = at;
        true
    }

    /// Closes every tab but `id` and the pinned ones. Dirty tabs are
    /// never dropped silently: they stay open and their ids come back
    /// so the caller can walk the close prompt over them one by one.
    /// Returns (closed, dirty ids kept for the prompt); closed tabs
    /// land on the reopen stack.
    pub fn close_others(&mut self, id: &str) -> (usize, Vec<String>) {
        if !self.tabs.iter().any(|t| t.id == id) {
            return (0, Vec::new());
        }
        let keep: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| t.id == id || t.pinned)
            .map(|t| t.id.clone())
            .collect();
        let (closed, dirty) = self.close_picked(|t| !keep.contains(&t.id));
        if let Some(idx) = self.tabs.iter().position(|t| t.id == id) {
            self.active = idx;
        }
        (closed, dirty)
    }

    /// The unmodified tabs `pick` selects, and the picked tabs kept
    /// for their unsaved edits.
    fn doomed(&self, pick: impl Fn(&RequestTabState) -> bool) -> (Vec<String>, Vec<String>) {
        let mut doomed = Vec::new();
        let mut dirty = Vec::new();
        for tab in self.tabs.iter().filter(|t| pick(t)) {
            if tab.modified {
                dirty.push(tab.id.clone());
            } else {
                doomed.push(tab.id.clone());
            }
        }
        (doomed, dirty)
    }

    fn close_picked(&mut self, pick: impl Fn(&RequestTabState) -> bool) -> (usize, Vec<String>) {
        let (doomed, dirty) = self.doomed(pick);
        for tab_id in &doomed {
            self.close(tab_id);
        }
        (doomed.len(), dirty)
    }

    /// Closes the unpinned tabs after `id`; dirty ones come back for
    /// the prompt. Returns (closed, dirty ids).
    pub fn close_to_right(&mut self, id: &str) -> (usize, Vec<String>) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return (0, Vec::new());
        };
        let right: Vec<String> = self.tabs[idx + 1..]
            .iter()
            .filter(|t| !t.pinned)
            .map(|t| t.id.clone())
            .collect();
        self.close_picked(|t| right.contains(&t.id))
    }

    /// Closes the unpinned tabs before `id` (Bruno's Close Tabs to
    /// the Left); dirty ones come back for the prompt.
    pub fn close_to_left(&mut self, id: &str) -> (usize, Vec<String>) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return (0, Vec::new());
        };
        let left: Vec<String> = self.tabs[..idx]
            .iter()
            .filter(|t| !t.pinned)
            .map(|t| t.id.clone())
            .collect();
        self.close_picked(|t| left.contains(&t.id))
    }

    /// Closes every tab, pinned included (Bruno/Postman Close All);
    /// dirty ones come back for the prompt.
    pub fn close_all(&mut self) -> (usize, Vec<String>) {
        self.close_picked(|_| true)
    }

    /// Closes every tab with no unsaved edits (Bruno's Close Saved
    /// Tabs), pinned included; dirty tabs simply stay.
    pub fn close_saved(&mut self) -> (usize, Vec<String>) {
        let (closed, _) = self.close_picked(|t| !t.modified);
        (closed, Vec::new())
    }

    /// Moves the tab with `id` one place left (`delta` -1) or right
    /// (+1), staying inside its pinned/unpinned block. Returns whether
    /// it moved; the active tab stays active.
    pub fn move_tab(&mut self, id: &str, delta: i8) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return false;
        };
        let target = idx as i32 + i32::from(delta);
        if target < 0 || target as usize >= self.tabs.len() {
            return false;
        }
        let target = target as usize;
        if self.tabs[idx].pinned != self.tabs[target].pinned {
            return false;
        }
        let active_id = self.tabs[self.active].id.clone();
        self.tabs.swap(idx, target);
        self.active = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .unwrap_or(0);
        true
    }

    /// Reopens the most recently closed tab and activates it.
    pub fn reopen_closed(&mut self) -> bool {
        let Some(index) = self.closed.len().checked_sub(1) else {
            return false;
        };
        self.reopen_closed_at(index)
    }

    /// Reopens the closed tab at `index` of the recently-closed stack
    /// (newest last) and activates it. When its saved request is open
    /// again already (reopened from the sidebar meanwhile), that tab
    /// is focused and the stale snapshot dropped instead of creating
    /// a second tab with the same identity. A pinned snapshot returns
    /// to the pinned block; any other lands at the end.
    pub fn reopen_closed_at(&mut self, index: usize) -> bool {
        if index >= self.closed.len() {
            return false;
        }
        let mut snap = self.closed.remove(index);
        if let Some((collection_id, request_id)) = &snap.saved_as
            && let Some(idx) = self.tabs.iter().position(|t| {
                t.saved_as
                    .as_ref()
                    .is_some_and(|(c, r)| c == collection_id && r == request_id)
            })
        {
            self.switch_to(idx);
            self.reveal_active();
            return true;
        }
        if self.tabs.iter().any(|t| t.id == snap.id) {
            snap.id = uuid::Uuid::new_v4().to_string();
        }
        let mut tab = RequestTabState::from_snapshot_deferred(snap);
        tab.revealed = true;
        if self.shows_start() {
            self.tabs[0] = tab;
            self.active = 0;
        } else if tab.pinned {
            let at = self.tabs.iter().filter(|t| t.pinned).count();
            self.tabs.insert(at, tab);
            self.active = at;
        } else {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
        }
        true
    }

    /// Bruno's click: focus the tab already showing `req` — matched by
    /// (collection, request), never by request id alone, so two
    /// collections holding the same id cannot steal each other's tab —
    /// or open it in a new tab at the end.
    pub fn open_request(&mut self, req: &SavedRequest) {
        if let Some(idx) = self.tabs.iter().position(|t| {
            t.saved_as
                .as_ref()
                .is_some_and(|(c, r)| c == &req.collection_id && r == &req.id)
        }) {
            self.switch_to(idx);
        } else {
            self.push_request(req);
        }
        self.reveal_active();
    }

    /// Postman's Open in New Tab: always a fresh tab for `req`, even
    /// when one is already open. Both tabs keep the same `saved_as`;
    /// a plain sidebar click focuses the first of them.
    pub fn open_request_in_new_tab(&mut self, req: &SavedRequest) {
        self.push_request(req);
        self.reveal_active();
    }

    fn push_request(&mut self, req: &SavedRequest) {
        if self.shows_start() {
            // Don't leave the hidden startup placeholder beside the newly
            // opened request as an extra duplicate tab.
            self.tabs[0] = RequestTabState::from_saved(req);
            self.active = 0;
        } else {
            self.tabs.push(RequestTabState::from_saved(req));
            self.active = self.tabs.len() - 1;
        }
    }

    /// Opens example `index` of `req` in its read-only tab, or focuses
    /// the tab already showing it (refreshed, in case it was renamed
    /// since). One tab per example, as in Bruno.
    pub fn open_example(&mut self, req: &SavedRequest, index: usize) {
        let Some(example) = req.examples.get(index).cloned() else {
            return;
        };
        if let Some(idx) = self.tabs.iter().position(|t| {
            t.example.as_ref().is_some_and(|e| {
                e.collection_id == req.collection_id && e.request_id == req.id && e.index == index
            })
        }) {
            self.switch_to(idx);
            let tab = &mut self.tabs[idx];
            tab.title.clone_from(&example.name);
            let response_changed = match &mut tab.example {
                Some(open) => {
                    open.request_name.clone_from(&req.name);
                    open.refresh(example.clone())
                }
                None => false,
            };
            if response_changed {
                let (display, is_json) = example_display(&example);
                tab.set_viewer_content(display, is_json);
            }
        } else if self.shows_start() {
            self.tabs[0] = RequestTabState::from_example(req, index, example);
            self.active = 0;
        } else {
            self.tabs
                .push(RequestTabState::from_example(req, index, example));
            self.active = self.tabs.len() - 1;
        }
        self.reveal_active();
    }

    /// Opens the Git diff editor tab on `path`, titled `title` (the
    /// file's friendly name), or retitles and focuses the diff tab
    /// already open: `IntelliJ` keeps one diff tab whose content
    /// follows the file picked in the Commit window.
    pub fn open_git_diff(&mut self, title: String, path: String) {
        if let Some(idx) = self.tabs.iter().position(RequestTabState::is_git_diff) {
            self.switch_to(idx);
            let tab = &mut self.tabs[idx];
            tab.title = title;
            tab.git_diff_path = Some(path);
        } else {
            let mut tab = RequestTabState::new();
            tab.title = title;
            tab.git_diff_path = Some(path);
            tab.revealed = true;
            if self.shows_start() {
                self.tabs[0] = tab;
                self.active = 0;
            } else {
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
            }
        }
        self.reveal_active();
    }
}

// ── Serialisable snapshot for session persistence ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabSnapshot {
    pub id: String,
    pub title: String,
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<KeyValue>,
    pub params: Vec<KeyValue>,
    pub body_type: BodyType,
    pub body: String,
    #[serde(default)]
    pub graphql_variables: String,
    pub form_fields: Vec<FormField>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_file_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_file_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_file_mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_file_size: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_file_tus: bool,
    #[serde(default, skip_serializing_if = "BinaryBody::is_empty")]
    pub binary_body: BinaryBody,
    pub auth_type: AuthType,
    pub bearer_token: String,
    pub basic_user: String,
    pub basic_pass: String,
    pub api_key_name: String,
    pub api_key_value: String,
    pub api_key_location: ApiKeyLocation,
    pub cookie_string: String,
    #[serde(default)]
    pub cookies: Vec<KeyValue>,
    #[serde(default)]
    pub jwt_secret: String,
    #[serde(default)]
    pub jwt_subject: String,
    #[serde(default = "default_jwt_algo")]
    pub jwt_algo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_token_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_auth_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_device_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_revoke_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_client_secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_scopes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_access_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_refresh_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_expires_at: Option<u64>,
    // Enterprise auth, mirroring `SavedRequest`: absent (and empty on
    // read) unless set, so pre-field sessions keep loading as they did.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest_user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest_pass: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_pass: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_domain: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_access_key_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_secret_access_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_session_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_service: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_region: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_profile_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_consumer_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_consumer_secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_access_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_access_token_secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_callback_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_verifier: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_signature_method: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_private_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_private_key_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_timestamp: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_nonce: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_realm: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_placement: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_grant: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_credentials_placement: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_password: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oauth1_include_body_hash: bool,
    pub pre_request_script: String,
    pub test_script: String,
    pub saved_as: Option<(String, String)>,
    #[serde(default)]
    pub active_request_tab: crate::message::RequestTab,
    #[serde(default)]
    pub active_response_tab: crate::message::ResponseTab,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub modified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<crate::domain::collection::RequestExample>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<crate::domain::collection::Assertion>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub docs: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "nyawit_core::domain::network::NetworkSettings::is_default"
    )]
    pub network: nyawit_core::domain::network::NetworkSettings,
    /// Set when the tab showed a saved example read-only; it reopens
    /// as that example tab, not as an editable draft of its request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<ExampleTabSnapshot>,
    /// Set when the tab was the Git diff editor tab; it reopens on
    /// that file's diff, read again from git.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_diff_path: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    // Protocol configuration the user typed or picked (WS/SSE/gRPC),
    // absent at its default so plain HTTP tabs and pre-field sessions
    // serialize exactly as before. Feeds, responses and the resolved
    // handshake headers a connect captured are never persisted: they
    // can carry Auth secrets and are stale after a restart anyway.
    /// The unsent WebSocket message draft.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ws_draft: String,
    /// The WebSocket config sub-tab left open.
    #[serde(default, skip_serializing_if = "ws_tab_is_default")]
    pub ws_active_tab: WsConfigTab,
    /// The SSE config sub-tab left open.
    #[serde(default, skip_serializing_if = "sse_tab_is_default")]
    pub sse_active_tab: SseConfigTab,
    /// The gRPC request JSON being edited; empty is the default
    /// `"{}"` editor content, which is not stored.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grpc_request_json: String,
    /// The gRPC local schema path; empty means server reflection.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grpc_schema_path: String,
    /// The gRPC service picked, kept for the next Discover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_selected_service: Option<String>,
    /// The gRPC method picked, kept for the next Discover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_selected_method: Option<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde skip_serializing_if passes a reference
fn ws_tab_is_default(tab: &WsConfigTab) -> bool {
    *tab == WsConfigTab::default()
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde skip_serializing_if passes a reference
fn sse_tab_is_default(tab: &SseConfigTab) -> bool {
    *tab == SseConfigTab::default()
}

/// The persisted half of an [`ExampleTab`]; its editors rebuild on open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleTabSnapshot {
    pub collection_id: String,
    pub request_id: String,
    pub request_name: String,
    pub index: usize,
    pub example: crate::domain::collection::RequestExample,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_headers: bool,
}

/// The timeout field's text for a stored value: empty for the default.
fn timeout_text(timeout_ms: Option<u64>) -> String {
    timeout_ms.map_or_else(String::new, |ms| ms.to_string())
}

fn default_jwt_algo() -> String {
    "HS256".to_owned()
}

impl From<&RequestTabState> for TabSnapshot {
    fn from(t: &RequestTabState) -> Self {
        // Exhaustive on purpose (no `..`): every `RequestTabState` field is
        // named here — persisted ones are copied, runtime-only ones are
        // `_`. Adding a field to `RequestTabState` fails to compile until
        // it is classified one way or the other, so a new request field
        // can never again silently drop out of the session.
        let RequestTabState {
            id,
            title,
            method,
            url,
            url_editor: _,
            headers,
            params,
            body_type,
            body_editor,
            graphql_variables_editor,
            gql_schema: _,
            gql_overlay: _,
            gql_fetching: _,
            form_fields,
            body_file_path,
            body_file_name,
            body_file_mime,
            body_file_size,
            body_file_tus,
            transfer: _,
            transfer_cancel: _,
            binary_body,
            custom_method_input: _,
            custom_method_open: _,
            form_viewers: _,
            auth_type,
            bearer_token,
            basic_user,
            basic_pass,
            api_key_name,
            api_key_value,
            api_key_location,
            cookie_string,
            cookies,
            jwt_secret,
            jwt_subject,
            jwt_algo,
            oauth_token_url,
            oauth_auth_url,
            oauth_device_url,
            oauth_revoke_url,
            oauth_client_id,
            oauth_client_secret,
            oauth_scopes,
            oauth_access_token,
            oauth_refresh_token,
            oauth_expires_at,
            digest_user,
            digest_pass,
            ntlm_user,
            ntlm_pass,
            ntlm_domain,
            aws_access_key_id,
            aws_secret_access_key,
            aws_session_token,
            aws_service,
            aws_region,
            aws_profile_name,
            oauth1_consumer_key,
            oauth1_consumer_secret,
            oauth1_access_token,
            oauth1_access_token_secret,
            oauth1_callback_url,
            oauth1_verifier,
            oauth1_signature_method,
            oauth1_private_key,
            oauth1_private_key_type,
            oauth1_timestamp,
            oauth1_nonce,
            oauth1_version,
            oauth1_realm,
            oauth1_placement,
            oauth_grant,
            oauth_credentials_placement,
            oauth_username,
            oauth_password,
            oauth1_include_body_hash,
            examples,
            assertions,
            docs,
            description,
            tags,
            network,
            max_redirects_input: _,
            proxy_input: _,
            docs_editor: _,
            docs_editing: _,
            tag_input: _,
            example,
            git_diff_path,
            oauth_in_flight: _,
            oauth_advanced_open: _,
            oauth_cancel: _,
            oauth_device_prompt: _,
            pre_request_editor,
            test_editor,
            active_request_tab,
            active_response_tab,
            response: _,
            previous_response: _,
            response_tools: _,
            response_view: _,
            sent: _,
            failure_details_open: _,
            strip_label: _,
            revealed: _,
            is_loading: _,
            modified,
            named_transient: _,
            pinned,
            body_indent_tabs: _,
            response_editor: _,
            response_viewer_lines: _,
            response_truncated_bytes: _,
            viewer_full: _,
            viewer_page_starts: _,
            html_fallback_text: _,
            viewer_page: _,
            viewer_search: _,
            viewer_full_is_json: _,
            viewer_processing: _,
            response_preview: _,
            test_results: _,
            assertion_results: _,
            script_error: _,
            script_logs: _,
            console_editor: _,
            ws,
            sse,
            gql_sub: _,
            grpc,
            saved_as,
            jobs: _,
            undo: _,
            redo: _,
            last_edit: _,
            headers_bulk: _,
            params_bulk: _,
            show_basic_pass: _,
            timeout_ms,
            timeout_input: _,
            deferred_editors,
        } = t;
        Self {
            id: id.clone(),
            title: title.clone(),
            method: method.clone(),
            url: url.clone(),
            headers: headers.clone(),
            params: params.clone(),
            body_type: *body_type,
            body: deferred_editors
                .as_ref()
                .map_or_else(|| body_editor.content(), |deferred| deferred.body.clone()),
            graphql_variables: deferred_editors.as_ref().map_or_else(
                || graphql_variables_editor.content(),
                |deferred| deferred.graphql_variables.clone(),
            ),
            form_fields: form_fields.clone(),
            body_file_path: body_file_path.clone(),
            body_file_name: body_file_name.clone(),
            body_file_mime: body_file_mime.clone(),
            body_file_size: *body_file_size,
            body_file_tus: *body_file_tus,
            binary_body: binary_body.clone(),
            auth_type: auth_type.clone(),
            bearer_token: bearer_token.clone(),
            basic_user: basic_user.clone(),
            basic_pass: basic_pass.clone(),
            api_key_name: api_key_name.clone(),
            api_key_value: api_key_value.clone(),
            api_key_location: *api_key_location,
            cookie_string: cookie_string.clone(),
            cookies: cookies.clone(),
            jwt_secret: jwt_secret.clone(),
            jwt_subject: jwt_subject.clone(),
            jwt_algo: jwt_algo.clone(),
            oauth_token_url: oauth_token_url.clone(),
            oauth_auth_url: oauth_auth_url.clone(),
            oauth_device_url: oauth_device_url.clone(),
            oauth_revoke_url: oauth_revoke_url.clone(),
            oauth_client_id: oauth_client_id.clone(),
            oauth_client_secret: oauth_client_secret.clone(),
            oauth_scopes: oauth_scopes.clone(),
            oauth_access_token: oauth_access_token.clone(),
            oauth_refresh_token: oauth_refresh_token.clone(),
            oauth_expires_at: *oauth_expires_at,
            digest_user: digest_user.clone(),
            digest_pass: digest_pass.clone(),
            ntlm_user: ntlm_user.clone(),
            ntlm_pass: ntlm_pass.clone(),
            ntlm_domain: ntlm_domain.clone(),
            aws_access_key_id: aws_access_key_id.clone(),
            aws_secret_access_key: aws_secret_access_key.clone(),
            aws_session_token: aws_session_token.clone(),
            aws_service: aws_service.clone(),
            aws_region: aws_region.clone(),
            aws_profile_name: aws_profile_name.clone(),
            oauth1_consumer_key: oauth1_consumer_key.clone(),
            oauth1_consumer_secret: oauth1_consumer_secret.clone(),
            oauth1_access_token: oauth1_access_token.clone(),
            oauth1_access_token_secret: oauth1_access_token_secret.clone(),
            oauth1_callback_url: oauth1_callback_url.clone(),
            oauth1_verifier: oauth1_verifier.clone(),
            oauth1_signature_method: oauth1_signature_method.clone(),
            oauth1_private_key: oauth1_private_key.clone(),
            oauth1_private_key_type: oauth1_private_key_type.clone(),
            oauth1_timestamp: oauth1_timestamp.clone(),
            oauth1_nonce: oauth1_nonce.clone(),
            oauth1_version: oauth1_version.clone(),
            oauth1_realm: oauth1_realm.clone(),
            oauth1_placement: oauth1_placement.clone(),
            oauth_grant: oauth_grant.clone(),
            oauth_credentials_placement: oauth_credentials_placement.clone(),
            oauth_username: oauth_username.clone(),
            oauth_password: oauth_password.clone(),
            oauth1_include_body_hash: *oauth1_include_body_hash,
            pre_request_script: deferred_editors.as_ref().map_or_else(
                || pre_request_editor.content(),
                |deferred| deferred.pre_request_script.clone(),
            ),
            test_script: deferred_editors.as_ref().map_or_else(
                || test_editor.content(),
                |deferred| deferred.test_script.clone(),
            ),
            saved_as: saved_as.clone(),
            active_request_tab: active_request_tab.clone(),
            active_response_tab: active_response_tab.clone(),
            modified: *modified,
            timeout_ms: *timeout_ms,
            examples: examples.clone(),
            assertions: assertions.clone(),
            docs: docs.clone(),
            description: description.clone(),
            tags: tags.clone(),
            network: network.clone(),
            example: example.as_ref().map(|e| ExampleTabSnapshot {
                collection_id: e.collection_id.clone(),
                request_id: e.request_id.clone(),
                request_name: e.request_name.clone(),
                index: e.index,
                example: e.example.clone(),
                show_headers: e.show_headers,
            }),
            git_diff_path: git_diff_path.clone(),
            pinned: *pinned,
            // Only the typed/picked protocol configuration (see the
            // field docs): never the feeds, the last gRPC response,
            // or the resolved handshake headers.
            ws_draft: ws.draft.clone(),
            ws_active_tab: ws.active_tab,
            sse_active_tab: sse.active_tab,
            grpc_request_json: {
                let json = grpc.request_editor.content();
                // The default editor content (and an emptied one,
                // which sends as `{}` too) stores as absent.
                if json.is_empty() || json == "{}" {
                    String::new()
                } else {
                    json
                }
            },
            grpc_schema_path: grpc.schema_path.clone(),
            grpc_selected_service: grpc.selected_service.clone(),
            grpc_selected_method: grpc.selected_method.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
