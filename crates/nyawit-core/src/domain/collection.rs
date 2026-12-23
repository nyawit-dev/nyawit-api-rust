use std::collections::{BTreeMap, HashMap};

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

    use super::{Collection, is_valid_collection_id};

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
