use std::time::Duration;

use iced::Task;
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::model::{Auth, Request};
use nyawit_core::run::{Runner, SendOptions};
use nyawit_core::script::prepare_scoped;
use nyawit_core::store::{Change, WorkspaceStore};
use nyawit_core::template::unresolved_tokens;

use crate::{
    domain::collection::SavedRequest,
    jobs::JobKind,
    message::{AppMsg, FormatTarget, Message},
    services::format,
    services::http::HttpResult,
    state::tabs::RequestTabState,
};

use super::AppState;
use super::scripting::{self, Engine};

pub(crate) fn format_body(
    tab: &mut RequestTabState,
    text: String,
    target: FormatTarget,
) -> Task<Message> {
    let use_tabs = tab.body_indent_tabs;
    let tab_id = tab.id.clone();
    let (generation, cancel) = tab.jobs.start(JobKind::Format);
    Task::perform(
        async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => AppMsg::Noop,
                out = tokio::task::spawn_blocking(move || format::pretty_json(&text, use_tabs).filter(|pretty| *pretty != text)) => {
                    match out {
                        Ok(Some(text)) => AppMsg::Formatted { generation, tab_id, target, text },
                        _ => AppMsg::Noop,
                    }
                }
            }
        },
        Message::App,
    )
}

/// Ends the active tab's send before anything went out, with `error` as its
/// outcome. A send still out from before is dropped: its late response
/// would otherwise land over this one.
fn fail_before_sending(state: &mut AppState, error: String) {
    let tab = state.tabs.active_tab_mut();
    tab.jobs.cancel(JobKind::Request);
    tab.is_loading = false;
    tab.response = Some(crate::domain::response::HttpResponse {
        error: Some(error),
        ..Default::default()
    });
}

/// A status-line warning for the `{{variables}}` in what `model` sends
/// that `env` does not define — the same texts resolution expands
/// (enabled rows only, the active auth scheme, the body as sent), so the
/// warning names what would really go out literally. Dynamic tokens are
/// defined by definition. The send still goes out; this only says so.
fn unresolved_variables_warning(model: &Request, env: Option<&AppEnvironment>) -> Option<String> {
    let mut texts: Vec<&str> = vec![model.url.as_str(), model.body.text.as_str()];
    texts.push(model.body.graphql_variables.as_str());
    texts.extend(
        model
            .params
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| [p.key.as_str(), p.value.as_str()]),
    );
    texts.extend(
        model
            .headers
            .iter()
            .filter(|h| h.enabled)
            .flat_map(|h| [h.key.as_str(), h.value.as_str()]),
    );
    texts.extend(
        model
            .body
            .form
            .iter()
            .filter(|f| f.enabled)
            .flat_map(|f| [f.key.as_str(), f.value.as_str()]),
    );
    let auth_texts: Vec<&str> = match model.auth.effective() {
        Auth::None => Vec::new(),
        Auth::Basic { user, pass } => vec![user, pass],
        Auth::Bearer { token } => vec![token],
        Auth::ApiKey { name, value, .. } => vec![name, value],
        Auth::Cookie { cookies } => vec![cookies],
        Auth::Jwt { secret, subject } => vec![secret, subject],
        Auth::OAuth2 {
            access_token,
            token_url,
            client_id,
            client_secret,
            scopes,
            username,
            password,
            ..
        } => vec![
            access_token,
            token_url,
            client_id,
            client_secret,
            scopes,
            username,
            password,
        ],
        Auth::Digest { user, pass } => vec![user, pass],
        Auth::Ntlm { user, pass, domain } => vec![user, pass, domain],
        Auth::AwsV4 {
            access_key_id,
            secret_access_key,
            session_token,
            service,
            region,
            profile_name,
        } => vec![
            access_key_id,
            secret_access_key,
            session_token,
            service,
            region,
            profile_name,
        ],
        Auth::OAuth1 {
            consumer_key,
            consumer_secret,
            access_token,
            access_token_secret,
            callback_url,
            verifier,
            signature_method,
            private_key,
            timestamp,
            nonce,
            version,
            realm,
            placement,
            ..
        } => vec![
            consumer_key,
            consumer_secret,
            access_token,
            access_token_secret,
            callback_url,
            verifier,
            signature_method,
            private_key,
            timestamp,
            nonce,
            version,
            realm,
            placement,
        ],
    };
    texts.extend(auth_texts);
    let unresolved = unresolved_tokens(&texts, env);
    if unresolved.is_empty() {
        return None;
    }
    let names: Vec<String> = unresolved
        .iter()
        .map(|name| format!("{{{{{name}}}}}"))
        .collect();
    Some(format!(
        "Unresolved variables ({}); sending anyway",
        names.join(", ")
    ))
}

/// An `OAuth2` refresh outcome computed for a send that has not gone out
/// yet, handed back to the UI thread through
/// [`store_pending_oauth_refresh`] / [`take_pending_oauth_refresh`] so this
/// send can store the fresh tokens on the tab before the pre-request
/// scripts run — the same handshake PAC uses (see `services::pac`), with
/// the slot kept here because the refresh belongs to the send, and no new
/// message variant needed: the re-issued `RequestMsg::Send` is the signal.
struct PendingOAuthRefresh {
    tab_id: String,
    /// `JobManager` generation of the refresh that produced this, so an
    /// abort issued while it ran drops the re-issued send instead of
    /// firing it.
    generation: u64,
    outcome: Result<nyawit_http::oauth::TokenResponse, nyawit_http::oauth::OAuthError>,
}

/// Where the in-flight refresh outcome waits; a single slot is enough
/// because only the active tab's send refreshes, and storing overwrites.
static PENDING_OAUTH_REFRESH: std::sync::Mutex<Option<PendingOAuthRefresh>> =
    std::sync::Mutex::new(None);

fn store_pending_oauth_refresh(pending: PendingOAuthRefresh) {
    let mut slot = PENDING_OAUTH_REFRESH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some(pending);
}

/// Takes the pending outcome for `tab_id`, leaving another tab's in place.
fn take_pending_oauth_refresh(tab_id: &str) -> Option<PendingOAuthRefresh> {
    let mut slot = PENDING_OAUTH_REFRESH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    slot.as_ref()
        .is_some_and(|pending| pending.tab_id == tab_id)
        .then(|| slot.take())
        .flatten()
}

fn now_epoch_seconds() -> u64 {
    nyawit_core::time::now_epoch_seconds()
}

/// Restores the refresh token + expiry from the local token store when
/// the tab has none (they never enter the project files, so a reopened
/// request starts without them). A typed access token is never
/// overwritten; an empty one is filled from the store.
fn restore_oauth_from_store(state: &mut AppState) {
    use crate::domain::request::AuthType;
    let (token_url, client_id) = {
        let tab = state.tabs.active_tab();
        if tab.auth_type != AuthType::OAuth2 || !tab.oauth_refresh_token.is_empty() {
            return;
        }
        (
            tab.oauth_token_url.trim().to_owned(),
            tab.oauth_client_id.trim().to_owned(),
        )
    };
    if token_url.is_empty() || client_id.is_empty() {
        return;
    }
    let root = crate::app::update::request::oauth_state_root(state);
    if let Ok(Some(set)) = nyawit_store::oauth_tokens::get(&root, &token_url, &client_id) {
        let tab = state.tabs.active_tab_mut();
        if tab.oauth_access_token.trim().is_empty() {
            tab.oauth_access_token = set.access_token;
            tab.oauth_expires_at = set.expires_at;
        }
        if let Some(refresh_token) = set.refresh_token {
            tab.oauth_refresh_token = refresh_token;
        }
    }
}

/// The refresh call's arguments when `tab`'s `OAuth2` access token is due
/// for one: the tab's auth is `OAuth2`, its access token is empty or its
/// known expiry has passed, and a refresh token, token URL and client id
/// are all present. The client secret is sent only when one is set, as in
/// the browser flow. Anything else is not due and goes out as typed.
fn oauth_refresh_params(tab: &RequestTabState) -> Option<(String, String, String, Option<String>)> {
    use crate::domain::request::AuthType;

    if tab.auth_type != AuthType::OAuth2 {
        return None;
    }
    let token_url = tab.oauth_token_url.trim().to_owned();
    let refresh_token = tab.oauth_refresh_token.trim().to_owned();
    let client_id = tab.oauth_client_id.trim().to_owned();
    if token_url.is_empty() || refresh_token.is_empty() || client_id.is_empty() {
        return None;
    }
    if !nyawit_core::oauth::refresh_due(
        tab.oauth_access_token.trim().is_empty(),
        tab.oauth_expires_at,
        now_epoch_seconds(),
    ) {
        return None;
    }
    let client_secret =
        (!tab.oauth_client_secret.is_empty()).then(|| tab.oauth_client_secret.clone());
    Some((token_url, refresh_token, client_id, client_secret))
}

/// Stores a refresh `outcome` on `tab`, expiry counted from
/// `now_epoch_seconds`: the new access token, a rotated refresh token when
/// the provider sent one (an absent or empty one keeps the stored token),
/// and the new expiry — `None` when the provider stated no lifetime,
/// which also clears the replaced token's stale expiry. Marks the tab
/// modified. A failed refresh returns its classified error so the caller
/// can warn and still send with the old tokens — except `invalid_grant`,
/// where the dead refresh token is cleared so it is not retried forever.
fn apply_oauth_refresh(
    tab: &mut RequestTabState,
    outcome: Result<nyawit_http::oauth::TokenResponse, nyawit_http::oauth::OAuthError>,
    now_epoch_seconds: u64,
) -> Result<(), nyawit_http::oauth::OAuthError> {
    let token = match outcome {
        Ok(token) => token,
        Err(error) => {
            if error.refresh_token_dead() {
                tab.oauth_refresh_token.clear();
                tab.oauth_expires_at = None;
                tab.modified = true;
            }
            return Err(error);
        }
    };
    tab.oauth_access_token = token.access_token;
    if let Some(refresh_token) = token.refresh_token.filter(|value| !value.is_empty()) {
        tab.oauth_refresh_token = refresh_token;
    }
    tab.oauth_expires_at =
        nyawit_core::oauth::expires_at_epoch_seconds(token.expires_in, now_epoch_seconds);
    tab.modified = true;
    Ok(())
}

/// Sign `model` with the example auth extension when the user switched
/// it on in Extensions panel. This is the one surface the guest
/// signs: requests sent from a request tab. The runner, CLI, MCP and
/// the other protocols never pass through here.
///
/// The switch is the grant of the permission set recorded when it
/// was switched on — if the manifest's set has changed since, the
/// extension reads off (see `ui::sidebar::extensions`) and this is
/// a no-op. The guest is the cached compiled module, running in the
/// `nyawit-extensions` sandbox over the *redacted* resolved request:
/// credential headers (a custom API-key header included, by name),
/// token-like query/fragment parameters, URL userinfo, and every
/// secret value of every layer (environment, collection/folder and
/// `process.env.*` secrets arrive already marked in `scoped_env`;
/// the resolved auth credentials are scrubbed by value too) reach
/// it only as `{{redacted}}`, in any encoding. The headers it
/// returns are merged into the model that is about to be sent, so
/// the signature really goes out on the wire.
///
/// Fail-closed: a guest that fails to load or sign returns `Err`
/// and the caller cancels the send. A request the user asked to
/// have signed never goes out unsigned because signing broke.
enum LoadedAuth {
    Disk(std::sync::Arc<nyawit_extensions::VersionedAuthExtension>),
    Embedded(std::sync::Arc<nyawit_extensions::AuthExtension>),
}

impl LoadedAuth {
    fn sign_request(
        &self,
        request: &nyawit_extensions::SignRequest,
        variables: &nyawit_extensions::Variables,
        secret_values: &[&str],
    ) -> nyawit_extensions::Result<nyawit_extensions::SignResponse> {
        match self {
            LoadedAuth::Disk(ext) => ext.sign_request(request, variables, secret_values),
            LoadedAuth::Embedded(ext) => ext.sign_request(request, variables, secret_values),
        }
    }
}

