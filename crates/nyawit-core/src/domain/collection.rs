use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::network::NetworkSettings;
use super::request::{
    ApiKeyLocation, AuthType, BinaryBody, BodyType, FormField, HttpMethod, KeyValue,
};

fn default_body_type() -> BodyType {
    BodyType::None
}

fn default_jwt_algo() -> String {
    "HS256".to_owned()
}

/// A named top-level container of requests and groups.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    /// Milliseconds since the Unix epoch; collections list oldest first.
    pub created_at: i64,
    /// Where the collection was imported from, for collections that can be
    /// fetched again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CollectionSource>,
    /// Collection-scope `{{variables}}`: the middle layer when a request
    /// is resolved, under the active environment and over the global
    /// scope (see [`super::environment::merged_variables`]). Empty — and
    /// absent from the file — for collections that define none, so files
    /// written before this field existed stay byte-identical.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<String, String>,
    /// A description per collection variable name, as typed in the
    /// variables editor's Description column. Absent — and absent from
    /// the file — when none is described, so older files read unchanged
    /// and undescribed collections stay byte-identical.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variable_descriptions: BTreeMap<String, String>,
    /// Markdown documentation (Bruno's collection Docs), absent when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub docs: String,
    /// Short description (`info.description`), absent when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Tags (`info.tags`), normalized; absent when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Collection Settings defaults (Headers/Vars/Auth/…), absent when empty.
    #[serde(default, skip_serializing_if = "CollectionDefaults::is_empty")]
    pub defaults: CollectionDefaults,
}