/// Secret values in `env` (secret-marked, disabled, or
/// credential-named variables): the values a guest must never
/// see, used only to scrub what it is handed.
pub(crate) fn env_secret_values(env: Option<&AppEnvironment>) -> Vec<String> {
    let mut secrets = Vec::new();
    if let Some(env) = env {
        for (name, value) in &env.variables {
            if !value.is_empty()
                && (env.var_secret(name)
                    || !env.var_enabled(name)
                    || nyawit_core::secrets::is_credential_name(name))
            {
                secrets.push(value.clone());
            }
        }
    }
    secrets
}

/// The variables a guest may read from `env`: secret, disabled
/// and credential-named variables are marked secret (name only),
/// and a non-secret variable whose value contains a secret value
/// is tainted and marked secret too, so it cannot smuggle the
/// secret out under an innocent name.
pub(crate) fn guest_variables(env: Option<&AppEnvironment>) -> nyawit_extensions::Variables {
    let secrets = env_secret_values(env);
    let mut variables = nyawit_extensions::Variables::new();
    if let Some(env) = env {
        for (name, value) in &env.variables {
            let secret = env.var_secret(name)
                || !env.var_enabled(name)
                || nyawit_core::secrets::is_credential_name(name)
                || secrets.iter().any(|secret| {
                    !secret.is_empty()
                        && (value.contains(secret.as_str())
                            || ((value.contains('%') || value.contains('+'))
                                && nyawit_extensions::scrub_secret(value, secret) != *value))
                });
            if secret {
                variables.mark_secret(name.clone());
            } else {
                variables.insert(name.clone(), value.clone());
            }
        }
    }
    variables
}

/// Resolved auth credentials as secret values to scrub, plus
/// custom credential names (the API-key header/parameter) to
/// redact whatever they are called. Shared by every guest
/// surface — auth, transform, codegen, protocol — so a literal
/// bearer token or API key in the request's auth config reaches
/// no guest in plain text.
pub(crate) fn auth_secret_values<S: AsRef<str>>(auth: &Auth<S>) -> (Vec<String>, Vec<String>) {
    let mut secrets: Vec<String> = Vec::new();
    let mut credential_names: Vec<String> = Vec::new();
    let mut push = |value: &S| {
        if !value.as_ref().is_empty() {
            secrets.push(value.as_ref().to_owned());
        }
    };
    match auth {
        Auth::None => {}
        Auth::Basic { user, pass } => {
            push(user);
            push(pass);
        }
        Auth::Bearer { token } => push(token),
        Auth::ApiKey { name, value, .. } => {
            if !name.as_ref().is_empty() {
                credential_names.push(name.as_ref().to_owned());
            }
            push(value);
        }
        Auth::Cookie { cookies } => push(cookies),
        Auth::Jwt { secret, .. } => push(secret),
        Auth::OAuth2 {
            access_token,
            client_secret,
            username,
            password,
            ..
        } => {
            push(access_token);
            push(client_secret);
            push(username);
            push(password);
        }
        Auth::Digest { user, pass } => {
            push(user);
            push(pass);
        }
        Auth::Ntlm { user, pass, .. } => {
            push(user);
            push(pass);
        }
        Auth::AwsV4 {
            access_key_id,
            secret_access_key,
            session_token,
            ..
        } => {
            push(access_key_id);
            push(secret_access_key);
            push(session_token);
        }
        Auth::OAuth1 {
            consumer_key,
            consumer_secret,
            access_token,
            access_token_secret,
            verifier,
            private_key,
            ..
        } => {
            push(consumer_key);
            push(consumer_secret);
            push(access_token);
            push(access_token_secret);
            push(verifier);
            push(private_key);
        }
    }
    (secrets, credential_names)
}

/// Whether `model` carries a `{{$ext.` dynamic-variable token
/// anywhere a send would expand it.
pub(crate) fn model_has_dynamic_token(model: &Request) -> bool {
    model.url.contains("{{$ext.")
        || model.headers.iter().any(|h| h.value.contains("{{$ext."))
        || model.params.iter().any(|p| p.value.contains("{{$ext."))
        || model.body.text.contains("{{$ext.")
        || model.body.graphql_variables.contains("{{$ext.")
}

/// Expand `{{$ext.<name>}}` and `{{$ext.<name>:arg1,arg2}}` tokens using the
/// active `dynamic-variable` WASM extensions. Fail-closed: a token
/// no active extension resolves — none installed/enabled, a guest
/// that fails to load, or every guest erroring — is an error, and
/// the literal token never goes out on the wire.
pub(crate) fn resolve_dynamic_var_extensions(
    extensions_dir: &std::path::Path,
    active: &[(String, Vec<nyawit_extensions::Permission>)],
    model: &mut Request,
    scoped_env: Option<&AppEnvironment>,
    ext_settings: Option<&std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
) -> Result<(), String> {
    if !model_has_dynamic_token(model) {
        return Ok(());
    }
    if active.is_empty() {
        return Err(
            "Request uses a {{$ext.…}} dynamic variable but no dynamic-variable extension is active; nothing was sent"
                .to_owned(),
        );
    }
    let variables = guest_variables(scoped_env);
    let mut loaded: Vec<(
        String,
        std::sync::Arc<nyawit_extensions::ComponentDynamicVarExtension>,
    )> = Vec::new();
    for (id, granted) in active {
        let ext = nyawit_extensions::load_dynamic_var_from_dir(extensions_dir, id, granted)
            .map_err(|e| {
                nyawit_extensions::record_extension_failure(id, &e.to_string());
                format!("Dynamic-variable extension {id} failed to load ({e}); nothing was sent")
            })?;
        loaded.push((id.clone(), ext));
    }
    let expand = |input: &str| -> Result<String, String> {
        if !input.contains("{{$ext.") {
            return Ok(input.to_owned());
        }
        let mut out = String::with_capacity(input.len());
        let mut rest = input;
        while let Some(start) = rest.find("{{$ext.") {
            out.push_str(&rest[..start]);
            let after_prefix = &rest[start + "{{$ext.".len()..];
            let Some(end) = after_prefix.find("}}") else {
                return Err(
                    "Unclosed {{$ext.…}} dynamic variable token; nothing was sent".to_owned(),
                );
            };
            let expr = &after_prefix[..end];
            let (name, args): (&str, Vec<String>) = match expr.split_once(':') {
                Some((n, raw_args)) => (
                    n.trim(),
                    raw_args
                        .split(',')
                        .map(|a| a.trim().to_owned())
                        .filter(|a| !a.is_empty())
                        .collect(),
                ),
                None => (expr.trim(), Vec::new()),
            };
            let mut resolved = None;
            let mut last_error = String::new();
            for (id, ext) in &loaded {
                let mut vars = variables.clone();
                inject_extension_settings(&mut vars, ext_settings.and_then(|m| m.get(id)));
                match ext.resolve_variable(name, &args, &vars) {
                    Ok(val) => {
                        nyawit_extensions::record_extension_success(id);
                        resolved = Some(val);
                        break;
                    }
                    Err(e) => {
                        nyawit_extensions::record_extension_failure(id, &e.to_string());
                        last_error = format!("{id}: {e}");
                    }
                }
            }
            let val = resolved.ok_or_else(|| {
                format!(
                    "No active dynamic-variable extension resolved {{{{$ext.{expr}}}}} ({last_error}); nothing was sent"
                )
            })?;
            out.push_str(&val);
            rest = &after_prefix[end + 2..];
        }
        out.push_str(rest);
        Ok(out)
    };
    model.url = expand(&model.url)?;
    for header in &mut model.headers {
        header.value = expand(&header.value)?;
    }
    for param in &mut model.params {
        param.value = expand(&param.value)?;
    }
    model.body.text = expand(&model.body.text)?;
    model.body.graphql_variables = expand(&model.body.graphql_variables)?;
    Ok(())
}

/// Apply every active `transform` extension's `transform_request` hook to
/// `model` before `auth` signing (fail-closed, redacted input, validated output
/// headers). Zero overhead when `active` is empty.
pub(crate) fn apply_transform_request_extensions(
    extensions_dir: &std::path::Path,
    active: &[(String, Vec<nyawit_extensions::Permission>)],
    model: &mut Request,
    scoped_env: Option<&AppEnvironment>,
    ext_settings: Option<&std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
) -> Result<(), String> {
    if active.is_empty() {
        return Ok(());
    }
    for (id, granted) in active {
        let ext = nyawit_extensions::load_transform_from_dir(extensions_dir, id, granted)
            .map_err(|e| {
                nyawit_extensions::record_extension_failure(id, &e.to_string());
                format!("Transform extension {id} failed to load ({e}); nothing was sent")
            })?;
        let resolved = model.resolve(scoped_env);
        let (mut secret_values, credential_names) = auth_secret_values(&resolved.auth);
        secret_values.extend(env_secret_values(scoped_env));
        let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
        let headers: std::collections::BTreeMap<String, String> = resolved
            .headers
            .iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let req = nyawit_extensions::CodegenRequest {
            method: resolved.method.as_str().to_owned(),
            url: resolved.full_url(),
            headers: headers.clone(),
            body: match &resolved.body {
                nyawit_core::domain::resolved::ResolvedBody::Raw { text, .. } => Some(text.clone()),
                nyawit_core::domain::resolved::ResolvedBody::GraphQl { query, .. } => {
                    Some(query.clone())
                }
                _ => None,
            },
            credential_names,
        };
        let mut vars = guest_variables(scoped_env);
        inject_extension_settings(&mut vars, ext_settings.and_then(|m| m.get(id)));
        let out = ext.transform_request(&req, &vars, &secret_refs).map_err(|e| {
            nyawit_extensions::record_extension_failure(id, &e.to_string());
            format!("Transform extension {id} failed ({e}); nothing was sent")
        })?;
        nyawit_extensions::record_extension_success(id);
        merge_guest_headers(model, &headers, out.headers)?;
    }
    Ok(())
}

/// Inject non-secret extension `[[settings]]` values as `setting.<key>`
/// entries into the guest `Variables` map.
pub(crate) fn inject_extension_settings(
    variables: &mut nyawit_extensions::Variables,
    settings: Option<&std::collections::BTreeMap<String, String>>,
) {
    let Some(settings) = settings else {
        return;
    };
    for (key, value) in settings {
        if nyawit_core::secrets::is_credential_name(key) {
            continue;
        }
        variables.insert(format!("setting.{key}"), value.clone());
    }
}

/// Apply every active `transform` extension's `transform_response` and
/// `validate` hooks to a received HTTP response, returning the transformed
/// response paired with custom assertion results.
pub(crate) fn apply_transform_and_validate_response_with_settings(
    extensions_dir: &std::path::Path,
    active: &[(String, Vec<nyawit_extensions::Permission>)],
    mut response: nyawit_extensions::HttpResponse,
    scoped_env: Option<&AppEnvironment>,
    ext_settings: Option<&std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
) -> Result<(nyawit_extensions::HttpResponse, Vec<nyawit_extensions::AssertionResult>), String> {
    if active.is_empty() {
        return Ok((response, Vec::new()));
    }
    let base_variables = guest_variables(scoped_env);
    let secret_values = env_secret_values(scoped_env);
    let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
    let mut assertions = Vec::new();
    for (id, granted) in active {
        let mut variables = base_variables.clone();
        inject_extension_settings(&mut variables, ext_settings.and_then(|m| m.get(id)));
        let ext = match nyawit_extensions::load_transform_from_dir(extensions_dir, id, granted) {
            Ok(ext) => ext,
            Err(e) => {
                nyawit_extensions::record_extension_failure(id, &e.to_string());
                return Err(format!("Transform extension {id} failed to load: {e}"));
            }
        };
        response = match ext.transform_response(&response, &variables, &secret_refs) {
            Ok(r) => r,
            Err(e) => {
                nyawit_extensions::record_extension_failure(id, &e.to_string());
                return Err(format!(
                    "Transform extension {id} transform_response failed: {e}"
                ));
            }
        };
        let extra = match ext.validate(&response, &variables, &secret_refs) {
            Ok(extra) => extra,
            Err(e) => {
                nyawit_extensions::record_extension_failure(id, &e.to_string());
                return Err(format!("Transform extension {id} validate failed: {e}"));
            }
        };
        nyawit_extensions::record_extension_success(id);
        assertions.extend(extra);
    }
    Ok((response, assertions))
}

/// Dispatch a request with a non-HTTP scheme through active `protocol`
/// extensions. Returns `None` for standard schemes (`http`, `https`, `ws`,
/// `wss`, `grpc`, `grpcs`) or when no active extension handles the scheme.
pub(crate) fn try_send_custom_protocol(
    extensions_dir: &std::path::Path,
    active: &[(String, Vec<nyawit_extensions::Permission>)],
    request: &nyawit_extensions::ProtocolRequest,
    secret_values: &[&str],
    ext_settings: Option<&std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
) -> Option<Result<nyawit_extensions::HttpResponse, String>> {
    if matches!(
        request.scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss" | "grpc" | "grpcs"
    ) || active.is_empty()
    {
        return None;
    }
    let (id, granted) = active.first()?;
    let mut vars = nyawit_extensions::Variables::new();
    inject_extension_settings(&mut vars, ext_settings.and_then(|m| m.get(id)));
    let result = nyawit_extensions::load_protocol_from_dir(extensions_dir, id, granted)
        .and_then(|ext| ext.send_protocol(request, &vars, secret_values))
        .map_err(|e| format!("Protocol extension {id} failed: {e}"));
    Some(result)
}

/// Sign `model` with every active, enabled, healthy, granted `auth`-capable
/// extension installed on disk (both `0.1.x` core-WASM and `0.2.x` Component
/// Model via `load_versioned_auth_from_dir`). Fail-closed: if any extension
/// fails to load or sign, returns `Err` so the caller cancels the send.
pub(crate) fn apply_auth_extensions_to_request(
    extensions_dir: &std::path::Path,
    active: &[(String, Vec<nyawit_extensions::Permission>)],
    model: &mut Request,
    scoped_env: Option<&AppEnvironment>,
) -> Result<(), String> {
    apply_auth_extensions_with_settings(extensions_dir, active, model, scoped_env, None)
}

pub(crate) fn apply_auth_extensions_with_settings(
    extensions_dir: &std::path::Path,
    active: &[(String, Vec<nyawit_extensions::Permission>)],
    model: &mut Request,
    scoped_env: Option<&AppEnvironment>,
    ext_settings: Option<&std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>>,
) -> Result<(), String> {
    for (id, granted) in active {
        let extension =
            match nyawit_extensions::load_versioned_auth_from_dir(extensions_dir, id, granted) {
                Ok(ext) => ext,
                Err(error) => {
                    nyawit_extensions::record_extension_failure(id, &error.to_string());
                    return Err(format!(
                        "Auth extension {id} failed to load ({error}); nothing was sent"
                    ));
                }
            };
        let mut merged_env = scoped_env.cloned().unwrap_or_else(|| AppEnvironment {
            id: String::new(),
            name: String::new(),
            variables: std::collections::HashMap::new(),
            is_active: false,
            var_meta: std::collections::BTreeMap::new(),
            extends: None,
        });
        if let Some(settings) = ext_settings.and_then(|m| m.get(id)) {
            for (k, v) in settings {
                if !nyawit_core::secrets::is_credential_name(k) {
                    merged_env.variables.insert(format!("setting.{k}"), v.clone());
                }
            }
        }
        let env_ref = if scoped_env.is_some() || ext_settings.is_some_and(|m| m.contains_key(id)) {
            Some(&merged_env)
        } else {
            None
        };
        if let Err(err) = sign_model_with_loaded_auth(
            id,
            &LoadedAuth::Disk(extension),
            model,
            env_ref,
        ) {
            nyawit_extensions::record_extension_failure(id, &err);
            return Err(err);
        }
        nyawit_extensions::record_extension_success(id);
    }
    Ok(())
}

fn sign_model_with_loaded_auth(
    label: &str,
    extension: &LoadedAuth,
    model: &mut Request,
    scoped_env: Option<&AppEnvironment>,
) -> Result<(), String> {
    let (sign_request, resolved_headers, mut secret_values) = {
        let resolved = model.resolve(scoped_env);
        let headers: std::collections::BTreeMap<String, String> = resolved
            .headers
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let (secret_values, credential_names) = auth_secret_values(&resolved.auth);
        let sign_request = nyawit_extensions::SignRequest {
            method: resolved.method.as_str().to_owned(),
            url: resolved.full_url(),
            headers: headers.clone(),
            credential_names,
        };
        (sign_request, headers, secret_values)
    };
    let mut variables = nyawit_extensions::Variables::new();
    if let Some(env) = scoped_env {
        for (name, value) in &env.variables {
            if env.var_secret(name)
                || !env.var_enabled(name)
                || nyawit_core::secrets::is_credential_name(name)
            {
                variables.mark_secret(name.clone());
                if !value.is_empty() {
                    secret_values.push(value.clone());
                }
            }
        }
        for (name, value) in &env.variables {
            if variables.is_secret(name) {
                continue;
            }
            let tainted = secret_values.iter().any(|secret| {
                !secret.is_empty()
                    && (value.contains(secret.as_str())
                        || ((value.contains('%') || value.contains('+'))
                            && nyawit_extensions::scrub_secret(value, secret) != *value))
            });
            if tainted {
                variables.mark_secret(name.clone());
            } else {
                variables.insert(name.clone(), value.clone());
            }
        }
    }
    let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
    let response = extension
        .sign_request(&sign_request, &variables, &secret_refs)
        .map_err(|error| format!("Auth extension {label} failed ({error}); nothing was sent"))?;
    merge_guest_headers(model, &resolved_headers, response.headers)
}

fn apply_example_auth(
    extension_enabled: &std::collections::BTreeMap<String, bool>,
    extension_grants: &std::collections::BTreeMap<String, Vec<String>>,
    model: &mut Request,
    scoped_env: Option<&AppEnvironment>,
    disk_source: Option<(&std::path::Path, &str)>,
) -> Result<(), String> {
    use crate::ui::sidebar::extensions as ext_ui;
    if !ext_ui::example_auth_enabled(extension_enabled, extension_grants) {
        return Ok(());
    }
    let entry =
        ext_ui::builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("enabled implies listed");
    let granted = ext_ui::granted_permissions(extension_grants, entry).ok_or_else(|| {
        "Example Auth extension: the recorded grant no longer matches its \
         permissions; nothing was sent. Approve it again in Extensions panel."
            .to_owned()
    })?;
    let extension = match disk_source {
        Some((extensions_dir, id)) => {
            nyawit_extensions::load_versioned_auth_from_dir(extensions_dir, id, &granted)
                .map(LoadedAuth::Disk)
        }
        None => nyawit_extensions::example_auth_extension(&granted).map(LoadedAuth::Embedded),
    }
    .map_err(|error| {
        format!("Example Auth extension failed to load ({error}); nothing was sent")
    })?;
    sign_model_with_loaded_auth(nyawit_extensions::EXAMPLE_AUTH_ID, &extension, model, scoped_env)
}

/// Merge what the guest set into the model. Echoes of headers that
/// were already there (the sample guest preserves them) and any
/// value containing the `{{redacted}}` placeholder are skipped, so
/// an existing credential is never overwritten by its own
/// redaction and the placeholder never goes on the wire. (The
/// host already drops placeholder values; this is the second lock.)
///
/// Any other value holding a `{{variable}}` placeholder is
/// rejected outright, fail-closed: the model is resolved again on
/// the way out, so a guest returning `X-Leak: {{token}}` would
/// have the secret substituted into a header of its choosing —
/// a value it was never allowed to read, sent wherever it names.
/// An exact echo is exempt: that placeholder was already in the
/// user's own header before the guest ran.
fn merge_guest_headers(
    model: &mut Request,
    resolved_headers: &std::collections::BTreeMap<String, String>,
    headers: std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    for (name, value) in headers {
        if value.contains(nyawit_extensions::REDACTED)
            || resolved_headers.iter().any(|(existing_name, existing)| {
                existing_name.eq_ignore_ascii_case(&name) && existing == &value
            })
        {
            continue;
        }
        if nyawit_core::template::has_placeholder(&value) {
            return Err(format!(
                "Example Auth extension returned a {{{{variable}}}} placeholder in header \
                 {name:?}; nothing was sent"
            ));
        }
        let mut placed = false;
        model.headers.retain_mut(|row| {
            if row.key.eq_ignore_ascii_case(&name) {
                if placed {
                    return false;
                }
                placed = true;
                row.value.clone_from(&value);
                row.enabled = true;
            }
            true
        });
        if !placed {
            model.headers.push(nyawit_core::domain::request::KeyValue {
                id: format!("extension-{name}"),
                key: name,
                value,
                enabled: true,
            });
        }
    }
    Ok(())
}