/// Auth a collection/folder hands down, in the same field shape a request
/// carries so every scheme Bruno supports round-trips, not only the common
/// ones the Settings editor exposes first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthDefaults {
    #[serde(default = "default_auth_type", skip_serializing_if = "auth_is_none")]
    pub auth_type: AuthType,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bearer_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub basic_user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub basic_pass: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key_value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cookie_string: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jwt_secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jwt_subject: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jwt_algo: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_token_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_auth_url: String,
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
    #[serde(
        default = "default_api_key_location",
        skip_serializing_if = "api_key_location_is_header"
    )]
    pub api_key_location: ApiKeyLocation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oauth1_include_body_hash: bool,
}
fn default_api_key_location() -> ApiKeyLocation {
    ApiKeyLocation::Header
}
fn default_auth_type() -> AuthType {
    AuthType::None
}
fn auth_is_none(t: &AuthType) -> bool {
    *t == AuthType::None
}
#[allow(clippy::trivially_copy_pass_by_ref)]
fn api_key_location_is_header(l: &ApiKeyLocation) -> bool {
    *l == ApiKeyLocation::Header
}
impl Default for AuthDefaults {
    fn default() -> Self {
        Self {
            auth_type: AuthType::None,
            api_key_location: ApiKeyLocation::Header,
            oauth_expires_at: None,
            oauth1_include_body_hash: false,
            bearer_token: String::new(),
            basic_user: String::new(),
            basic_pass: String::new(),
            api_key_name: String::new(),
            api_key_value: String::new(),
            cookie_string: String::new(),
            jwt_secret: String::new(),
            jwt_subject: String::new(),
            jwt_algo: String::new(),
            oauth_token_url: String::new(),
            oauth_auth_url: String::new(),
            oauth_client_id: String::new(),
            oauth_client_secret: String::new(),
            oauth_scopes: String::new(),
            oauth_access_token: String::new(),
            oauth_refresh_token: String::new(),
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
        }
    }
}
impl AuthDefaults {
    pub fn is_empty(&self) -> bool {
        self.auth_type == AuthType::None
    }
    pub fn from_request(req: &SavedRequest) -> Self {
        Self {
            auth_type: req.auth_type.clone(),
            api_key_location: req.api_key_location,
            oauth_expires_at: req.oauth_expires_at,
            oauth1_include_body_hash: req.oauth1_include_body_hash,
            bearer_token: req.bearer_token.clone(),
            basic_user: req.basic_user.clone(),
            basic_pass: req.basic_pass.clone(),
            api_key_name: req.api_key_name.clone(),
            api_key_value: req.api_key_value.clone(),
            cookie_string: req.cookie_string.clone(),
            jwt_secret: req.jwt_secret.clone(),
            jwt_subject: req.jwt_subject.clone(),
            jwt_algo: req.jwt_algo.clone(),
            oauth_token_url: req.oauth_token_url.clone(),
            oauth_auth_url: req.oauth_auth_url.clone(),
            oauth_client_id: req.oauth_client_id.clone(),
            oauth_client_secret: req.oauth_client_secret.clone(),
            oauth_scopes: req.oauth_scopes.clone(),
            oauth_access_token: req.oauth_access_token.clone(),
            oauth_refresh_token: req.oauth_refresh_token.clone(),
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
        }
    }
    pub fn apply_to(&self, req: &mut SavedRequest) {
        req.auth_type.clone_from(&self.auth_type);
        req.api_key_location = self.api_key_location;
        req.oauth_expires_at = self.oauth_expires_at;
        req.oauth1_include_body_hash = self.oauth1_include_body_hash;
        req.bearer_token.clone_from(&self.bearer_token);
        req.basic_user.clone_from(&self.basic_user);
        req.basic_pass.clone_from(&self.basic_pass);
        req.api_key_name.clone_from(&self.api_key_name);
        req.api_key_value.clone_from(&self.api_key_value);
        req.cookie_string.clone_from(&self.cookie_string);
        req.jwt_secret.clone_from(&self.jwt_secret);
        req.jwt_subject.clone_from(&self.jwt_subject);
        req.jwt_algo.clone_from(&self.jwt_algo);
        req.oauth_token_url.clone_from(&self.oauth_token_url);
        req.oauth_auth_url.clone_from(&self.oauth_auth_url);
        req.oauth_client_id.clone_from(&self.oauth_client_id);
        req.oauth_client_secret
            .clone_from(&self.oauth_client_secret);
        req.oauth_scopes.clone_from(&self.oauth_scopes);
        req.oauth_access_token.clone_from(&self.oauth_access_token);
        req.oauth_refresh_token
            .clone_from(&self.oauth_refresh_token);
        req.digest_user.clone_from(&self.digest_user);
        req.digest_pass.clone_from(&self.digest_pass);
        req.ntlm_user.clone_from(&self.ntlm_user);
        req.ntlm_pass.clone_from(&self.ntlm_pass);
        req.ntlm_domain.clone_from(&self.ntlm_domain);
        req.aws_access_key_id.clone_from(&self.aws_access_key_id);
        req.aws_secret_access_key
            .clone_from(&self.aws_secret_access_key);
        req.aws_session_token.clone_from(&self.aws_session_token);
        req.aws_service.clone_from(&self.aws_service);
        req.aws_region.clone_from(&self.aws_region);
        req.aws_profile_name.clone_from(&self.aws_profile_name);
        req.oauth1_consumer_key
            .clone_from(&self.oauth1_consumer_key);
        req.oauth1_consumer_secret
            .clone_from(&self.oauth1_consumer_secret);
        req.oauth1_access_token
            .clone_from(&self.oauth1_access_token);
        req.oauth1_access_token_secret
            .clone_from(&self.oauth1_access_token_secret);
        req.oauth1_callback_url
            .clone_from(&self.oauth1_callback_url);
        req.oauth1_verifier.clone_from(&self.oauth1_verifier);
        req.oauth1_signature_method
            .clone_from(&self.oauth1_signature_method);
        req.oauth1_private_key.clone_from(&self.oauth1_private_key);
        req.oauth1_private_key_type
            .clone_from(&self.oauth1_private_key_type);
        req.oauth1_timestamp.clone_from(&self.oauth1_timestamp);
        req.oauth1_nonce.clone_from(&self.oauth1_nonce);
        req.oauth1_version.clone_from(&self.oauth1_version);
        req.oauth1_realm.clone_from(&self.oauth1_realm);
        req.oauth1_placement.clone_from(&self.oauth1_placement);
        req.oauth_grant.clone_from(&self.oauth_grant);
        req.oauth_credentials_placement
            .clone_from(&self.oauth_credentials_placement);
        req.oauth_username.clone_from(&self.oauth_username);
        req.oauth_password.clone_from(&self.oauth_password);
    }
}

/// Everything Bruno's collection/folder Settings holds beyond Overview:
/// inherited headers/vars/auth/scripts/tests, new-request presets, proxy,
/// client certificates, secret variables and protobuf sources. Absent from
/// serialized collections/groups while empty, so old files stay identical.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CollectionDefaults {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<String, String>,
    /// Names in `variables` (or the collection's own variables, at
    /// the root) that are disabled: kept with their values, written
    /// back as `enabled: false`, but never resolved. Without this a
    /// disabled variable read from Bruno YAML came back enabled.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_variables: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variable_descriptions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "AuthDefaults::is_empty")]
    pub auth: AuthDefaults,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub test_script: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<Assertion>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset_method: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset_body_type: String,
    /// `""`/`inherit`, `direct`, `proxy` or `pac`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy_mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy_no_proxy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_cert_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_key_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_cert_path: String,
    /// Secret variable values. Exporters write only the names; the app
    /// keeps values in local app data (see nyawit-store collection secrets).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secret_variables: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proto_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proto_import_dirs: Vec<String>,
}
impl CollectionDefaults {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    /// Drops blank rows/names and trims scalar settings, in place.
    pub fn normalize(&mut self) {
        self.headers.retain(|h| !h.key.trim().is_empty());
        for h in &mut self.headers {
            h.key = h.key.trim().to_owned();
        }
        self.variables.retain(|k, _| !k.trim().is_empty());
        self.disabled_variables.retain(|k| !k.trim().is_empty());
        self.secret_variables.retain(|k, _| !k.trim().is_empty());
        self.assertions.retain(|a| !a.expression.trim().is_empty());
        for v in [
            &mut self.preset_method,
            &mut self.preset_url,
            &mut self.preset_body_type,
            &mut self.proxy_mode,
            &mut self.proxy_url,
            &mut self.proxy_no_proxy,
            &mut self.client_cert_path,
            &mut self.client_key_path,
            &mut self.ca_cert_path,
        ] {
            *v = v.trim().to_owned();
        }
        self.preset_method = self.preset_method.to_ascii_uppercase();
        self.proxy_mode = self.proxy_mode.to_ascii_lowercase();
        if self.proxy_mode == "inherit" {
            self.proxy_mode.clear();
        }
        for list in [&mut self.proto_files, &mut self.proto_import_dirs] {
            let mut seen = Vec::new();
            for item in list.drain(..) {
                let item = item.trim().to_owned();
                if !item.is_empty() && !seen.contains(&item) {
                    seen.push(item);
                }
            }
            *list = seen;
        }
    }
    /// `self` (the nearer folder) over `parent` (collection/ancestor).
    pub fn merged_over(&self, parent: &Self) -> Self {
        let mut out = parent.clone();
        for h in &self.headers {
            out.headers.retain(|o| !o.key.eq_ignore_ascii_case(&h.key));
            out.headers.push(h.clone());
        }
        // The nearer layer decides each variable it defines, in
        // whichever map: a plain definition here replaces an
        // ancestor's secret one (and is no longer secret), a secret
        // definition replaces an ancestor's plain one. Leaving both
        // maps holding the name would let whichever map a consumer
        // folds last win by accident, secret flag included.
        for name in self.variables.keys() {
            out.secret_variables.remove(name);
        }
        for name in self.secret_variables.keys() {
            out.variables.remove(name);
        }
        out.variables
            .extend(self.variables.iter().map(|(k, v)| (k.clone(), v.clone())));
        out.variable_descriptions.extend(
            self.variable_descriptions
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        out.secret_variables.extend(
            self.secret_variables
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        // The nearer layer decides each variable it defines: one it
        // enables clears an ancestor's disable, one it disables
        // stays disabled over an ancestor's value.
        for name in self.variables.keys().chain(self.secret_variables.keys()) {
            if !self.disabled_variables.contains(name) {
                out.disabled_variables.remove(name);
            }
        }
        out.disabled_variables
            .extend(self.disabled_variables.iter().cloned());
        if !self.auth.is_empty() {
            out.auth.clone_from(&self.auth);
        }
        out.pre_request_script =
            join_default_scripts(&parent.pre_request_script, &self.pre_request_script);
        out.test_script = join_default_scripts(&parent.test_script, &self.test_script);
        for a in &self.assertions {
            if !out.assertions.contains(a) {
                out.assertions.push(a.clone());
            }
        }
        for (dst, src) in [
            (&mut out.preset_method, &self.preset_method),
            (&mut out.preset_url, &self.preset_url),
            (&mut out.preset_body_type, &self.preset_body_type),
            (&mut out.proxy_mode, &self.proxy_mode),
            (&mut out.proxy_url, &self.proxy_url),
            (&mut out.proxy_no_proxy, &self.proxy_no_proxy),
            (&mut out.client_cert_path, &self.client_cert_path),
            (&mut out.client_key_path, &self.client_key_path),
            (&mut out.ca_cert_path, &self.ca_cert_path),
        ] {
            if !src.is_empty() {
                dst.clone_from(src);
            }
        }
        for f in &self.proto_files {
            if !out.proto_files.contains(f) {
                out.proto_files.push(f.clone());
            }
        }
        for d in &self.proto_import_dirs {
            if !out.proto_import_dirs.contains(d) {
                out.proto_import_dirs.push(d.clone());
            }
        }
        out
    }
    /// Applies inheritance to a request about to be sent/run: the request's
    /// own headers and auth win; scripts/assertions run before its own.
    /// Exact duplicates (already baked in by an importer) are not repeated.
    pub fn apply_to_request(&self, req: &mut SavedRequest) {
        let inherited: Vec<KeyValue> = self
            .headers
            .iter()
            .filter(|h| {
                h.enabled
                    && !req
                        .headers
                        .iter()
                        .any(|o| o.key.eq_ignore_ascii_case(&h.key))
            })
            .cloned()
            .collect();
        req.headers.splice(0..0, inherited);
        if req.auth_type == AuthType::None && !self.auth.is_empty() {
            self.auth.apply_to(req);
        }
        req.pre_request_script =
            join_default_scripts(&self.pre_request_script, &req.pre_request_script);
        req.test_script = join_default_scripts(&self.test_script, &req.test_script);
        let mut assertions: Vec<Assertion> = self
            .assertions
            .iter()
            .filter(|a| !req.assertions.contains(a))
            .cloned()
            .collect();
        assertions.append(&mut req.assertions);
        req.assertions = assertions;
    }
}
impl CollectionDefaults {
    /// [`Self::apply_to_request`] for the send-time model.
    pub fn apply_to_model(&self, req: &mut super::model::Request) {
        let inherited: Vec<KeyValue> = self
            .headers
            .iter()
            .filter(|h| {
                h.enabled
                    && !req
                        .headers
                        .iter()
                        .any(|o| o.key.eq_ignore_ascii_case(&h.key))
            })
            .cloned()
            .collect();
        req.headers.splice(0..0, inherited);
        if req.auth.active == super::model::AuthKind::None && !self.auth.is_empty() {
            let mut probe = SavedRequest::new_in(String::new(), String::new());
            self.auth.apply_to(&mut probe);
            req.auth = super::model::Request::from(probe).auth;
        }
        req.scripts.pre_request =
            join_default_scripts(&self.pre_request_script, &req.scripts.pre_request);
        req.scripts.test = join_default_scripts(&self.test_script, &req.scripts.test);
        let mut assertions: Vec<Assertion> = self
            .assertions
            .iter()
            .filter(|a| !req.assertions.contains(a))
            .cloned()
            .collect();
        assertions.append(&mut req.assertions);
        req.assertions = assertions;
    }
}
fn join_default_scripts(first: &str, second: &str) -> String {
    let (a, b) = (first.trim(), second.trim());
    if a.is_empty() {
        return second.to_owned();
    }
    if b.is_empty() || b == a || b.starts_with(&format!("{a}\n")) {
        return second.to_owned();
    }
    format!("{first}\n{second}")
}

/// The document a collection was imported from, and what the last fetch of
/// it returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionSource {
    /// As typed, `{{variables}}` unexpanded.
    pub url: String,
    /// The format the document was read as, e.g. "OpenAPI spec".
    pub format: String,
    /// Milliseconds since the Unix epoch.
    pub fetched_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    /// Sent with every fetch. Values are kept only as `{{variable}}`
    /// references, see [`crate::secrets::strip_source_secrets`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KeyValue>,
    /// The OpenAPI `operationId` each request was made from, by request id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub operations: BTreeMap<String, String>,
}

impl CollectionSource {
    /// Follows requests to the new ids `renamed` maps their old ones to;
    /// the `operationId`s of requests it doesn't name are dropped.
    pub fn rekey_operations(&mut self, renamed: &HashMap<String, String>) {
        self.operations = std::mem::take(&mut self.operations)
            .into_iter()
            .filter_map(|(id, operation)| Some((renamed.get(&id)?.clone(), operation)))
            .collect();
    }
}

/// Whether `id` may identify a collection. Ids name files in git
/// repositories, so only 1 to 64 ASCII letters, digits, `-` and `_` pass, and
/// never a name Windows reserves for a device.
pub fn is_valid_collection_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !crate::text::is_windows_device_name(id)
}