/// Sends the active tab the way [`Runner::run`] does, split where the app
/// has to touch its state: the pre-request scripts run here, the send runs
/// as a task, and the test scripts run when its result arrives.
pub(crate) fn send_request(state: &mut AppState) -> Task<Message> {
    // Phase two of a PAC lookup (see the phase-one branch below): the fetch
    // finished on a background task and re-issued this send. Consume its
    // outcome now, on the UI thread, where the status line and the client
    // choice live. A stale generation means the send was aborted while PAC
    // was resolving, so this re-issued send drops instead of firing.
    let pac_pending = crate::services::pac::take_pending(&state.tabs.active_tab().id);
    if let Some(pending) = &pac_pending
        && !state
            .tabs
            .active_tab()
            .jobs
            .is_current(JobKind::Request, pending.generation)
    {
        return Task::none();
    }
    // OAuth2 auto-renew, phase two: a refresh ran on a background task
    // (phase one below) and re-issued this send. Store its outcome on the
    // tab now, before the pre-request scripts prepare the request, so the
    // scripts see — and shape — the request carrying the fresh token.
    // Because phase one returned before `prepare` below, the scripts run
    // exactly once for a refreshed send: in this pass, after the tokens
    // land. (The PAC re-issue further down still re-runs them, as it
    // always has; that is PAC's documented behaviour, not this one's.)
    // A stale generation means the send was aborted while the refresh
    // ran, so this re-issued send drops instead of firing. A refresh that
    // just landed — success or failure — is never attempted again within
    // the same send (`oauth_consumed`): a provider answering with an
    // empty token or `expires_in: 0` would otherwise loop forever.
    let oauth_pending = take_pending_oauth_refresh(&state.tabs.active_tab().id);
    if let Some(pending) = &oauth_pending
        && !state
            .tabs
            .active_tab()
            .jobs
            .is_current(JobKind::Request, pending.generation)
    {
        return Task::none();
    }
    let oauth_consumed = oauth_pending.is_some();
    if let Some(pending) = oauth_pending {
        let tab = state.tabs.active_tab_mut();
        match apply_oauth_refresh(tab, pending.outcome, now_epoch_seconds()) {
            Ok(()) => {
                super::update::request::persist_oauth_token(
                    &crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir),
                    tab,
                );
                state.status_message = Some(crate::i18n::tr("OAuth2 token refreshed.").to_owned());
            }
            Err(error) if error.refresh_token_dead() => {
                // The refresh token is dead (revoked/rotated away):
                // clear it instead of retrying on every send.
                tab.oauth_access_token.clear();
                tab.oauth_refresh_token.clear();
                tab.oauth_expires_at = None;
                tab.modified = true;
                super::update::request::forget_oauth_token(
                    &crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir),
                    tab,
                );
                state.status_message = Some(format!(
                    "OAuth2 token refresh failed ({error}); the stored token was cleared, sign in again"
                ));
            }
            Err(error) => {
                state.status_message = Some(if error.refresh_token_dead() {
                    format!(
                        "OAuth2 refresh token was rejected ({error}) and has been cleared —                          sign in again with Get token; sending anyway"
                    )
                } else {
                    format!("OAuth2 token refresh failed ({error}); sending anyway")
                });
            }
        }
    }
    if !oauth_consumed {
        restore_oauth_from_store(state);
    }
    // OAuth2 auto-renew, phase one: the tab's access token is due and a
    // refresh is configured. Trade the refresh token on a task, park the
    // outcome, and re-issue this send — exactly PAC's shape (see the PAC
    // phase one below), except that it happens before `prepare`, so no
    // script runs for a send that is only refreshing. The refresh never
    // blocks the send: building the client failing here only warns, phase
    // two warns on a failed refresh, and either way the request goes out
    // with whatever token the tab holds. Cancellable like the send it
    // precedes: an abort lands as `Noop` and parks nothing.
    if !oauth_consumed
        && let Some((token_url, refresh_token, client_id, client_secret)) =
            oauth_refresh_params(state.tabs.active_tab())
    {
        match state.http() {
            Ok(client) => {
                let client = client.clone();
                let tab = state.tabs.active_tab_mut();
                tab.is_loading = true;
                tab.response = None;
                let (generation, cancel) = tab.jobs.start(JobKind::Request);
                let tab_id = tab.id.clone();
                state.status_message = Some(crate::i18n::tr("Refreshing OAuth2 token…").to_owned());
                return Task::perform(
                    async move {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => Message::App(AppMsg::Noop),
                            outcome = async {
                                nyawit_http::oauth::refresh_with_retry(
                                    &client,
                                    &token_url,
                                    &refresh_token,
                                    &client_id,
                                    client_secret.as_deref(),
                                    &nyawit_core::retry::RetryPolicy::default(),
                                )
                                .await
                                .0
                            } => {
                                store_pending_oauth_refresh(PendingOAuthRefresh {
                                    tab_id,
                                    generation,
                                    outcome,
                                });
                                Message::Request(crate::message::RequestMsg::Send)
                            }
                        }
                    },
                    |message| message,
                );
            }
            Err(error) => {
                state.status_message = Some(format!(
                    "OAuth2 token refresh failed (couldn't set up the HTTP client: {error}); sending anyway"
                ));
            }
        }
    }
    let global_script = state.global_pre_request_editor.text();
    let mut model = state.tabs.active_tab().to_request();
    // `to_request` leaves the collection id empty (tabs carry theirs in
    // `saved_as`); the scoped layers below key off the tab's collection.
    let tab_collection_id = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(id, _)| id.clone());
    let tab_group_id = state.tab_group_id(state.tabs.active_tab());
    let mut defaults = state.defaults_for(tab_collection_id.as_deref(), tab_group_id.as_deref());
    defaults.apply_to_model(&mut model);
    let scopes = scripting::scopes_for(state, tab_collection_id.as_deref());
    let env = state.environments.iter_mut().find(|e| e.is_active);
    let env_id = env.as_ref().map(|e| e.id.clone());
    let scripts = prepare_scoped(Engine::shared(), &global_script, &mut model, env, &scopes);
    scripting::save_env_changes(state, env_id.as_deref(), &scripts);
    scripting::apply_collection_var_changes(state, tab_collection_id.as_deref(), &scripts);
    let tab = state.tabs.active_tab_mut();
    tab.set_script_logs(scripts.logs);
    tab.script_error.clone_from(&scripts.error);
    tab.test_results.clear();
    tab.assertion_results.clear();
    if let Some(error) = scripts.error {
        fail_before_sending(state, error);
        return Task::none();
    }
    if scripts.flow.skip {
        // `skipRequest` outside a runner: nothing is sent, and the tab
        // says why instead of showing a response that never happened.
        fail_before_sending(
            state,
            "Skipped by the pre-request script (skipRequest) — nothing was sent.".to_owned(),
        );
        return Task::none();
    }
    // Resolution layers, lowest first: this workspace's global scope,
    // this request's collection variables, its collection folder
    // environments, then the active environment as the pre-request
    // scripts left it. The scripts themselves ran against the active
    // environment alone above, so what they wrote is still saved there;
    // the merged view is only what gets resolved and sent.
    let scoped_env = state.scoped_env_for_group(
        tab_collection_id
            .as_deref()
            .or(Some(model.collection_id.as_str())),
        tab_group_id.as_deref(),
    );
    if let Some(warning) = unresolved_variables_warning(&model, scoped_env.as_ref()) {
        state.status_message = Some(warning);
    }
    for value in [
        &mut defaults.proxy_url,
        &mut defaults.client_cert_path,
        &mut defaults.client_key_path,
        &mut defaults.ca_cert_path,
    ] {
        *value = nyawit_core::template::substitute(value, scoped_env.as_ref());
    }
    let client = match collection_client(state, &defaults) {
        Ok(client) => client,
        Err(e) => {
            fail_before_sending(state, format!("Couldn't set up the HTTP client: {e}"));
            return Task::none();
        }
    };

    // PAC, phase one: with a PAC URL configured and no outcome yet, fetch
    // and evaluate it on a task, park the outcome (see `services::pac`), and
    // re-issue this send; the entry above then consumes it and falls
    // through to the real send below. The pre-request scripts therefore run
    // twice for a PAC send — their log replaces the first run's and their
    // environment writes are the same values again, so nothing observable
    // doubles. The fetch is cancellable like the send it precedes: an abort
    // lands as `Noop` and parks nothing.
    let pac_outcome = pac_pending.map(|pending| pending.outcome);
    let effective_pac = match defaults.proxy_mode.as_str() {
        "pac" if !defaults.proxy_url.is_empty() => Some(defaults.proxy_url.clone()),
        "direct" | "proxy" => None,
        _ => state.pac_url.clone(),
    };
    if pac_outcome.is_none()
        && let Some(pac_url) = effective_pac
    {
        let resolved_url = model.resolve(scoped_env.as_ref()).full_url();
        let tab = state.tabs.active_tab_mut();
        tab.is_loading = true;
        tab.response = None;
        let (generation, cancel) = tab.jobs.start(JobKind::Request);
        let tab_id = tab.id.clone();
        let fetch_client = client.clone();
        return Task::perform(
            async move {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Message::App(AppMsg::Noop),
                    outcome = crate::services::pac::resolve_pac(&fetch_client, &pac_url, &resolved_url) => {
                        crate::services::pac::store_pending(crate::services::pac::PendingPac { tab_id, generation, outcome });
                        Message::Request(crate::message::RequestMsg::Send)
                    }
                }
            },
            |message| message,
        );
    }
    // Phase two's verdict: a PAC failure never blocks the send — it warns
    // here and the request goes out directly, exactly as if PAC had said
    // DIRECT. DIRECT means direct: a client that bypasses the
    // environment proxies too, not the normal client. A PROXY verdict
    // gets a client built for this send alone (same TLS options, PAC
    // proxy instead of the environment ones).
    if let Some(Err(error)) = &pac_outcome {
        state.status_message = Some(format!("PAC check failed ({error}); sending directly"));
    }
    let pac_direct = matches!(
        &pac_outcome,
        Some(Ok(crate::services::pac::PacDecision::Direct) | Err(_))
    );
    let (client, pac_proxy) = match &pac_outcome {
        Some(Ok(crate::services::pac::PacDecision::Proxy { host_port })) => {
            match crate::services::pac::build_pac_client(
                &state.tls_options,
                host_port,
                state.cookie_jar.clone(),
            ) {
                Ok((pac_client, proxy)) => (pac_client, Some(proxy)),
                Err(error) => {
                    state.status_message = Some(format!(
                        "Couldn't build the PAC proxy client ({error}); sending directly"
                    ));
                    match crate::services::pac::build_direct_client(
                        &state.tls_options,
                        state.cookie_jar.clone(),
                    ) {
                        Ok((direct_client, never)) => (direct_client, Some(never)),
                        Err(_) => (client, None),
                    }
                }
            }
        }
        _ if pac_direct => {
            match crate::services::pac::build_direct_client(
                &state.tls_options,
                state.cookie_jar.clone(),
            ) {
                Ok((direct_client, never)) => (direct_client, Some(never)),
                Err(error) => {
                    state.status_message = Some(format!(
                        "Couldn't build a direct client ({error}); sending normally"
                    ));
                    (client, None)
                }
            }
        }
        _ => (client, None),
    };

    // The example auth extension, when switched on, signs the model
    // that is about to go out (see `apply_example_auth`). Fail-closed:
    // a guest failure cancels the send instead of sending unsigned.
    // Sign the outgoing request with every active, healthy, granted
    // `auth`-capable extension (both 0.1.x core-WASM and 0.2.x Component
    // Model, honouring Safe Mode). When no installed `nyawit.example-auth`
    // record exists yet, keep the legacy embedded opt-in flow intact.
    let extensions_dir = state.data_dir.join("extensions");
    // Enabled but broken/quarantined hook extensions fail the
    // send closed: silently skipping one would send unsigned,
    // untransformed, or with a literal dynamic token.
    if model_has_dynamic_token(&model)
        && let Some((id, reason)) = state
            .broken_capability_extensions(nyawit_extensions::ExtensionKind::DynamicVariable)
            .into_iter()
            .next()
    {
        fail_before_sending(
            state,
            format!(
                "Dynamic-variable extension {id} is enabled but cannot run ({reason}); nothing was sent. Repair or disable it in Extensions."
            ),
        );
        return Task::none();
    }
    if let Some((id, reason)) = state
        .broken_capability_extensions(nyawit_extensions::ExtensionKind::Transform)
        .into_iter()
        .next()
    {
        fail_before_sending(
            state,
            format!(
                "Transform extension {id} is enabled but cannot run ({reason}); nothing was sent. Repair or disable it in Extensions."
            ),
        );
        return Task::none();
    }
    let active_dynvars = state.active_dynamic_var_extensions();
    if let Err(error) = resolve_dynamic_var_extensions(
        &extensions_dir,
        &active_dynvars,
        &mut model,
        scoped_env.as_ref(),
        Some(&state.extension_ui.settings_values),
    ) {
        fail_before_sending(state, error);
        return Task::none();
    }
    let active_transforms = state.active_transform_extensions();
    if let Err(error) = apply_transform_request_extensions(
        &extensions_dir,
        &active_transforms,
        &mut model,
        scoped_env.as_ref(),
        Some(&state.extension_ui.settings_values),
    ) {
        fail_before_sending(state, error);
        return Task::none();
    }
    let auth_record = state
        .extension_ui
        .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
        .cloned();
    {
        let healthy = auth_record.as_ref().is_none_or(|record| {
            nyawit_extensions::check_installed_payload(&extensions_dir, record).is_healthy()
        });
        crate::ui::sidebar::extensions::sync_example_auth_maps(
            &mut state.extension_enabled,
            &mut state.extension_grants,
            auth_record.as_ref(),
            state.extension_ui.installed.safe_mode(),
            healthy,
        );
    }
    let request_key = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(_, req_id)| req_id.clone())
        .unwrap_or_else(|| state.tabs.active_tab().id.clone());
    let auth_override = state.extension_ui.request_auth_override.get(&request_key);
    let active_auth: Vec<_> = match auth_override.map(String::as_str) {
        Some("none") => Vec::new(),
        Some(only_id) => state
            .active_auth_extensions()
            .into_iter()
            .filter(|(id, _)| id == only_id)
            .collect(),
        None => state.active_auth_extensions(),
    };
    let broken_auth: Vec<(String, String)> = match auth_override.map(String::as_str) {
        Some("none") => Vec::new(),
        Some(only_id) => state
            .broken_capability_extensions(nyawit_extensions::ExtensionKind::Auth)
            .into_iter()
            .filter(|(id, _)| id == only_id)
            .collect(),
        None => state.broken_capability_extensions(nyawit_extensions::ExtensionKind::Auth),
    };
    if let Some((id, reason)) = broken_auth.into_iter().next() {
        fail_before_sending(
            state,
            format!(
                "Auth extension {id} is enabled but cannot run ({reason}); nothing was sent unsigned. Repair or disable it in Extensions."
            ),
        );
        return Task::none();
    }
    if let Some(only_id) = auth_override.map(String::as_str)
        && only_id != "none"
        && active_auth.is_empty()
    {
        fail_before_sending(
            state,
            format!(
                "Auth extension {only_id} was chosen for this request but is not active; nothing was sent unsigned."
            ),
        );
        return Task::none();
    }
    let sign_result = if !active_auth.is_empty() {
        apply_auth_extensions_with_settings(
            &extensions_dir,
            &active_auth,
            &mut model,
            scoped_env.as_ref(),
            Some(&state.extension_ui.settings_values),
        )
    } else if auth_override.is_none() && auth_record.is_none() {
        apply_example_auth(
            &state.extension_enabled,
            &state.extension_grants,
            &mut model,
            scoped_env.as_ref(),
            None,
        )
    } else {
        Ok(())
    };
    if let Err(error) = sign_result {
        fail_before_sending(state, error);
        return Task::none();
    }

    let tab = state.tabs.active_tab_mut();
    tab.is_loading = true;
    tab.response = None;
    tab.transfer = None;
    let transfer_cancel = nyawit_core::run::TransferCancel::default();
    tab.transfer_cancel = Some(transfer_cancel.clone());
    let (generation, cancel) = tab.jobs.start(JobKind::Request);
    let tab_id = tab.id.clone();

    // Custom protocol extension dispatch (for non-HTTP/WS/gRPC schemes).
    let active_protocols = state.active_protocol_extensions();
    if let Some((scheme, _)) = model.url.trim().split_once("://")
        && !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "ws" | "wss" | "grpc" | "grpcs"
        )
        && active_protocols.is_empty()
    {
        let broken = state
            .broken_capability_extensions(nyawit_extensions::ExtensionKind::Protocol)
            .into_iter()
            .next()
            .map(|(id, reason)| format!(" Protocol extension {id} is enabled but cannot run ({reason})."))
            .unwrap_or_default();
        fail_before_sending(
            state,
            format!(
                "No active protocol extension handles scheme {scheme:?}; nothing was sent.{broken}"
            ),
        );
        return Task::none();
    }
    if !active_protocols.is_empty()
        && let Some((scheme, _)) = model.url.trim().split_once("://")
        && !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "ws" | "wss" | "grpc" | "grpcs"
        )
    {
        let resolved = model.resolve(scoped_env.as_ref());
        let (mut secrets, credential_names) = auth_secret_values(&resolved.auth);
        secrets.extend(env_secret_values(scoped_env.as_ref()));
        let proto_req = nyawit_extensions::ProtocolRequest {
            scheme: scheme.to_owned(),
            url: resolved.full_url(),
            headers: resolved
                .headers
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            body: match &resolved.body {
                nyawit_core::domain::resolved::ResolvedBody::Raw { text, .. } => {
                    Some(text.clone())
                }
                nyawit_core::domain::resolved::ResolvedBody::GraphQl { query, .. } => {
                    Some(query.clone())
                }
                _ => None,
            },
            credential_names,
        };
        let ext_dir = extensions_dir.clone();
        let proto_settings = state.extension_ui.settings_values.clone();
        return Task::perform(
            async move {
                let start = std::time::Instant::now();
                let outcome = tokio::task::spawn_blocking(move || {
                    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
                    try_send_custom_protocol(
                        &ext_dir,
                        &active_protocols,
                        &proto_req,
                        &secret_refs,
                        Some(&proto_settings),
                    )
                })
                .await
                .unwrap_or_else(|e| Some(Err(format!("protocol task failed: {e}"))));
                let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                let response = match outcome {
                    Some(Ok(resp)) => {
                        let size = resp.body.len();
                        crate::domain::response::HttpResponse {
                            status: resp.status,
                            status_text: "OK".to_owned(),
                            headers: resp.headers.into_iter().collect(),
                            body: resp.body,
                            body_size: size,
                            duration_ms: elapsed,
                            ..Default::default()
                        }
                    }
                    Some(Err(err)) => crate::domain::response::HttpResponse {
                        duration_ms: elapsed,
                        error: Some(err),
                        ..Default::default()
                    },
                    None => crate::domain::response::HttpResponse {
                        duration_ms: elapsed,
                        error: Some("No active protocol extension handled this scheme".to_owned()),
                        ..Default::default()
                    },
                };
                HttpResult {
                    tab_id,
                    env_id,
                    request: model,
                    response,
                }
            },
            move |result| {
                Message::App(AppMsg::HttpResponse {
                    generation,
                    result: Box::new(result),
                })
            },
        );
    }
    // A per-request timeout the user typed wins over the app-wide default;
    // zero never reaches here (the field treats it as unset).
    let timeout = model
        .timeout_ms
        .filter(|ms| *ms > 0)
        .map_or_else(|| state.request_timeout(), Duration::from_millis);
    let state_transport = state.transport(client);
    // Large responses stream to Downloads/Nyawit API (only a preview
    // stays in memory); progress reports ride the same task stream as
    // the final response.
    let spool_dir = dirs::download_dir().map(|dir| dir.join("Nyawit API"));
    Task::stream(iced::stream::channel(
        64,
        move |output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let sender = std::sync::Arc::new(std::sync::Mutex::new(output));
            let progress_sender = sender.clone();
            let progress_tab = tab_id.clone();
            let options = SendOptions {
                timeout,
                spool_dir,
                cancel: transfer_cancel,
                on_progress: Some(std::sync::Arc::new(move |progress| {
                    if let Ok(mut sender) = progress_sender.lock() {
                        let _ = sender.try_send(Message::App(AppMsg::TransferProgress {
                            generation,
                            tab_id: progress_tab.clone(),
                            progress,
                        }));
                    }
                })),
                ..send_options(timeout)
            };
            let mut transport = state_transport;
            if let Some(proxy) = pac_proxy {
                transport = transport.with_base_proxy(proxy);
            }
            let runner = Runner::new(transport, options);
            let outcome = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                execution = runner.execute(model.resolve(scoped_env.as_ref())) => {
                    Some(HttpResult { tab_id, env_id, request: model, response: execution.into() })
                }
            };
            let message = match outcome {
                Some(result) => Message::App(AppMsg::HttpResponse {
                    generation,
                    result: Box::new(result),
                }),
                None => Message::App(AppMsg::Noop),
            };
            // The finish message must land even if progress filled the
            // channel.
            loop {
                let sent = sender
                    .lock()
                    .is_ok_and(|mut sender| sender.try_send(message.clone()).is_ok());
                if sent {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        },
    ))
}