impl Collection {
    /// An empty collection with a fresh id, created now.
    pub fn new(name: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            created_at: crate::time::now_millis(),
            source: None,
            variables: BTreeMap::new(),
            variable_descriptions: BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: CollectionDefaults::default(),
        }
    }
}

/// A request as saved in a collection, a history entry or a git file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedRequest {
    pub id: String,
    pub collection_id: String,
    /// The enclosing group, or `None` for a direct child of `collection_id`.
    #[serde(default)]
    pub group_id: Option<String>,
    /// Manual order among the siblings that share this request's parent.
    #[serde(default)]
    pub sort_order: i64,
    pub name: String,
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<KeyValue>,
    pub params: Vec<KeyValue>,
    pub body: String,
    pub body_type: BodyType,
    /// GraphQL variables as typed (JSON text); the query itself is `body`.
    #[serde(default)]
    pub graphql_variables: String,
    pub auth_type: AuthType,
    pub bearer_token: String,
    pub basic_user: String,
    pub basic_pass: String,
    pub api_key_name: String,
    pub api_key_value: String,
    pub api_key_location: ApiKeyLocation,
    pub form_data_fields: Vec<FormField>,
    /// Raw-file body path (streamed, never inlined); empty unless the
    /// body type is `File`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_file_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_file_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_file_mime: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_file_tus: bool,
    /// The binary/file body (sent when `body_type` is `Binary`): the file's
    /// bytes inline as base64. Absent when no file was ever picked.
    #[serde(default, skip_serializing_if = "BinaryBody::is_empty")]
    pub binary_body: BinaryBody,
    pub cookie_string: String,
    pub cookies: Vec<KeyValue>,
    #[serde(default)]
    pub jwt_secret: String,
    #[serde(default)]
    pub jwt_subject: String,
    #[serde(default = "default_jwt_algo")]
    pub jwt_algo: String,
    pub pre_request_script: String,
    pub test_script: String,
    /// Per-request send timeout in milliseconds. `None` (the default, and
    /// what every file written before this field existed reads as) uses the
    /// app-wide default. Skipped when serializing `None` so files written
    /// by older builds stay byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// `OAuth2` token endpoint URL. Empty (and absent from the file) unless
    /// the request uses `OAuth2`; see [`super::model::OAuth2Auth`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_token_url: String,
    /// `OAuth2` authorization endpoint URL.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_auth_url: String,
    /// `OAuth2` device authorization endpoint URL (RFC 8628). Empty
    /// (and absent from the file) unless the device grant is used.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_device_url: String,
    /// `OAuth2` token revocation endpoint URL (RFC 7009). Empty (and
    /// absent from the file) unless revocation is configured.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_revoke_url: String,
    /// `OAuth2` client id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_client_id: String,
    /// `OAuth2` client secret. A credential: stripped by
    /// [`crate::secrets::strip_secrets`] unless it is a `{{variable}}`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_client_secret: String,
    /// `OAuth2` scopes as typed, space-separated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_scopes: String,
    /// The `OAuth2` access token sent as a bearer token. A credential:
    /// stripped like `oauth_client_secret`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_access_token: String,
    /// The `OAuth2` refresh token traded for a fresh access token when the
    /// current one is missing or expired. A credential: stripped like
    /// `oauth_client_secret`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_refresh_token: String,
    /// When the access token expires, in seconds since the Unix epoch.
    /// `None` (the default) means the provider never said, so the token is
    /// not treated as expired. Not a credential: kept by
    /// [`crate::secrets::strip_secrets`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_expires_at: Option<u64>,
    /// Digest username. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest_user: String,
    /// Digest password. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest_pass: String,
    /// NTLM username. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_user: String,
    /// NTLM password. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_pass: String,
    /// NTLM domain (may be empty). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntlm_domain: String,
    /// AWS `SigV4` access key id. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_access_key_id: String,
    /// AWS `SigV4` secret access key. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_secret_access_key: String,
    /// AWS `SigV4` session token. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_session_token: String,
    /// AWS `SigV4` service (e.g. `execute-api`). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_service: String,
    /// AWS `SigV4` region (e.g. `us-east-1`). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_region: String,
    /// AWS `SigV4` profile name in `~/.aws/credentials`. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aws_profile_name: String,
    /// OAuth 1.0 consumer key. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_consumer_key: String,
    /// OAuth 1.0 consumer secret. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_consumer_secret: String,
    /// OAuth 1.0 access token. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_access_token: String,
    /// OAuth 1.0 access token secret. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_access_token_secret: String,
    /// OAuth 1.0 callback URL. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_callback_url: String,
    /// OAuth 1.0 verifier. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_verifier: String,
    /// OAuth 1.0 signature method (empty means `HMAC-SHA1`, Bruno's default). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_signature_method: String,
    /// OAuth 1.0 private key (RSA methods; kept for round-trip). A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_private_key: String,
    /// OAuth 1.0 private key type: `text` or `file`. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_private_key_type: String,
    /// OAuth 1.0 timestamp override (empty means now). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_timestamp: String,
    /// OAuth 1.0 nonce override (empty means generated). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_nonce: String,
    /// OAuth 1.0 version (empty means `1.0`). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_version: String,
    /// OAuth 1.0 realm. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_realm: String,
    /// OAuth 1.0 placement: `header` (default), `query` or `body`. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth1_placement: String,
    /// `OAuth2` grant: empty/`authorization_code`, `device_code`,
    /// `client_credentials` or `password`. Empty (and absent from the
    /// file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_grant: String,
    /// `OAuth2` credentials placement: `basic_auth_header` (Bruno's default) or `body`. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_credentials_placement: String,
    /// `OAuth2` resource-owner username (password grant). Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_username: String,
    /// `OAuth2` resource-owner password. A credential: stripped like `oauth_client_secret`.. Empty (and absent from the file) unless set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_password: String,
    /// OAuth 1.0 `oauth_body_hash` inclusion. Absent when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oauth1_include_body_hash: bool,
    /// Saved response examples, as Bruno keeps them on the request:
    /// named snapshots of a request and its response, written to the
    /// request's YAML file under `examples:`. Absent when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<RequestExample>,
    /// Declarative assertions, as Bruno's Assert tab holds them: an
    /// expression (`res.status`), an operator (`eq`, `gt`, `isTruthy`, …)
    /// and the value it is compared with. Absent when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<Assertion>,
    /// Markdown documentation (Bruno's request Docs tab), absent when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub docs: String,
    /// Short description (`info.description`), absent when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Tags edited in Bruno's request Settings, absent when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Per-request network settings (Bruno's `settings:` block plus
    /// `verifyTls`/`proxy`). Absent when Bruno's defaults, so older
    /// files stay byte-identical.
    #[serde(default, skip_serializing_if = "NetworkSettings::is_default")]
    pub network: NetworkSettings,
}