/// The HTTP client for one send: collection/folder proxy + certificate
/// settings override the app-wide ones for this send alone. `direct`
/// bypasses environment proxies; `proxy` uses the typed proxy URL
/// (variables resolved by the caller through the model is not possible
/// here, so the URL is used as typed, `{{variables}}` included in the
/// Settings hint). No override: the cached app client.
fn collection_client(
    state: &AppState,
    defaults: &nyawit_core::domain::collection::CollectionDefaults,
) -> Result<reqwest::Client, String> {
    let mut tls = state.tls_options.clone();
    let mut overridden = false;
    if !defaults.ca_cert_path.is_empty() {
        tls.ca_cert_path = Some(std::path::PathBuf::from(&defaults.ca_cert_path));
        overridden = true;
    }
    if !defaults.client_cert_path.is_empty() {
        tls.client_cert_path = Some(std::path::PathBuf::from(&defaults.client_cert_path));
        overridden = true;
    }
    if !defaults.client_key_path.is_empty() {
        tls.client_key_path = Some(std::path::PathBuf::from(&defaults.client_key_path));
        overridden = true;
    }
    match defaults.proxy_mode.as_str() {
        "direct" => {
            let proxy = reqwest::Proxy::custom(|_| None::<reqwest::Url>);
            nyawit_http::build_client_with_proxy(&tls, proxy)
        }
        "proxy" if !defaults.proxy_url.is_empty() => {
            // Never echo the proxy URL or reqwest's error: both can
            // carry the proxy password.
            let mut proxy = reqwest::Proxy::all(&defaults.proxy_url)
                .map_err(|_| "invalid collection proxy URL".to_owned())?;
            if !defaults.proxy_no_proxy.is_empty() {
                proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&defaults.proxy_no_proxy));
            }
            nyawit_http::build_client_with_proxy(&tls, proxy)
        }
        _ if overridden => nyawit_http::build_client_with(&tls),
        _ => state.http().cloned(),
    }
}

fn send_options(timeout: Duration) -> SendOptions {
    SendOptions {
        timeout,
        ..SendOptions::default()
    }
}

/// Where a saved request lives.
pub(crate) struct Placement {
    pub collection_id: String,
    pub group_id: Option<String>,
    pub sort_order: i64,
}

impl Placement {
    /// After the last request directly in `group_id`, or in the collection's
    /// root without one.
    pub(crate) fn last_in(
        state: &AppState,
        collection_id: String,
        group_id: Option<String>,
    ) -> Self {
        let parent = group_id.as_deref().unwrap_or(&collection_id);
        let sort_order = state.requests.get(&collection_id).map_or(0, |reqs| {
            crate::app::tree::next_request_order(reqs, parent, group_id.is_none())
        });
        Self {
            collection_id,
            group_id,
            sort_order,
        }
    }
}

/// The request tab `tab_id` is saved as and where it lives, while that
/// place still exists. A request missing from a live collection goes back
/// to its root.
pub(crate) fn current_placement(state: &mut AppState, tab_id: &str) -> Option<(String, Placement)> {
    let (collection_id, request_id) = state
        .tabs
        .tabs
        .iter()
        .find(|t| t.id == tab_id)?
        .saved_as
        .clone()?;
    if !state.collections.iter().any(|c| c.id == collection_id) {
        return None;
    }
    // A tab restored into a folder nobody opened still saves back to
    // its own file, not to the collection root.
    crate::app::lazy::ensure_request(state, &collection_id, &request_id);
    let existing = state
        .requests
        .get(&collection_id)
        .and_then(|reqs| reqs.iter().find(|r| r.id == request_id));
    let placement = match existing {
        Some(r)
            if r.group_id
                .as_ref()
                .is_some_and(|g| !state.groups.iter().any(|x| &x.id == g)) =>
        {
            return None;
        }
        Some(r) => Placement {
            collection_id,
            group_id: r.group_id.clone(),
            sort_order: r.sort_order,
        },
        None => Placement::last_in(state, collection_id, None),
    };
    Some((request_id, placement))
}

/// Writes tab `tab_id` as request `request_id` at `placement`, binds the
/// tab to it and reveals it in the tree.
pub(crate) fn save_request(
    state: &mut AppState,
    tab_id: &str,
    request_id: String,
    placement: Placement,
) -> Task<Message> {
    let Some(tab) = state.tabs.get_mut(tab_id) else {
        return Task::none();
    };
    let mut model = tab.to_request();
    model.id = request_id.clone().into();
    model.collection_id = placement.collection_id.clone().into();
    model.group_id = placement.group_id.clone().map(Into::into);
    model.sort_order = placement.sort_order;
    let req = SavedRequest::from(model);
    // Snapshot what this save replaces: if the write fails, all of
    // it goes back. The bucket must not keep the unsaved edit —
    // `refresh_modified_flags` compares the tab against the bucket,
    // so a bucket holding the edit makes a failed save look clean
    // and quit would drop the edit without asking.
    let previous_saved_as = tab.saved_as.clone();
    let previous_last_edit = tab.last_edit.clone();
    let previous_request = state
        .requests
        .get(&placement.collection_id)
        .and_then(|bucket| bucket.iter().find(|r| r.id == request_id).cloned());
    let previous_stub = state.lazy.stub_requests.contains(&request_id);
    let previous_stub_path = state.lazy.stub_paths.get(&request_id).cloned();
    tab.saved_as = Some((placement.collection_id.clone(), request_id.clone()));
    tab.last_edit = None;
    let queued = req.clone();
    // The bucket first: a folder save writes the folder from state.
    let bucket = state
        .requests
        .entry(placement.collection_id.clone())
        .or_default();
    match bucket.iter_mut().find(|r| r.id == request_id) {
        Some(existing) => *existing = req,
        None => bucket.push(req),
    }
    state.lazy.stub_requests.remove(&request_id);
    state.lazy.stub_paths.remove(&request_id);
    // Bruno-style folder collection: Save writes the request's file in
    // its folder now, not at the next session save.
    if state
        .folder_collections
        .contains_key(&placement.collection_id)
    {
        let root = state.folder_collections[&placement.collection_id].clone();
        if crate::services::vcs::has_conflicts(&root) {
            rollback_failed_save(
                state,
                tab_id,
                &placement,
                &request_id,
                previous_saved_as,
                previous_last_edit,
                previous_request,
                previous_stub,
                previous_stub_path,
            );
            state.status_message = Some(
                "Couldn't save the request: the collection folder has merge conflicts".to_owned(),
            );
        } else {
            match super::boot::write_folder_collection(state, &placement.collection_id) {
                Ok(()) => {
                    state.save_failed_tabs.remove(tab_id);
                    if let Some(tab) = state.tabs.get_mut(tab_id) {
                        tab.modified = false;
                    }
                    state.status_message = Some(crate::i18n::tr("Saved!").to_owned());
                }
                Err(e) => {
                    rollback_failed_save(
                        state,
                        tab_id,
                        &placement,
                        &request_id,
                        previous_saved_as,
                        previous_last_edit,
                        previous_request,
                        previous_stub,
                        previous_stub_path,
                    );
                    state.status_message = Some(format!("Couldn't save the request: {e}"));
                }
            }
        }
        reveal(state, &placement);
        return Task::none();
    }
    // Saved once the write is queued; one that fails marks the tab unsaved
    // again (`AppMsg::RequestSaveFailed`).
    let queued_ok = match &state.store {
        Some(store) if store.writable() => {
            tab.modified = false;
            state.status_message = Some(crate::i18n::tr("Saved!").to_owned());
            let (tab_id, request) = (tab_id.to_owned(), Box::new(queued));
            store.write_with(
                move |store| store.apply(&[Change::PutRequest(request)]),
                move |error| Message::App(AppMsg::RequestSaveFailed { tab_id, error }),
            );
            true
        }
        Some(_) => {
            state.status_message =
                Some("Couldn't save the request: this window is read-only".to_owned());
            false
        }
        None => {
            state.status_message =
                Some("Couldn't save the request: the store isn't open".to_owned());
            false
        }
    };
    if queued_ok {
        state.save_failed_tabs.remove(tab_id);
    } else {
        rollback_failed_save(
            state,
            tab_id,
            &placement,
            &request_id,
            previous_saved_as,
            previous_last_edit,
            previous_request,
            previous_stub,
            previous_stub_path,
        );
    }
    reveal(state, &placement);
    Task::none()
}

/// Undoes a save whose write never landed: the bucket request, the
/// tab's link and the lazy-stub markers go back to what they were,
/// and the tab is dirty again, so close/quit asks instead of
/// silently dropping the edit.
#[allow(clippy::too_many_arguments)]
fn rollback_failed_save(
    state: &mut AppState,
    tab_id: &str,
    placement: &Placement,
    request_id: &str,
    previous_saved_as: Option<(String, String)>,
    previous_last_edit: Option<crate::state::tabs::EditKind>,
    previous_request: Option<SavedRequest>,
    previous_stub: bool,
    previous_stub_path: Option<String>,
) {
    if let Some(bucket) = state.requests.get_mut(&placement.collection_id) {
        match previous_request {
            Some(previous) => {
                if let Some(existing) = bucket.iter_mut().find(|r| r.id == request_id) {
                    *existing = previous;
                } else {
                    bucket.push(previous);
                }
            }
            None => bucket.retain(|r| r.id != request_id),
        }
    }
    if previous_stub {
        state.lazy.stub_requests.insert(request_id.to_owned());
    }
    if let Some(path) = previous_stub_path {
        state.lazy.stub_paths.insert(request_id.to_owned(), path);
    }
    if let Some(tab) = state.tabs.get_mut(tab_id) {
        tab.saved_as = previous_saved_as;
        tab.last_edit = previous_last_edit;
        tab.modified = true;
    }
}