/// One declarative assertion on a request, Bruno's Assert-tab row. The
/// expression is JavaScript over `res`/`req`/`bru` and the variables in
/// scope; `operator` is one of Bruno's (`eq`, `neq`, `gt`, `gte`, `lt`,
/// `lte`, `in`, `notIn`, `contains`, `notContains`, `length`, `matches`,
/// `notMatches`, `startsWith`, `endsWith`, `between`, and the unary
/// `isEmpty` … `isArray`); `value` is the right-hand side as typed, empty
/// for the unary operators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assertion {
    pub expression: String,
    pub operator: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// A disabled assertion is kept but not run. Absent (enabled) in the
    /// file unless it is off, as Bruno writes `disabled: true`.
    #[serde(default = "enabled_by_default", skip_serializing_if = "is_enabled")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_enabled(enabled: &bool) -> bool {
    *enabled
}

impl Assertion {
    /// An enabled assertion, as the Assert tab's new row starts.
    pub fn new(expression: String, operator: String, value: String) -> Self {
        Self {
            expression,
            operator,
            value,
            enabled: true,
        }
    }

    /// Whether `operator` takes no value (Bruno's unary operators).
    pub fn is_unary(&self) -> bool {
        matches!(
            self.operator.as_str(),
            "isEmpty"
                | "isNotEmpty"
                | "isNull"
                | "isUndefined"
                | "isDefined"
                | "isTruthy"
                | "isFalsy"
                | "isJson"
                | "isNumber"
                | "isString"
                | "isBoolean"
                | "isArray"
        )
    }
}