fn reveal(state: &mut AppState, placement: &Placement) {
    let Some(mut current) = placement.group_id.clone() else {
        state
            .sidebar
            .expanded
            .insert(placement.collection_id.clone());
        return;
    };
    for _ in 0..=state.groups.len() {
        state.sidebar.expanded.insert(current.clone());
        let Some(g) = state.groups.iter().find(|g| g.id == current) else {
            break;
        };
        if g.parent_is_collection {
            state.sidebar.expanded.insert(g.parent_id.clone());
            break;
        }
        current = g.parent_id.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::environment::AppEnvironment;
    use crate::domain::request::{BodyType, HttpMethod, KeyValue, RawBodyType};
    use crate::test_support::{TempDir, serve_once};
    use crate::ui::widgets::nyawit_editor::NyawitEditor;

    #[test]
    fn scripts_shape_the_request_that_is_sent_and_test_what_was_sent() {
        let dir = TempDir::new("send-with-scripts");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.environments = vec![AppEnvironment {
            id: "env".into(),
            name: "env".into(),
            variables: [("token".to_owned(), "old".to_owned())].into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }];
        let (url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        let tab = state.tabs.active_tab_mut();
        tab.url = url;
        tab.method = HttpMethod::Post;
        tab.body_type = BodyType::Raw(RawBodyType::Text);
        tab.reset_body_editor("typed");
        tab.headers = vec![KeyValue {
            id: "h".into(),
            key: "X-Token".into(),
            value: "{{token}}".into(),
            enabled: true,
        }];
        tab.pre_request_editor = NyawitEditor::new(
            "set_env(\"token\", \"new\")\nset_body(\"sent\")",
            "js",
            false,
        );
        tab.test_editor = NyawitEditor::new(
            "test(\"saw the sent body\", body() == \"sent\")",
            "js",
            false,
        );

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let tab = state.tabs.active_tab();
        assert_eq!(tab.response.as_ref().and_then(|r| r.error.clone()), None);
        let wire = server.join().unwrap();
        assert!(
            wire.to_ascii_lowercase().contains("x-token: new"),
            "set_env then {{{{token}}}}: {wire}"
        );
        assert!(
            wire.ends_with("\r\n\r\nsent"),
            "set_body is what goes out: {wire}"
        );
        assert_eq!(tab.script_error, None);
        let results: Vec<_> = tab
            .test_results
            .iter()
            .map(|t| (t.name.as_str(), t.passed))
            .collect();
        assert_eq!(
            results,
            [("saw the sent body", true)],
            "body() in a test is the body sent"
        );
    }

    #[test]
    fn a_failed_pre_request_script_shows_this_sends_logs_not_the_last_ones() {
        use nyawit_core::script::{ScriptLog, ScriptSource};
        let dir = TempDir::new("send-script-fails");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.global_pre_request_editor =
            iced::widget::text_editor::Content::with_text("print(\"this send\")");
        let tab = state.tabs.active_tab_mut();
        tab.url = "http://127.0.0.1:9".into();
        tab.pre_request_editor = NyawitEditor::new("set_env(", "js", false);
        tab.set_script_logs(vec![ScriptLog {
            source: ScriptSource::Test,
            text: "last send".into(),
        }]);
        tab.test_results = vec![crate::state::tabs::TestResult {
            name: "old".into(),
            passed: true,
            error: None,
        }];

        let _ = send_request(&mut state);

        let tab = state.tabs.active_tab();
        assert_eq!(
            tab.script_logs,
            [ScriptLog {
                source: ScriptSource::GlobalPreRequest,
                text: "this send".into()
            }]
        );
        assert_eq!(tab.console_editor.text(), "[global pre] this send");
        assert!(tab.test_results.is_empty());
        assert!(
            tab.script_error
                .as_deref()
                .is_some_and(|e| e.starts_with("Pre-request script error"))
        );
    }

    #[test]
    fn a_pac_direct_decision_fetches_the_script_then_sends_normally() {
        let dir = TempDir::new("pac-direct");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let script = "function FindProxyForURL(url, host) { return \"DIRECT\"; }";
        let pac_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}",
            script.len()
        );
        let (pac_url, pac_server) = serve_once(pac_response.into_bytes());
        let (target_url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        state.pac_url = Some(format!("{pac_url}/proxy.pac"));
        state.tabs.active_tab_mut().url = format!("{target_url}/thing");

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        assert!(
            pac_server.join().unwrap().starts_with("GET /proxy.pac"),
            "the PAC script was fetched first"
        );
        let wire = server.join().unwrap();
        assert!(
            wire.starts_with("GET /thing"),
            "DIRECT then sends origin-form: {wire}"
        );
        assert_eq!(
            state
                .tabs
                .active_tab()
                .response
                .as_ref()
                .and_then(|r| r.error.clone()),
            None
        );
    }

    #[test]
    fn a_failed_pac_fetch_warns_and_still_sends_directly() {
        let dir = TempDir::new("pac-fetch-fails");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let (target_url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        state.pac_url = Some("http://127.0.0.1:9/proxy.pac".into());
        state.tabs.active_tab_mut().url = format!("{target_url}/thing");

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let wire = server.join().unwrap();
        assert!(
            wire.starts_with("GET /thing"),
            "the send went out anyway: {wire}"
        );
        assert_eq!(
            state
                .tabs
                .active_tab()
                .response
                .as_ref()
                .and_then(|r| r.error.clone()),
            None
        );
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("PAC check failed")),
            "the status line says why PAC was skipped: {:?}",
            state.status_message
        );
    }

    /// A collection folder's own environment (`environments/*.yml` in
    /// the folder) applies to that collection's requests with no
    /// active environment chosen, and never leaks into another
    /// collection's resolution or picker list.
    #[test]
    fn a_send_resolves_its_collection_folder_environment_without_an_active_one() {
        use crate::domain::collection::Collection;

        let dir = TempDir::new("send-collection-env");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let (url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        let root = dir.path().join("servertest-folder");
        state.collections = vec![Collection {
            id: "servertest".into(),
            name: "Servertest".into(),
            created_at: 0,
            source: None,
            variables: Default::default(),
            variable_descriptions: Default::default(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }];
        state
            .folder_collections
            .insert("servertest".to_owned(), root.clone());
        state.environments = vec![
            AppEnvironment {
                id: "oc-env".into(),
                name: "Servertest".into(),
                variables: [("base_url".to_owned(), url)].into(),
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            },
            AppEnvironment {
                id: "oc-other".into(),
                name: "Other".into(),
                variables: [("base_url".to_owned(), "http://127.0.0.1:9".to_owned())].into(),
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            },
        ];
        state
            .folder_environments
            .insert("oc-env".to_owned(), root.clone());
        state
            .folder_environments
            .insert("oc-other".to_owned(), dir.path().join("other-folder"));

        let tab = state.tabs.active_tab_mut();
        tab.saved_as = Some(("servertest".to_owned(), "req-1".to_owned()));
        tab.url = "{{base_url}}/thing".into();

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let wire = server.join().unwrap();
        assert!(
            wire.starts_with("GET /thing"),
            "the collection folder env carried the URL: {wire}"
        );
        assert_eq!(
            state
                .tabs
                .active_tab()
                .response
                .as_ref()
                .and_then(|r| r.error.clone()),
            None
        );

        let other = state.scoped_env_for(Some("other-collection"));
        assert!(
            other.is_none_or(|e| !e.variables.contains_key("base_url")),
            "another collection does not inherit this folder's env"
        );
        let offered: Vec<&str> = state
            .scoped_environments(Some("servertest"))
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert!(offered.contains(&"oc-env"), "own env offered: {offered:?}");
        assert!(
            !offered.contains(&"oc-other"),
            "the other collection's env is not offered here: {offered:?}"
        );
        let offered_none: Vec<&str> = state
            .scoped_environments(None)
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert!(
            !offered_none.contains(&"oc-env") && !offered_none.contains(&"oc-other"),
            "a draft tab sees workspace envs only: {offered_none:?}"
        );
    }

    #[test]
    fn a_send_resolves_collection_and_global_variables_and_warns_on_the_rest() {
        use std::collections::BTreeMap;

        use crate::domain::collection::Collection;

        let dir = TempDir::new("send-scoped-vars");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let (url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        // The tab's request names no collection on the wire (`to_request`
        // leaves it empty until saved), so the collection it resolves
        // against is the one with that id here.
        state.collections = vec![Collection {
            id: String::new(),
            name: "c".into(),
            created_at: 0,
            source: None,
            variables: BTreeMap::from([("base_url".to_owned(), url)]),
            variable_descriptions: BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }];
        state.environments = vec![
            AppEnvironment {
                id: "global".into(),
                name: "Global".into(),
                variables: [("token".to_owned(), "from-global".to_owned())].into(),
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            },
            AppEnvironment {
                id: "env".into(),
                name: "env".into(),
                variables: std::collections::HashMap::new(),
                is_active: true,
                var_meta: Default::default(),
                extends: None,
            },
        ];
        let tab = state.tabs.active_tab_mut();
        tab.url = "{{base_url}}/thing".into();
        tab.headers = vec![
            KeyValue {
                id: "h1".into(),
                key: "X-Token".into(),
                value: "{{token}}".into(),
                enabled: true,
            },
            KeyValue {
                id: "h2".into(),
                key: "X-Missing".into(),
                value: "{{missing}}".into(),
                enabled: true,
            },
        ];

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let wire = server.join().unwrap();
        assert!(
            wire.starts_with("GET /thing"),
            "the collection variable carried the URL: {wire}"
        );
        assert!(
            wire.to_ascii_lowercase().contains("x-token: from-global"),
            "the global scope filled the token: {wire}"
        );
        assert!(
            wire.to_ascii_lowercase().contains("x-missing: {{missing}}"),
            "unresolved stays literal: {wire}"
        );
        assert_eq!(
            state
                .tabs
                .active_tab()
                .response
                .as_ref()
                .and_then(|r| r.error.clone()),
            None
        );
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("Unresolved variables ({{missing}}); sending anyway")),
            "one warning, still sent: {:?}",
            state.status_message
        );
    }

    #[test]
    fn a_refresh_is_due_only_for_oauth2_with_an_empty_or_expired_token_and_full_settings() {
        use crate::domain::request::AuthType;

        let due_tab = || {
            let mut tab = RequestTabState::new();
            tab.auth_type = AuthType::OAuth2;
            tab.oauth_token_url = "https://idp.example/token".into();
            tab.oauth_client_id = "cid".into();
            tab.oauth_refresh_token = "rtok".into();
            tab
        };

        // Empty access token: due, and the secret rides along when set.
        let mut tab = due_tab();
        assert_eq!(
            oauth_refresh_params(&tab),
            Some((
                "https://idp.example/token".into(),
                "rtok".into(),
                "cid".into(),
                None,
            ))
        );
        tab.oauth_client_secret = "csecret".into();
        assert_eq!(
            oauth_refresh_params(&tab).map(|params| params.3),
            Some(Some("csecret".to_owned()))
        );

        // Expired token: due; live token: not due; unknown expiry: not due.
        tab.oauth_access_token = "atok".into();
        tab.oauth_expires_at = Some(1);
        assert!(oauth_refresh_params(&tab).is_some(), "expiry in the past");
        tab.oauth_expires_at = Some(u64::MAX);
        assert!(oauth_refresh_params(&tab).is_none(), "expiry far ahead");
        tab.oauth_expires_at = None;
        assert!(oauth_refresh_params(&tab).is_none(), "no known expiry");

        // Every setting must be present, and the scheme must be OAuth2.
        tab.oauth_access_token.clear();
        tab.oauth_refresh_token.clear();
        assert!(oauth_refresh_params(&tab).is_none(), "no refresh token");
        let mut tab = due_tab();
        tab.oauth_token_url.clear();
        assert!(oauth_refresh_params(&tab).is_none(), "no token URL");
        let mut tab = due_tab();
        tab.oauth_client_id = "  ".into();
        assert!(oauth_refresh_params(&tab).is_none(), "blank client id");
        let mut tab = due_tab();
        tab.auth_type = AuthType::Bearer;
        assert!(oauth_refresh_params(&tab).is_none(), "not OAuth2");
    }

    #[test]
    fn a_refresh_outcome_lands_on_the_tab_and_a_failure_changes_nothing() {
        use nyawit_http::oauth::TokenResponse;

        let mut tab = RequestTabState::new();
        tab.oauth_access_token = "old".into();
        tab.oauth_refresh_token = "rtok".into();
        tab.oauth_expires_at = Some(1);
        let now = 1_700_000_000;

        // Rotated refresh token and a lifetime: everything is replaced.
        let outcome = Ok(TokenResponse {
            access_token: "new".into(),
            refresh_token: Some("rtok2".into()),
            expires_in: Some(3600),
            token_type: Some("Bearer".into()),
            scope: None,
        });
        apply_oauth_refresh(&mut tab, outcome, now).unwrap();
        assert_eq!(tab.oauth_access_token, "new");
        assert_eq!(tab.oauth_refresh_token, "rtok2", "the rotation is kept");
        assert_eq!(tab.oauth_expires_at, Some(now + 3600));
        assert!(tab.modified);

        // No rotation and no lifetime: the stored refresh token stays and
        // the replaced token's expiry does not.
        tab.modified = false;
        let outcome = Ok(TokenResponse {
            access_token: "newer".into(),
            refresh_token: None,
            expires_in: None,
            token_type: None,
            scope: None,
        });
        apply_oauth_refresh(&mut tab, outcome, now).unwrap();
        assert_eq!(tab.oauth_access_token, "newer");
        assert_eq!(tab.oauth_refresh_token, "rtok2");
        assert_eq!(tab.oauth_expires_at, None);

        // Transient failure: the error comes back and every stored
        // value stays, so the next send can try the same token again.
        let transient = nyawit_http::oauth::OAuthError {
            kind: nyawit_http::oauth::OAuthErrorKind::Transient,
            message: "nope".into(),
            retry_after: None,
        };
        let error = apply_oauth_refresh(&mut tab, Err(transient), now).unwrap_err();
        assert_eq!(error.message, "nope");
        assert_eq!(tab.oauth_access_token, "newer");
        assert_eq!(tab.oauth_refresh_token, "rtok2");

        // invalid_grant: the refresh token is dead and is cleared, so
        // it is not retried on every send.
        let dead = nyawit_http::oauth::OAuthError {
            kind: nyawit_http::oauth::OAuthErrorKind::InvalidGrant,
            message: "invalid_grant".into(),
            retry_after: None,
        };
        apply_oauth_refresh(&mut tab, Err(dead), now).unwrap_err();
        assert_eq!(tab.oauth_refresh_token, "");
        assert_eq!(tab.oauth_expires_at, None);
    }

    #[test]
    fn a_saved_token_set_restores_the_refresh_token_a_reopened_tab_lacks() {
        use crate::domain::request::AuthType;

        let dir = TempDir::new("oauth-restore");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let root = crate::app::update::request::oauth_state_root(&state);
        nyawit_store::oauth_tokens::put(
            &root,
            nyawit_store::oauth_tokens::OAuthTokenSet {
                token_url: "https://idp.example/token".into(),
                client_id: "cid".into(),
                access_token: "saved-access".into(),
                refresh_token: Some("saved-refresh".into()),
                expires_at: Some(1_800_000_000),
                scope: None,
                token_type: Some("Bearer".into()),
            },
        )
        .unwrap();

        let tab = state.tabs.active_tab_mut();
        tab.auth_type = AuthType::OAuth2;
        tab.oauth_token_url = "https://idp.example/token".into();
        tab.oauth_client_id = "cid".into();
        restore_oauth_from_store(&mut state);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.oauth_access_token, "saved-access");
        assert_eq!(tab.oauth_refresh_token, "saved-refresh");
        assert_eq!(tab.oauth_expires_at, Some(1_800_000_000));

        // A tab that already holds a refresh token is left alone.
        state.tabs.active_tab_mut().oauth_refresh_token = "typed".into();
        state.tabs.active_tab_mut().oauth_access_token = "typed-access".into();
        restore_oauth_from_store(&mut state);
        assert_eq!(state.tabs.active_tab().oauth_refresh_token, "typed");
        assert_eq!(state.tabs.active_tab().oauth_access_token, "typed-access");
    }

    #[test]
    fn an_expired_oauth2_token_is_refreshed_before_the_send_and_the_new_token_goes_out() {
        use crate::domain::request::AuthType;

        let dir = TempDir::new("oauth-refresh");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let token_body = r#"{"access_token":"newtok","refresh_token":"rtnew","expires_in":3600}"#;
        let token_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{token_body}",
            token_body.len()
        );
        let (token_url, token_server) = serve_once(token_response.into_bytes());
        let (target_url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        let tab = state.tabs.active_tab_mut();
        tab.url = format!("{target_url}/thing");
        tab.auth_type = AuthType::OAuth2;
        tab.oauth_token_url = token_url;
        tab.oauth_client_id = "cid".into();
        tab.oauth_refresh_token = "rtold".into();
        tab.oauth_expires_at = Some(1); // long expired

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let token_wire = token_server.join().unwrap();
        assert!(
            token_wire.starts_with("POST / HTTP/1.1"),
            "the refresh traded first: {token_wire}"
        );
        assert!(
            token_wire.contains("grant_type=refresh_token&refresh_token=rtold&client_id=cid"),
            "the stored refresh token was sent: {token_wire}"
        );
        let wire = server.join().unwrap();
        assert!(
            wire.to_ascii_lowercase()
                .contains("authorization: bearer newtok"),
            "the refreshed token went out: {wire}"
        );
        assert_eq!(
            state
                .tabs
                .active_tab()
                .response
                .as_ref()
                .and_then(|r| r.error.clone()),
            None
        );
        let tab = state.tabs.active_tab();
        assert_eq!(tab.oauth_access_token, "newtok");
        assert_eq!(tab.oauth_refresh_token, "rtnew", "the rotation was stored");
        assert!(
            tab.oauth_expires_at.is_some_and(|exp| exp > 1_700_000_000),
            "expiry counted from now: {:?}",
            tab.oauth_expires_at
        );
        assert!(tab.modified, "refreshed tokens mark the tab modified");
    }

    #[test]
    fn a_failed_oauth2_refresh_warns_and_still_sends_with_the_old_token() {
        use crate::domain::request::AuthType;

        let dir = TempDir::new("oauth-refresh-fails");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let (token_url, token_server) = serve_once(
            &b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
        );
        let (target_url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        let tab = state.tabs.active_tab_mut();
        tab.url = format!("{target_url}/thing");
        tab.auth_type = AuthType::OAuth2;
        tab.oauth_token_url = token_url;
        tab.oauth_client_id = "cid".into();
        tab.oauth_access_token = "oldtok".into();
        tab.oauth_refresh_token = "rtold".into();
        tab.oauth_expires_at = Some(1);

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let _ = token_server.join().unwrap();
        let wire = server.join().unwrap();
        assert!(
            wire.to_ascii_lowercase()
                .contains("authorization: bearer oldtok"),
            "the send went out with the old token anyway: {wire}"
        );
        assert_eq!(
            state
                .tabs
                .active_tab()
                .response
                .as_ref()
                .and_then(|r| r.error.clone()),
            None
        );
        assert_eq!(
            state.tabs.active_tab().oauth_access_token,
            "oldtok",
            "nothing was overwritten"
        );
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("OAuth2 token refresh failed")),
            "the status line says why: {:?}",
            state.status_message
        );
    }

    #[test]
    fn revealing_a_request_in_a_folder_cycle_ends() {
        use crate::domain::group::Group;
        let dir = TempDir::new("reveal-cycle");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let group = |id: &str, parent: &str| Group {
            id: id.into(),
            parent_id: parent.into(),
            parent_is_collection: false,
            name: id.into(),
            display_name: String::new(),
            sort_order: 0,
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        };
        state.groups = vec![group("a", "b"), group("b", "a")];
        let placement = Placement {
            collection_id: "c".into(),
            group_id: Some("a".into()),
            sort_order: 0,
        };

        reveal(&mut state, &placement);

        assert!(state.sidebar.expanded.contains("a") && state.sidebar.expanded.contains("b"));
    }

    #[test]
    fn a_save_that_cannot_write_rolls_back_and_stays_dirty() {
        let dir = TempDir::new("save-rollback");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let mut old = SavedRequest::new_in_group("col".to_owned(), None, "Health".to_owned(), 0);
        old.id = "req".to_owned();
        old.url = "https://x.io/old".to_owned();
        state.requests.insert("col".to_owned(), vec![old]);
        let tab_id = state.tabs.active_tab().id.clone();
        {
            let tab = state.tabs.active_tab_mut();
            tab.title = "Health".to_owned();
            tab.url = "https://x.io/new".to_owned();
            tab.saved_as = Some(("col".to_owned(), "req".to_owned()));
            tab.modified = true;
        }
        state.store = None;
        let _ = save_request(
            &mut state,
            &tab_id,
            "req".to_owned(),
            Placement {
                collection_id: "col".to_owned(),
                group_id: None,
                sort_order: 0,
            },
        );
        assert_eq!(
            state.requests["col"][0].url, "https://x.io/old",
            "the bucket keeps the saved request, not the unsaved edit"
        );
        let tab = state.tabs.active_tab();
        assert!(tab.modified, "the tab stays dirty after a failed save");
        assert_eq!(
            tab.saved_as,
            Some(("col".to_owned(), "req".to_owned())),
            "the tab keeps its link"
        );
    }

    #[test]
    fn example_auth_switch_signs_the_request_that_is_sent() {
        // One send with the switch on, one with it off (the default):
        // the signature and key-id headers are on the wire only when
        // the user switched the extension on, and the real credential
        // header is never replaced by its redaction.
        for enabled in [true, false] {
            let dir = TempDir::new(if enabled {
                "ext-auth-on"
            } else {
                "ext-auth-off"
            });
            let mut state = crate::app::scratch_state(dir.path().to_path_buf());
            let mut env = AppEnvironment {
                id: "env".into(),
                name: "env".into(),
                variables: [
                    ("token".to_owned(), "token-rahasia-123".to_owned()),
                    ("key_id".to_owned(), "kunci-123".to_owned()),
                ]
                .into(),
                is_active: true,
                var_meta: Default::default(),
                extends: None,
            };
            env.var_meta.insert(
                "token".to_owned(),
                nyawit_core::domain::environment::EnvVarMeta {
                    enabled: true,
                    secret: true,
                    var_type: None,
                    description: None,
                },
            );
            state.environments = vec![env];
            if enabled {
                state
                    .extension_enabled
                    .insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), true);
                state.extension_grants.insert(
                    nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(),
                    vec!["auth.sign".into(), "variables.read".into()],
                );
            }
            let (url, server) = serve_once(
                &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..],
            );
            let tab = state.tabs.active_tab_mut();
            tab.url = url;
            tab.headers = vec![KeyValue {
                id: "h".into(),
                key: "Authorization".into(),
                value: "Bearer {{token}}".into(),
                enabled: true,
            }];

            let task = send_request(&mut state);
            crate::app::settle(&mut state, task);

            let tab = state.tabs.active_tab();
            assert_eq!(tab.response.as_ref().and_then(|r| r.error.clone()), None);
            let wire = server.join().unwrap().to_ascii_lowercase();
            assert!(
                wire.contains("authorization: bearer token-rahasia-123"),
                "the real credential goes out, never the placeholder: {wire}"
            );
            assert!(!wire.contains("{{redacted}}"), "{wire}");
            assert_eq!(
                wire.contains("x-nyawit-signature:"),
                enabled,
                "signature header present iff switched on: {wire}"
            );
            assert_eq!(
                wire.contains("x-nyawit-key-id: kunci-123"),
                enabled,
                "non-secret variable read iff switched on: {wire}"
            );
        }
    }
    #[test]
    fn example_auth_guest_sees_only_the_redacted_form_of_every_secret_layer() {
        // The signature is a hash of the URL the guest saw. Two runs
        // whose secrets differ everywhere — a collection/folder
        // secret, a process.env secret, a custom-named API key in
        // the query (percent-encoded on the wire), URL userinfo, a
        // fragment token — must sign identically, or some secret
        // reached the guest. A plain variable copying the folder
        // secret must not be readable either.
        let sign = |folder_secret: &str, process_secret: &str, api_key: &str| {
            let dir = TempDir::new("ext-auth-redacted");
            let state = crate::app::scratch_state(dir.path().to_path_buf());
            let mut model = state.tabs.active_tab().to_request();
            model.url = "https://{{folder_secret}}:sandi@contoh.id/api\
                         ?x={{folder_secret}}#access_token={{process.env.API_KEY}}"
                .to_owned();
            model.auth.active = nyawit_core::domain::model::AuthKind::ApiKey;
            model.auth.api_key = nyawit_core::domain::model::ApiKeyAuth {
                name: "tanda".to_owned(),
                value: api_key.to_owned(),
                location: nyawit_core::domain::request::ApiKeyLocation::Query,
            };
            let collection_vars: std::collections::BTreeMap<String, String> = [
                ("folder_secret".to_owned(), folder_secret.to_owned()),
                ("key_id".to_owned(), folder_secret.to_owned()),
            ]
            .into_iter()
            .collect();
            let secret_names: std::collections::BTreeSet<String> =
                ["folder_secret".to_owned()].into_iter().collect();
            let merged = nyawit_core::domain::environment::merged_variables_with_secrets(
                &collection_vars,
                &secret_names,
                None,
                None,
            )
            .expect("collection layer applies");
            let process: std::collections::HashMap<String, String> =
                [("API_KEY".to_owned(), process_secret.to_owned())]
                    .into_iter()
                    .collect();
            let scoped = nyawit_core::domain::environment::with_process_env(&merged, &process);
            assert!(scoped.var_secret("folder_secret"));
            assert!(scoped.var_secret("process.env.API_KEY"));

            let enabled: std::collections::BTreeMap<String, bool> =
                [(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), true)]
                    .into_iter()
                    .collect();
            let grants: std::collections::BTreeMap<String, Vec<String>> = [(
                nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(),
                vec!["auth.sign".into(), "variables.read".into()],
            )]
            .into_iter()
            .collect();
            apply_example_auth(&enabled, &grants, &mut model, Some(&scoped), None)
                .expect("signing succeeds");
            assert!(
                !model
                    .headers
                    .iter()
                    .any(|row| row.key.eq_ignore_ascii_case("x-nyawit-key-id")),
                "a plain variable copying a secret is not readable: {:?}",
                model.headers
            );
            model
                .headers
                .iter()
                .find(|row| row.key.eq_ignore_ascii_case("x-nyawit-signature"))
                .map(|row| row.value.clone())
                .expect("signature header merged")
        };
        let first = sign("folder secret&1", "proses-1", "kunci api&1");
        let second = sign("lain sama sekali&2", "proses-2", "kunci api&2");
        assert_eq!(
            first, second,
            "the guest signed the redacted form, not any secret"
        );
    }

    #[test]
    fn example_auth_with_a_stale_grant_does_not_sign() {
        // Switched on under a permission set the manifest no longer
        // declares: the switch reads off, so nothing signs (and the
        // send is the user's unsigned request, not a failure).
        let dir = TempDir::new("ext-auth-stale-grant");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        let mut model = state.tabs.active_tab().to_request();
        model.url = "https://contoh.id/api".to_owned();
        let enabled: std::collections::BTreeMap<String, bool> =
            [(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), true)]
                .into_iter()
                .collect();
        for grants in [
            std::collections::BTreeMap::new(),
            [(
                nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(),
                vec!["auth.sign".into()],
            )]
            .into_iter()
            .collect(),
        ] {
            apply_example_auth(&enabled, &grants, &mut model, None, None)
                .expect("stale grant is off, not an error");
            assert!(
                !model
                    .headers
                    .iter()
                    .any(|row| row.key.eq_ignore_ascii_case("x-nyawit-signature")),
                "no signature under a stale grant"
            );
        }
    }

    #[test]
    fn guest_headers_cannot_smuggle_a_variable_placeholder() {
        // The model is resolved again on the way out: a guest value
        // holding `{{token}}` would have the secret substituted into
        // a header of the guest's choosing. Rejected, fail-closed.
        // An exact echo of the user's own unresolved header is not
        // the guest's doing and still merges (as a no-op skip).
        let dir = TempDir::new("ext-auth-placeholder");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        let mut model = state.tabs.active_tab().to_request();
        let resolved: std::collections::BTreeMap<String, String> =
            [("X-Own".to_owned(), "{{belum-ada}}".to_owned())]
                .into_iter()
                .collect();
        let echo: std::collections::BTreeMap<String, String> =
            [("x-own".to_owned(), "{{belum-ada}}".to_owned())]
                .into_iter()
                .collect();
        merge_guest_headers(&mut model, &resolved, echo).expect("echo is exempt");
        for value in ["{{token}}", "Bearer {{ token }}", "x{{$guid}}y"] {
            let headers: std::collections::BTreeMap<String, String> =
                [("X-Leak".to_owned(), value.to_owned())]
                    .into_iter()
                    .collect();
            assert!(
                merge_guest_headers(&mut model, &resolved, headers).is_err(),
                "{value:?} must be rejected"
            );
            assert!(
                !model
                    .headers
                    .iter()
                    .any(|row| row.key.eq_ignore_ascii_case("x-leak")),
                "nothing of {value:?} merged"
            );
        }
    }
    #[test]
    fn dynamic_token_without_active_extension_is_an_error_not_a_literal() {
        let dir = TempDir::new("dynvar-fail-closed");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        let mut model = state.tabs.active_tab().to_request();
        model.url = "https://example.com/{{$ext.user_id}}".to_owned();
        let env = AppEnvironment {
            id: "env".into(),
            name: "env".into(),
            variables: Default::default(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        let error = resolve_dynamic_var_extensions(
            &state.data_dir.join("extensions"),
            &[],
            &mut model,
            Some(&env),
            None,
        )
        .expect_err("token with no active dynamic-variable extension must fail");
        assert!(error.contains("dynamic-variable"), "{error}");
        assert!(model.url.contains("{{$ext.user_id}}"), "model unchanged");
    }

    #[test]
    fn broken_enabled_auth_is_reported_and_safe_mode_disables_defaults() {
        let dir = TempDir::new("broken-auth");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state
            .extension_ui
            .installed
            .register(nyawit_extensions::InstalledExtension {
                id: "dev.contoh.auth".to_owned(),
                name: "Auth".to_owned(),
                kind: nyawit_extensions::ExtensionKind::Auth,
                version: nyawit_extensions::Version::new(1, 0, 0),
                source: nyawit_extensions::InstallSource::Local,
                enabled: true,
                granted_permissions: vec![nyawit_extensions::Permission::AuthSign],
                granted_capabilities: vec![nyawit_extensions::ExtensionKind::Auth],
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            })
            .expect("register");
        // No payload folder: enabled but corrupt, so the send
        // path must see it as broken, never silently unsigned.
        let broken =
            state.broken_capability_extensions(nyawit_extensions::ExtensionKind::Auth);
        assert_eq!(broken.len(), 1, "{broken:?}");
        assert_eq!(broken[0].0, "dev.contoh.auth");
        assert!(state.active_auth_extensions().is_empty());

        // Safe mode: nothing counts as broken (the user asked for
        // everything off) and nothing is effectively enabled.
        state.extension_ui.installed.enter_safe_mode();
        assert!(
            state
                .broken_capability_extensions(nyawit_extensions::ExtensionKind::Auth)
                .is_empty()
        );
        assert!(
            !state
                .extension_ui
                .installed
                .effective_enabled("dev.contoh.auth")
        );
    }

    #[test]
    fn guest_variables_taint_non_secret_values_carrying_a_secret() {
        let mut env = AppEnvironment {
            id: "env".into(),
            name: "env".into(),
            variables: [
                ("token".to_owned(), "s3cr3t-value".to_owned()),
                ("label".to_owned(), "prefix s3cr3t-value".to_owned()),
                ("plain".to_owned(), "hello".to_owned()),
            ]
            .into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        env.var_meta.insert(
            "token".to_owned(),
            crate::domain::environment::EnvVarMeta {
                secret: true,
                ..Default::default()
            },
        );
        let vars = guest_variables(Some(&env));
        assert!(vars.is_secret("token"));
        assert!(vars.is_secret("label"), "tainted by the secret value");
        assert!(!vars.is_secret("plain"));
        assert_eq!(vars.get_non_secret("plain"), Some("hello"));
    }
}