/// One saved response example on a request (Bruno's response examples):
/// the request as sent and the response it produced, read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestExample {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub request: ExampleRequest,
    pub response: ExampleResponse,
}

/// The request half of a [`RequestExample`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleRequest {
    pub method: HttpMethod,
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<KeyValue>,
    #[serde(default = "default_body_type")]
    pub body_type: BodyType,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

impl Default for ExampleRequest {
    fn default() -> Self {
        Self {
            method: HttpMethod::Get,
            url: String::new(),
            headers: Vec::new(),
            params: Vec::new(),
            body_type: BodyType::None,
            body: String::new(),
        }
    }
}

/// The response half of a [`RequestExample`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleResponse {
    pub status: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status_text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KeyValue>,
    /// `json`, `text`, `xml`, … as Bruno names the body type.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

impl SavedRequest {
    /// A copy of this request under a fresh id, in `collection_id`, named `name`.
    pub fn duplicate_in(&self, collection_id: String, name: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            collection_id,
            name,
            ..self.clone()
        }
    }

    /// An empty GET request directly under `collection_id`.
    pub fn new_in(collection_id: String, name: String) -> Self {
        Self::new_in_group(collection_id, None, name, 0)
    }

    /// An empty GET request under `group_id` (or the collection itself), at
    /// position `sort_order` among its siblings.
    pub fn new_in_group(
        collection_id: String,
        group_id: Option<String>,
        name: String,
        sort_order: i64,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            collection_id,
            group_id,
            sort_order,
            name,
            method: HttpMethod::Get,
            url: String::new(),
            headers: Vec::new(),
            params: Vec::new(),
            body: String::new(),
            body_type: BodyType::None,
            graphql_variables: String::new(),
            auth_type: AuthType::None,
            bearer_token: String::new(),
            basic_user: String::new(),
            basic_pass: String::new(),
            api_key_name: String::new(),
            api_key_value: String::new(),
            api_key_location: ApiKeyLocation::Header,
            form_data_fields: Vec::new(),
            body_file_path: String::new(),
            body_file_name: String::new(),
            body_file_mime: String::new(),
            body_file_tus: false,
            binary_body: Default::default(),
            cookie_string: String::new(),
            cookies: Vec::new(),
            jwt_secret: String::new(),
            jwt_subject: String::new(),
            jwt_algo: default_jwt_algo(),
            pre_request_script: String::new(),
            test_script: String::new(),
            timeout_ms: None,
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
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            network: NetworkSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Collection, CollectionDefaults, is_valid_collection_id};

    #[test]
    fn variables_are_absent_from_the_file_when_empty_and_round_trip_when_set() {
        // A file written before `variables` existed reads as empty…
        let old: Collection =
            serde_json::from_str(r#"{"id":"c1","name":"API","created_at":7}"#).unwrap();
        assert!(old.variables.is_empty());
        // …and serializes back without the field, byte for byte as before.
        let json = serde_json::to_string(&old).unwrap();
        assert_eq!(json, r#"{"id":"c1","name":"API","created_at":7}"#);

        let mut collection = Collection::new("API".into());
        collection.variables = BTreeMap::from([
            ("base_url".to_owned(), "https://api.example".to_owned()),
            ("tenant".to_owned(), "acme".to_owned()),
        ]);
        let json = serde_json::to_string(&collection).unwrap();
        assert!(
            json.contains(r#""variables":{"base_url":"https://api.example","tenant":"acme"}"#),
            "{json}"
        );
        let back: Collection = serde_json::from_str(&json).unwrap();
        assert_eq!(back.variables, collection.variables);
        assert_eq!(back.id, collection.id);
    }

    #[test]
    fn nearer_defaults_decide_plain_versus_secret() {
        let parent = CollectionDefaults {
            variables: BTreeMap::from([("a".into(), "plain".into())]),
            secret_variables: BTreeMap::from([("b".into(), "secret".into())]),
            ..Default::default()
        };
        // Folder makes `a` secret and `b` plain: each name ends in
        // exactly one map, the nearer layer's.
        let nearer = CollectionDefaults {
            variables: BTreeMap::from([("b".into(), "now-plain".into())]),
            secret_variables: BTreeMap::from([("a".into(), "now-secret".into())]),
            ..Default::default()
        };
        let merged = nearer.merged_over(&parent);
        assert_eq!(merged.secret_variables["a"], "now-secret");
        assert!(!merged.variables.contains_key("a"));
        assert_eq!(merged.variables["b"], "now-plain");
        assert!(!merged.secret_variables.contains_key("b"));
    }

    #[test]
    fn collection_ids_are_safe_file_names() {
        assert!(is_valid_collection_id(
            "9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b"
        ));
        assert!(is_valid_collection_id("col_storefront-2"));
        assert!(is_valid_collection_id(&"a".repeat(64)));
        for bad in [
            "",
            "../../x",
            "/etc/passwd",
            "a/b",
            "a\\b",
            "a.b",
            "con",
            "Nul",
            "é",
            &"a".repeat(65),
        ] {
            assert!(!is_valid_collection_id(bad), "{bad:?}");
        }
    }

    /// Files written before variable descriptions existed read with an
    /// empty map, and a collection without descriptions serializes
    /// without the field, byte-identical to the old shape.
    #[test]
    fn old_collection_files_read_without_descriptions() {
        let old = r#"{"id":"c1","name":"Shop","created_at":0,"variables":{"host":"x"}}"#;
        let collection: Collection = serde_json::from_str(old).unwrap();
        assert_eq!(collection.variables["host"], "x");
        assert!(collection.variable_descriptions.is_empty());
        let written = serde_json::to_string(&collection).unwrap();
        assert!(!written.contains("variable_descriptions"), "{written}");

        let mut described = collection.clone();
        described
            .variable_descriptions
            .insert("host".into(), "Where it runs".into());
        let written = serde_json::to_string(&described).unwrap();
        let back: Collection = serde_json::from_str(&written).unwrap();
        assert_eq!(back.variable_descriptions["host"], "Where it runs");
    }
}
