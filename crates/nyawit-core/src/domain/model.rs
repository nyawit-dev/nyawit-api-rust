//! The request model: one shape for a request as edited, stored and sent.
//!
//! The settings of every auth scheme and body kind are kept, so switching
//! between them never loses what was typed; [`AuthSettings::effective`] and
//! [`BodySettings::effective`] are the only way to read what is actually
//! sent. On disk a [`Request`] is written as a [`SavedRequest`], byte for
//! byte.

use base64::{Engine as _, engine::general_purpose};
use serde::{Deserialize, Serialize};

use super::collection::SavedRequest;
use super::ids::{CollectionId, GroupId, RequestId};
use super::network::NetworkSettings;
use super::request::{
    ApiKeyLocation, AuthType, BinaryBody, BodyType, FormField, HttpMethod, KeyValue, RawBodyType,
};
use crate::jwt::make_jwt;

/// The only JWT algorithm Nyawit API signs with.
const JWT_ALGO: &str = "HS256";

/// A request in a collection, a tab or a history entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "SavedRequest")]
pub struct Request {
    pub id: RequestId,
    pub collection_id: CollectionId,
    /// The enclosing group, or `None` for a direct child of the collection.
    pub group_id: Option<GroupId>,
    /// Manual order among the siblings that share this request's parent.
    pub sort_order: i64,
    pub name: String,
    pub method: HttpMethod,
    pub url: String,
    pub params: Vec<KeyValue>,
    pub headers: Vec<KeyValue>,
    pub body: BodySettings,
    pub auth: AuthSettings,
    /// What the scripting `cookie()` built-in reads. Not sent.
    pub script_cookies: Vec<KeyValue>,
    pub scripts: Scripts,
    /// Per-request send timeout in milliseconds; `None` uses the caller's
    /// default. See [`SavedRequest::timeout_ms`].
    pub timeout_ms: Option<u64>,
    /// Saved response examples carried with the request, as Bruno
    /// keeps them on it.
    pub examples: Vec<super::collection::RequestExample>,
    /// Declarative assertions (Bruno's Assert tab), run after the response.
    pub assertions: Vec<super::collection::Assertion>,
    /// Markdown documentation (Bruno's Docs tab).
    pub docs: String,
    /// Short description (`info.description`).
    pub description: String,
    /// Tags (Bruno's request Settings).
    pub tags: Vec<String>,
    /// Per-request network settings; see [`NetworkSettings`].
    pub network: NetworkSettings,
}

/// The pre-request and test scripts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scripts {
    pub pre_request: String,
    pub test: String,
}

/// Which body kind is sent: Postman's body types.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BodyKind {
    #[default]
    None,
    /// `multipart/form-data`, text and file fields mixed.
    FormData,
    /// `application/x-www-form-urlencoded`, text fields only.
    UrlEncoded,
    Raw(RawBodyType),
    /// One file as the whole body.
    Binary,
    GraphQl,
}

/// The body as edited: the active kind plus what every kind holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodySettings {
    pub kind: BodyKind,
    /// The JSON or text body, or the GraphQL query.
    pub text: String,
    /// GraphQL variables as typed (JSON text).
    pub graphql_variables: String,
    pub form: Vec<FormField>,
    /// Raw-file body: path streamed from disk, its display name, content
    /// type (`application/octet-stream` when empty) and whether a tus
    /// resumable upload is tried first.
    pub file_path: String,
    pub file_name: String,
    pub file_mime: String,
    pub file_tus: bool,
    /// The binary/file body, kept while other kinds are active too.
    pub binary: BinaryBody,
}

/// The body that is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body<'a> {
    None,
    /// `multipart/form-data` fields (text and file mixed).
    FormData(&'a [FormField]),
    /// `application/x-www-form-urlencoded` fields (text only).
    UrlEncoded(&'a [FormField]),
    Raw {
        kind: RawBodyType,
        text: &'a str,
    },
    GraphQl {
        query: &'a str,
        variables: &'a str,
    },
    /// One file as the whole body: streamed from `path` when one is set,
    /// else the inline bytes `binary` carries.
    Binary {
        path: &'a str,
        name: &'a str,
        mime: &'a str,
        tus: bool,
        binary: &'a BinaryBody,
    },
}

impl BodySettings {
    /// The body of the active kind.
    pub fn effective(&self) -> Body<'_> {
        select_body(BodyParts {
            kind: self.kind,
            text: &self.text,
            variables: &self.graphql_variables,
            form: &self.form,
            file_path: &self.file_path,
            file_name: &self.file_name,
            file_mime: &self.file_mime,
            file_tus: self.file_tus,
            binary: &self.binary,
        })
    }
}

/// The borrowed pieces [`select_body`] picks the active body from; the
/// two owners ([`BodySettings`] and `SavedRequest`) name them differently.
#[derive(Clone, Copy)]
struct BodyParts<'a> {
    kind: BodyKind,
    text: &'a str,
    variables: &'a str,
    form: &'a [FormField],
    file_path: &'a str,
    file_name: &'a str,
    file_mime: &'a str,
    file_tus: bool,
    binary: &'a BinaryBody,
}

fn select_body(parts: BodyParts<'_>) -> Body<'_> {
    let BodyParts {
        kind,
        text,
        variables,
        form,
        file_path,
        file_name,
        file_mime,
        file_tus,
        binary,
    } = parts;
    match kind {
        BodyKind::None => Body::None,
        BodyKind::FormData => Body::FormData(form),
        BodyKind::UrlEncoded => Body::UrlEncoded(form),
        BodyKind::Raw(kind) => Body::Raw { kind, text },
        BodyKind::GraphQl => Body::GraphQl {
            query: text,
            variables,
        },
        BodyKind::Binary => Body::Binary {
            path: file_path,
            name: file_name,
            mime: file_mime,
            tus: file_tus,
            binary,
        },
    }
}

/// Which auth scheme is sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuthKind {
    #[default]
    None,
    Basic,
    Bearer,
    ApiKey,
    Cookie,
    Jwt,
    OAuth2,
    Digest,
    Ntlm,
    AwsV4,
    OAuth1,
}

/// The auth as edited: the active scheme plus what every scheme holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSettings {
    pub active: AuthKind,
    pub basic: BasicAuth,
    pub bearer: BearerAuth,
    pub api_key: ApiKeyAuth,
    pub cookie: CookieAuth,
    pub jwt: JwtAuth,
    pub oauth2: OAuth2Auth,
    pub digest: DigestAuth,
    pub ntlm: NtlmAuth,
    pub aws_v4: AwsV4Auth,
    pub oauth1: OAuth1Auth,
}

/// HTTP Digest credentials (RFC 7616); the challenge is answered when sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DigestAuth {
    pub user: String,
    pub pass: String,
}

/// NTLM credentials; the handshake runs when sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NtlmAuth {
    pub user: String,
    pub pass: String,
    pub domain: String,
}

/// AWS Signature Version 4 signing settings, as Bruno holds them. A
/// `profile_name` reads credentials from `~/.aws/credentials` when sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AwsV4Auth {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    pub service: String,
    pub region: String,
    pub profile_name: String,
}

/// OAuth 1.0 settings, as Bruno holds them. Empty `signature_method`,
/// `version` and `placement` mean Bruno's defaults (`HMAC-SHA1`, `1.0`,
/// `header`); empty `timestamp`/`nonce` are generated when sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OAuth1Auth {
    pub consumer_key: String,
    pub consumer_secret: String,
    pub access_token: String,
    pub access_token_secret: String,
    pub callback_url: String,
    pub verifier: String,
    pub signature_method: String,
    pub private_key: String,
    pub private_key_type: String,
    pub timestamp: String,
    pub nonce: String,
    pub version: String,
    pub realm: String,
    pub placement: String,
    pub include_body_hash: bool,
}

/// HTTP Basic credentials.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BasicAuth {
    pub user: String,
    pub pass: String,
}

/// A bearer token, sent as `Authorization: Bearer …`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BearerAuth {
    pub token: String,
}

/// An API key sent as a header or a query parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyAuth {
    pub name: String,
    pub value: String,
    pub location: ApiKeyLocation,
}

/// A `Cookie` header value, sent as is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CookieAuth {
    pub cookies: String,
}

/// An HS256 token signed with `secret` for `subject` when sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JwtAuth {
    pub secret: String,
    pub subject: String,
}

/// `OAuth2` authorization-code settings. On disk ([`SavedRequest`]) these are
/// the flat `oauth_*` fields; only `access_token` is sent, as a bearer
/// token — the URLs, client identity and scopes drive the browser flow in
/// `nyawit-http`'s `oauth` module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OAuth2Auth {
    pub token_url: String,
    pub auth_url: String,
    /// Device authorization endpoint (RFC 8628), for the
    /// `device_code` grant.
    pub device_url: String,
    /// Token revocation endpoint (RFC 7009), when configured.
    pub revoke_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
    pub access_token: String,
    /// Traded at `token_url` for a fresh access token when the current one
    /// is missing or expired; see [`SavedRequest::oauth_refresh_token`].
    pub refresh_token: String,
    /// When `access_token` expires, in seconds since the Unix epoch;
    /// `None` when unknown.
    pub expires_at: Option<u64>,
    /// The grant: empty/`authorization_code` (browser flow),
    /// `device_code` (device flow), `client_credentials` or
    /// `password` (token fetched when sent).
    pub grant: String,
    /// Where client credentials go in the token request:
    /// `basic_auth_header` (Bruno's default) or `body`.
    pub credentials_placement: String,
    /// Resource-owner username (password grant).
    pub username: String,
    /// Resource-owner password (password grant).
    pub password: String,
}

/// The auth that is sent, over borrowed (`&str`) or resolved (`String`) text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth<S> {
    None,
    Basic {
        user: S,
        pass: S,
    },
    Bearer {
        token: S,
    },
    ApiKey {
        name: S,
        value: S,
        location: ApiKeyLocation,
    },
    Cookie {
        cookies: S,
    },
    Jwt {
        secret: S,
        subject: S,
    },
    OAuth2 {
        access_token: S,
        /// See [`OAuth2Auth::grant`]; a non-browser grant fetches its
        /// token from `token_url` when sent.
        grant: S,
        token_url: S,
        client_id: S,
        client_secret: S,
        scopes: S,
        credentials_placement: S,
        username: S,
        password: S,
        expires_at: Option<u64>,
    },
    Digest {
        user: S,
        pass: S,
    },
    Ntlm {
        user: S,
        pass: S,
        domain: S,
    },
    AwsV4 {
        access_key_id: S,
        secret_access_key: S,
        session_token: S,
        service: S,
        region: S,
        profile_name: S,
    },
    OAuth1 {
        consumer_key: S,
        consumer_secret: S,
        access_token: S,
        access_token_secret: S,
        callback_url: S,
        verifier: S,
        signature_method: S,
        private_key: S,
        private_key_type: S,
        timestamp: S,
        nonce: S,
        version: S,
        realm: S,
        placement: S,
        include_body_hash: bool,
    },
}

impl<S> Auth<S> {
    /// The same auth with `f` applied to every text field, e.g. to expand
    /// `{{variables}}`.
    #[allow(clippy::too_many_lines)]
    pub fn map<T>(self, mut f: impl FnMut(S) -> T) -> Auth<T> {
        match self {
            Self::None => Auth::None,
            Self::Basic { user, pass } => Auth::Basic {
                user: f(user),
                pass: f(pass),
            },
            Self::Bearer { token } => Auth::Bearer { token: f(token) },
            Self::ApiKey {
                name,
                value,
                location,
            } => Auth::ApiKey {
                name: f(name),
                value: f(value),
                location,
            },
            Self::Cookie { cookies } => Auth::Cookie {
                cookies: f(cookies),
            },
            Self::Jwt { secret, subject } => Auth::Jwt {
                secret: f(secret),
                subject: f(subject),
            },
            Self::OAuth2 {
                access_token,
                grant,
                token_url,
                client_id,
                client_secret,
                scopes,
                credentials_placement,
                username,
                password,
                expires_at,
            } => Auth::OAuth2 {
                access_token: f(access_token),
                grant: f(grant),
                token_url: f(token_url),
                client_id: f(client_id),
                client_secret: f(client_secret),
                scopes: f(scopes),
                credentials_placement: f(credentials_placement),
                username: f(username),
                password: f(password),
                expires_at,
            },
            Self::Digest { user, pass } => Auth::Digest {
                user: f(user),
                pass: f(pass),
            },
            Self::Ntlm { user, pass, domain } => Auth::Ntlm {
                user: f(user),
                pass: f(pass),
                domain: f(domain),
            },
            Self::AwsV4 {
                access_key_id,
                secret_access_key,
                session_token,
                service,
                region,
                profile_name,
            } => Auth::AwsV4 {
                access_key_id: f(access_key_id),
                secret_access_key: f(secret_access_key),
                session_token: f(session_token),
                service: f(service),
                region: f(region),
                profile_name: f(profile_name),
            },
            Self::OAuth1 {
                consumer_key,
                consumer_secret,
                access_token,
                access_token_secret,
                callback_url,
                verifier,
                signature_method,
                private_key,
                private_key_type,
                timestamp,
                nonce,
                version,
                realm,
                placement,
                include_body_hash,
            } => Auth::OAuth1 {
                consumer_key: f(consumer_key),
                consumer_secret: f(consumer_secret),
                access_token: f(access_token),
                access_token_secret: f(access_token_secret),
                callback_url: f(callback_url),
                verifier: f(verifier),
                signature_method: f(signature_method),
                private_key: f(private_key),
                private_key_type: f(private_key_type),
                timestamp: f(timestamp),
                nonce: f(nonce),
                version: f(version),
                realm: f(realm),
                placement: f(placement),
                include_body_hash,
            },
        }
    }
}

impl Auth<String> {
    /// The header this auth sends, as `(name, value)`. Auth whose fields are
    /// empty sends none, rather than an empty `Bearer `; Basic auth with only
    /// a password (`curl -u :token`) still sends one. A query API key goes in
    /// the URL instead.
    pub fn header(&self) -> Option<(&str, String)> {
        Some(match self {
            Self::Bearer { token } if !token.is_empty() => {
                ("Authorization", format!("Bearer {token}"))
            }
            Self::Basic { user, pass } if !user.is_empty() || !pass.is_empty() => {
                let encoded = general_purpose::STANDARD.encode(format!("{user}:{pass}"));
                ("Authorization", format!("Basic {encoded}"))
            }
            Self::ApiKey {
                name,
                value,
                location: ApiKeyLocation::Header,
            } if !name.is_empty() && !value.is_empty() => (name.as_str(), value.clone()),
            Self::Cookie { cookies } if !cookies.is_empty() => ("Cookie", cookies.clone()),
            Self::Jwt { secret, subject } if !secret.is_empty() => (
                "Authorization",
                format!("Bearer {}", make_jwt(subject, secret)),
            ),
            Self::OAuth2 { access_token, .. } if !access_token.is_empty() => {
                ("Authorization", format!("Bearer {access_token}"))
            }
            _ => return None,
        })
    }
}

impl AuthSettings {
    /// The auth of the active scheme.
    pub fn effective(&self) -> Auth<&str> {
        match self.active {
            AuthKind::None => Auth::None,
            AuthKind::Basic => Auth::Basic {
                user: &self.basic.user,
                pass: &self.basic.pass,
            },
            AuthKind::Bearer => Auth::Bearer {
                token: &self.bearer.token,
            },
            AuthKind::ApiKey => Auth::ApiKey {
                name: &self.api_key.name,
                value: &self.api_key.value,
                location: self.api_key.location,
            },
            AuthKind::Cookie => Auth::Cookie {
                cookies: &self.cookie.cookies,
            },
            AuthKind::Jwt => Auth::Jwt {
                secret: &self.jwt.secret,
                subject: &self.jwt.subject,
            },
            AuthKind::OAuth2 => Auth::OAuth2 {
                access_token: &self.oauth2.access_token,
                grant: &self.oauth2.grant,
                token_url: &self.oauth2.token_url,
                client_id: &self.oauth2.client_id,
                client_secret: &self.oauth2.client_secret,
                scopes: &self.oauth2.scopes,
                credentials_placement: &self.oauth2.credentials_placement,
                username: &self.oauth2.username,
                password: &self.oauth2.password,
                expires_at: self.oauth2.expires_at,
            },
            AuthKind::Digest => Auth::Digest {
                user: &self.digest.user,
                pass: &self.digest.pass,
            },
            AuthKind::Ntlm => Auth::Ntlm {
                user: &self.ntlm.user,
                pass: &self.ntlm.pass,
                domain: &self.ntlm.domain,
            },
            AuthKind::AwsV4 => Auth::AwsV4 {
                access_key_id: &self.aws_v4.access_key_id,
                secret_access_key: &self.aws_v4.secret_access_key,
                session_token: &self.aws_v4.session_token,
                service: &self.aws_v4.service,
                region: &self.aws_v4.region,
                profile_name: &self.aws_v4.profile_name,
            },
            AuthKind::OAuth1 => Auth::OAuth1 {
                consumer_key: &self.oauth1.consumer_key,
                consumer_secret: &self.oauth1.consumer_secret,
                access_token: &self.oauth1.access_token,
                access_token_secret: &self.oauth1.access_token_secret,
                callback_url: &self.oauth1.callback_url,
                verifier: &self.oauth1.verifier,
                signature_method: &self.oauth1.signature_method,
                private_key: &self.oauth1.private_key,
                private_key_type: &self.oauth1.private_key_type,
                timestamp: &self.oauth1.timestamp,
                nonce: &self.oauth1.nonce,
                version: &self.oauth1.version,
                realm: &self.oauth1.realm,
                placement: &self.oauth1.placement,
                include_body_hash: self.oauth1.include_body_hash,
            },
        }
    }
}

impl SavedRequest {
    /// The auth of the active scheme; see [`AuthSettings::effective`].
    pub fn effective_auth(&self) -> Auth<&str> {
        match AuthKind::from(self.auth_type.clone()) {
            AuthKind::None => Auth::None,
            AuthKind::Basic => Auth::Basic {
                user: &self.basic_user,
                pass: &self.basic_pass,
            },
            AuthKind::Bearer => Auth::Bearer {
                token: &self.bearer_token,
            },
            AuthKind::ApiKey => Auth::ApiKey {
                name: &self.api_key_name,
                value: &self.api_key_value,
                location: self.api_key_location,
            },
            AuthKind::Cookie => Auth::Cookie {
                cookies: &self.cookie_string,
            },
            AuthKind::Jwt => Auth::Jwt {
                secret: &self.jwt_secret,
                subject: &self.jwt_subject,
            },
            AuthKind::OAuth2 => Auth::OAuth2 {
                access_token: &self.oauth_access_token,
                grant: &self.oauth_grant,
                token_url: &self.oauth_token_url,
                client_id: &self.oauth_client_id,
                client_secret: &self.oauth_client_secret,
                scopes: &self.oauth_scopes,
                credentials_placement: &self.oauth_credentials_placement,
                username: &self.oauth_username,
                password: &self.oauth_password,
                expires_at: self.oauth_expires_at,
            },
            AuthKind::Digest => Auth::Digest {
                user: &self.digest_user,
                pass: &self.digest_pass,
            },
            AuthKind::Ntlm => Auth::Ntlm {
                user: &self.ntlm_user,
                pass: &self.ntlm_pass,
                domain: &self.ntlm_domain,
            },
            AuthKind::AwsV4 => Auth::AwsV4 {
                access_key_id: &self.aws_access_key_id,
                secret_access_key: &self.aws_secret_access_key,
                session_token: &self.aws_session_token,
                service: &self.aws_service,
                region: &self.aws_region,
                profile_name: &self.aws_profile_name,
            },
            AuthKind::OAuth1 => Auth::OAuth1 {
                consumer_key: &self.oauth1_consumer_key,
                consumer_secret: &self.oauth1_consumer_secret,
                access_token: &self.oauth1_access_token,
                access_token_secret: &self.oauth1_access_token_secret,
                callback_url: &self.oauth1_callback_url,
                verifier: &self.oauth1_verifier,
                signature_method: &self.oauth1_signature_method,
                private_key: &self.oauth1_private_key,
                private_key_type: &self.oauth1_private_key_type,
                timestamp: &self.oauth1_timestamp,
                nonce: &self.oauth1_nonce,
                version: &self.oauth1_version,
                realm: &self.oauth1_realm,
                placement: &self.oauth1_placement,
                include_body_hash: self.oauth1_include_body_hash,
            },
        }
    }

    /// The body of the active kind; see [`BodySettings::effective`].
    pub fn effective_body(&self) -> Body<'_> {
        select_body(BodyParts {
            kind: BodyKind::from(self.body_type),
            text: &self.body,
            variables: &self.graphql_variables,
            form: &self.form_data_fields,
            file_path: &self.body_file_path,
            file_name: &self.body_file_name,
            file_mime: &self.body_file_mime,
            file_tus: self.body_file_tus,
            binary: &self.binary_body,
        })
    }
}

impl Default for AuthSettings {
    fn default() -> Self {
        Self {
            active: AuthKind::None,
            basic: BasicAuth::default(),
            bearer: BearerAuth::default(),
            api_key: ApiKeyAuth {
                name: String::new(),
                value: String::new(),
                location: ApiKeyLocation::Header,
            },
            cookie: CookieAuth::default(),
            jwt: JwtAuth::default(),
            oauth2: OAuth2Auth::default(),
            digest: DigestAuth::default(),
            ntlm: NtlmAuth::default(),
            aws_v4: AwsV4Auth::default(),
            oauth1: OAuth1Auth::default(),
        }
    }
}

impl From<BodyType> for BodyKind {
    fn from(kind: BodyType) -> Self {
        match kind {
            BodyType::None => Self::None,
            BodyType::FormData => Self::FormData,
            BodyType::UrlEncoded => Self::UrlEncoded,
            BodyType::Raw(kind) => Self::Raw(kind),
            BodyType::Binary => Self::Binary,
            BodyType::GraphQL => Self::GraphQl,
        }
    }
}

impl From<BodyKind> for BodyType {
    fn from(kind: BodyKind) -> Self {
        match kind {
            BodyKind::None => Self::None,
            BodyKind::FormData => Self::FormData,
            BodyKind::UrlEncoded => Self::UrlEncoded,
            BodyKind::Raw(kind) => Self::Raw(kind),
            BodyKind::Binary => Self::Binary,
            BodyKind::GraphQl => Self::GraphQL,
        }
    }
}

impl From<AuthType> for AuthKind {
    fn from(kind: AuthType) -> Self {
        match kind {
            AuthType::None => Self::None,
            AuthType::Basic => Self::Basic,
            AuthType::Bearer => Self::Bearer,
            AuthType::ApiKey => Self::ApiKey,
            AuthType::Cookie => Self::Cookie,
            AuthType::JwtUser => Self::Jwt,
            AuthType::OAuth2 => Self::OAuth2,
            AuthType::Digest => Self::Digest,
            AuthType::Ntlm => Self::Ntlm,
            AuthType::AwsV4 => Self::AwsV4,
            AuthType::OAuth1 => Self::OAuth1,
        }
    }
}

impl From<AuthKind> for AuthType {
    fn from(kind: AuthKind) -> Self {
        match kind {
            AuthKind::None => Self::None,
            AuthKind::Basic => Self::Basic,
            AuthKind::Bearer => Self::Bearer,
            AuthKind::ApiKey => Self::ApiKey,
            AuthKind::Cookie => Self::Cookie,
            AuthKind::Jwt => Self::JwtUser,
            AuthKind::OAuth2 => Self::OAuth2,
            AuthKind::Digest => Self::Digest,
            AuthKind::Ntlm => Self::Ntlm,
            AuthKind::AwsV4 => Self::AwsV4,
            AuthKind::OAuth1 => Self::OAuth1,
        }
    }
}

impl From<SavedRequest> for Request {
    // A flat field-by-field conversion: keeping the whole mapping in one
    // place is what makes a dropped or crossed field visible in review.
    #[allow(clippy::too_many_lines)]
    fn from(r: SavedRequest) -> Self {
        Self {
            id: r.id.into(),
            collection_id: r.collection_id.into(),
            group_id: r.group_id.map(Into::into),
            sort_order: r.sort_order,
            name: r.name,
            method: r.method,
            url: r.url,
            params: r.params,
            headers: r.headers,
            body: BodySettings {
                kind: r.body_type.into(),
                text: r.body,
                graphql_variables: r.graphql_variables,
                form: r.form_data_fields,
                file_path: r.body_file_path,
                file_name: r.body_file_name,
                file_mime: r.body_file_mime,
                file_tus: r.body_file_tus,
                binary: r.binary_body,
            },
            auth: AuthSettings {
                active: r.auth_type.into(),
                basic: BasicAuth {
                    user: r.basic_user,
                    pass: r.basic_pass,
                },
                bearer: BearerAuth {
                    token: r.bearer_token,
                },
                api_key: ApiKeyAuth {
                    name: r.api_key_name,
                    value: r.api_key_value,
                    location: r.api_key_location,
                },
                cookie: CookieAuth {
                    cookies: r.cookie_string,
                },
                jwt: JwtAuth {
                    secret: r.jwt_secret,
                    subject: r.jwt_subject,
                },
                oauth2: OAuth2Auth {
                    token_url: r.oauth_token_url,
                    auth_url: r.oauth_auth_url,
                    device_url: r.oauth_device_url,
                    revoke_url: r.oauth_revoke_url,
                    client_id: r.oauth_client_id,
                    client_secret: r.oauth_client_secret,
                    scopes: r.oauth_scopes,
                    access_token: r.oauth_access_token,
                    refresh_token: r.oauth_refresh_token,
                    expires_at: r.oauth_expires_at,
                    grant: r.oauth_grant,
                    credentials_placement: r.oauth_credentials_placement,
                    username: r.oauth_username,
                    password: r.oauth_password,
                },
                digest: DigestAuth {
                    user: r.digest_user,
                    pass: r.digest_pass,
                },
                ntlm: NtlmAuth {
                    user: r.ntlm_user,
                    pass: r.ntlm_pass,
                    domain: r.ntlm_domain,
                },
                aws_v4: AwsV4Auth {
                    access_key_id: r.aws_access_key_id,
                    secret_access_key: r.aws_secret_access_key,
                    session_token: r.aws_session_token,
                    service: r.aws_service,
                    region: r.aws_region,
                    profile_name: r.aws_profile_name,
                },
                oauth1: OAuth1Auth {
                    consumer_key: r.oauth1_consumer_key,
                    consumer_secret: r.oauth1_consumer_secret,
                    access_token: r.oauth1_access_token,
                    access_token_secret: r.oauth1_access_token_secret,
                    callback_url: r.oauth1_callback_url,
                    verifier: r.oauth1_verifier,
                    signature_method: r.oauth1_signature_method,
                    private_key: r.oauth1_private_key,
                    private_key_type: r.oauth1_private_key_type,
                    timestamp: r.oauth1_timestamp,
                    nonce: r.oauth1_nonce,
                    version: r.oauth1_version,
                    realm: r.oauth1_realm,
                    placement: r.oauth1_placement,
                    include_body_hash: r.oauth1_include_body_hash,
                },
            },
            script_cookies: r.cookies,
            scripts: Scripts {
                pre_request: r.pre_request_script,
                test: r.test_script,
            },
            timeout_ms: r.timeout_ms,
            examples: r.examples,
            assertions: r.assertions,
            docs: r.docs,
            description: r.description,
            tags: r.tags,
            network: r.network,
        }
    }
}

impl From<Request> for SavedRequest {
    fn from(r: Request) -> Self {
        let AuthSettings {
            active,
            basic,
            bearer,
            api_key,
            cookie,
            jwt,
            oauth2,
            digest,
            ntlm,
            aws_v4,
            oauth1,
        } = r.auth;
        Self {
            id: r.id.into(),
            collection_id: r.collection_id.into(),
            group_id: r.group_id.map(Into::into),
            sort_order: r.sort_order,
            name: r.name,
            method: r.method,
            url: r.url,
            headers: r.headers,
            params: r.params,
            body: r.body.text,
            body_type: r.body.kind.into(),
            graphql_variables: r.body.graphql_variables,
            auth_type: active.into(),
            bearer_token: bearer.token,
            basic_user: basic.user,
            basic_pass: basic.pass,
            api_key_name: api_key.name,
            api_key_value: api_key.value,
            api_key_location: api_key.location,
            form_data_fields: r.body.form,
            body_file_path: r.body.file_path,
            body_file_name: r.body.file_name,
            body_file_mime: r.body.file_mime,
            body_file_tus: r.body.file_tus,
            binary_body: r.body.binary,
            cookie_string: cookie.cookies,
            cookies: r.script_cookies,
            jwt_secret: jwt.secret,
            jwt_subject: jwt.subject,
            jwt_algo: JWT_ALGO.to_owned(),
            pre_request_script: r.scripts.pre_request,
            test_script: r.scripts.test,
            timeout_ms: r.timeout_ms,
            oauth_token_url: oauth2.token_url,
            oauth_auth_url: oauth2.auth_url,
            oauth_device_url: oauth2.device_url,
            oauth_revoke_url: oauth2.revoke_url,
            oauth_client_id: oauth2.client_id,
            oauth_client_secret: oauth2.client_secret,
            oauth_scopes: oauth2.scopes,
            oauth_access_token: oauth2.access_token,
            oauth_refresh_token: oauth2.refresh_token,
            oauth_expires_at: oauth2.expires_at,
            digest_user: digest.user,
            digest_pass: digest.pass,
            ntlm_user: ntlm.user,
            ntlm_pass: ntlm.pass,
            ntlm_domain: ntlm.domain,
            aws_access_key_id: aws_v4.access_key_id,
            aws_secret_access_key: aws_v4.secret_access_key,
            aws_session_token: aws_v4.session_token,
            aws_service: aws_v4.service,
            aws_region: aws_v4.region,
            aws_profile_name: aws_v4.profile_name,
            oauth1_consumer_key: oauth1.consumer_key,
            oauth1_consumer_secret: oauth1.consumer_secret,
            oauth1_access_token: oauth1.access_token,
            oauth1_access_token_secret: oauth1.access_token_secret,
            oauth1_callback_url: oauth1.callback_url,
            oauth1_verifier: oauth1.verifier,
            oauth1_signature_method: oauth1.signature_method,
            oauth1_private_key: oauth1.private_key,
            oauth1_private_key_type: oauth1.private_key_type,
            oauth1_timestamp: oauth1.timestamp,
            oauth1_nonce: oauth1.nonce,
            oauth1_version: oauth1.version,
            oauth1_realm: oauth1.realm,
            oauth1_placement: oauth1.placement,
            oauth_grant: oauth2.grant,
            oauth_credentials_placement: oauth2.credentials_placement,
            oauth_username: oauth2.username,
            oauth_password: oauth2.password,
            oauth1_include_body_hash: oauth1.include_body_hash,
            examples: r.examples,
            assertions: r.assertions,
            docs: r.docs,
            description: r.description,
            tags: r.tags,
            network: r.network,
        }
    }
}

/// [`SavedRequest`]'s serialized shape over borrowed data, so writing a
/// request copies nothing. Field names and order must match it exactly; the
/// golden tests hold them to it.
#[derive(Serialize)]
struct SavedRequestRef<'a> {
    id: &'a RequestId,
    collection_id: &'a CollectionId,
    group_id: &'a Option<GroupId>,
    sort_order: i64,
    name: &'a str,
    method: &'a HttpMethod,
    url: &'a str,
    headers: &'a [KeyValue],
    params: &'a [KeyValue],
    body: &'a str,
    body_type: BodyType,
    graphql_variables: &'a str,
    auth_type: AuthType,
    bearer_token: &'a str,
    basic_user: &'a str,
    basic_pass: &'a str,
    api_key_name: &'a str,
    api_key_value: &'a str,
    api_key_location: &'a ApiKeyLocation,
    form_data_fields: &'a [FormField],
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    body_file_path: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    body_file_name: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    body_file_mime: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    body_file_tus: bool,
    cookie_string: &'a str,
    cookies: &'a [KeyValue],
    jwt_secret: &'a str,
    jwt_subject: &'a str,
    jwt_algo: &'a str,
    pre_request_script: &'a str,
    test_script: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_token_url: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_auth_url: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_device_url: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_revoke_url: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_client_id: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_client_secret: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_scopes: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_access_token: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_refresh_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    oauth_expires_at: Option<u64>,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    digest_user: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    digest_pass: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    ntlm_user: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    ntlm_pass: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    ntlm_domain: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    aws_access_key_id: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    aws_secret_access_key: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    aws_session_token: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    aws_service: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    aws_region: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    aws_profile_name: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_consumer_key: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_consumer_secret: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_access_token: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_access_token_secret: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_callback_url: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_verifier: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_signature_method: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_private_key: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_private_key_type: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_timestamp: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_nonce: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_version: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_realm: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth1_placement: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_grant: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_credentials_placement: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_username: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    oauth_password: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    oauth1_include_body_hash: bool,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    examples: &'a [super::collection::RequestExample],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    assertions: &'a [super::collection::Assertion],
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    docs: &'a str,
    #[serde(skip_serializing_if = "str_ref_is_empty")]
    description: &'a str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    tags: &'a [String],
    #[serde(skip_serializing_if = "NetworkSettings::is_default")]
    network: &'a NetworkSettings,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn str_ref_is_empty(value: &&str) -> bool {
    value.is_empty()
}

impl Serialize for Request {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (auth, body) = (&self.auth, &self.body);
        SavedRequestRef {
            id: &self.id,
            collection_id: &self.collection_id,
            group_id: &self.group_id,
            sort_order: self.sort_order,
            name: &self.name,
            method: &self.method,
            url: &self.url,
            headers: &self.headers,
            params: &self.params,
            body: &body.text,
            body_type: body.kind.into(),
            graphql_variables: &body.graphql_variables,
            auth_type: auth.active.into(),
            bearer_token: &auth.bearer.token,
            basic_user: &auth.basic.user,
            basic_pass: &auth.basic.pass,
            api_key_name: &auth.api_key.name,
            api_key_value: &auth.api_key.value,
            api_key_location: &auth.api_key.location,
            form_data_fields: &body.form,
            body_file_path: &body.file_path,
            body_file_name: &body.file_name,
            body_file_mime: &body.file_mime,
            body_file_tus: body.file_tus,
            cookie_string: &auth.cookie.cookies,
            cookies: &self.script_cookies,
            jwt_secret: &auth.jwt.secret,
            jwt_subject: &auth.jwt.subject,
            jwt_algo: JWT_ALGO,
            pre_request_script: &self.scripts.pre_request,
            test_script: &self.scripts.test,
            timeout_ms: self.timeout_ms,
            oauth_token_url: &auth.oauth2.token_url,
            oauth_auth_url: &auth.oauth2.auth_url,
            oauth_device_url: &auth.oauth2.device_url,
            oauth_revoke_url: &auth.oauth2.revoke_url,
            oauth_client_id: &auth.oauth2.client_id,
            oauth_client_secret: &auth.oauth2.client_secret,
            oauth_scopes: &auth.oauth2.scopes,
            oauth_access_token: &auth.oauth2.access_token,
            oauth_refresh_token: &auth.oauth2.refresh_token,
            oauth_expires_at: auth.oauth2.expires_at,
            digest_user: &auth.digest.user,
            digest_pass: &auth.digest.pass,
            ntlm_user: &auth.ntlm.user,
            ntlm_pass: &auth.ntlm.pass,
            ntlm_domain: &auth.ntlm.domain,
            aws_access_key_id: &auth.aws_v4.access_key_id,
            aws_secret_access_key: &auth.aws_v4.secret_access_key,
            aws_session_token: &auth.aws_v4.session_token,
            aws_service: &auth.aws_v4.service,
            aws_region: &auth.aws_v4.region,
            aws_profile_name: &auth.aws_v4.profile_name,
            oauth1_consumer_key: &auth.oauth1.consumer_key,
            oauth1_consumer_secret: &auth.oauth1.consumer_secret,
            oauth1_access_token: &auth.oauth1.access_token,
            oauth1_access_token_secret: &auth.oauth1.access_token_secret,
            oauth1_callback_url: &auth.oauth1.callback_url,
            oauth1_verifier: &auth.oauth1.verifier,
            oauth1_signature_method: &auth.oauth1.signature_method,
            oauth1_private_key: &auth.oauth1.private_key,
            oauth1_private_key_type: &auth.oauth1.private_key_type,
            oauth1_timestamp: &auth.oauth1.timestamp,
            oauth1_nonce: &auth.oauth1.nonce,
            oauth1_version: &auth.oauth1.version,
            oauth1_realm: &auth.oauth1.realm,
            oauth1_placement: &auth.oauth1.placement,
            oauth_grant: &auth.oauth2.grant,
            oauth_credentials_placement: &auth.oauth2.credentials_placement,
            oauth_username: &auth.oauth2.username,
            oauth_password: &auth.oauth2.password,
            oauth1_include_body_hash: auth.oauth1.include_body_hash,
            examples: &self.examples,
            assertions: &self.assertions,
            docs: &self.docs,
            description: &self.description,
            tags: &self.tags,
            network: &self.network,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_scheme_filled() -> AuthSettings {
        AuthSettings {
            active: AuthKind::None,
            basic: BasicAuth {
                user: "u".into(),
                pass: "p".into(),
            },
            bearer: BearerAuth { token: "t".into() },
            api_key: ApiKeyAuth {
                name: "k".into(),
                value: "v".into(),
                location: ApiKeyLocation::Query,
            },
            cookie: CookieAuth {
                cookies: "c=1".into(),
            },
            jwt: JwtAuth {
                secret: "s".into(),
                subject: "sub".into(),
            },
            oauth2: OAuth2Auth {
                token_url: "https://idp/token".into(),
                auth_url: "https://idp/authorize".into(),
                device_url: "https://idp/device".into(),
                revoke_url: "https://idp/revoke".into(),
                client_id: "cid".into(),
                client_secret: "csecret".into(),
                scopes: "read write".into(),
                access_token: "atok".into(),
                refresh_token: "rtok".into(),
                expires_at: Some(1_800_000_000),
                grant: "client_credentials".into(),
                credentials_placement: "body".into(),
                username: "owner".into(),
                password: "ownerpass".into(),
            },
            digest: DigestAuth {
                user: "du".into(),
                pass: "dp".into(),
            },
            ntlm: NtlmAuth {
                user: "nu".into(),
                pass: "np".into(),
                domain: "CORP".into(),
            },
            aws_v4: AwsV4Auth {
                access_key_id: "AKID".into(),
                secret_access_key: "awssecret".into(),
                session_token: "awstoken".into(),
                service: "execute-api".into(),
                region: "eu-west-1".into(),
                profile_name: "work".into(),
            },
            oauth1: OAuth1Auth {
                consumer_key: "ck".into(),
                consumer_secret: "cs".into(),
                access_token: "o1tok".into(),
                access_token_secret: "o1secret".into(),
                callback_url: "https://app/cb".into(),
                verifier: "ver".into(),
                signature_method: "HMAC-SHA256".into(),
                private_key: "pk".into(),
                private_key_type: "text".into(),
                timestamp: "123".into(),
                nonce: "nn".into(),
                version: "1.0".into(),
                realm: "realm".into(),
                placement: "query".into(),
                include_body_hash: true,
            },
        }
    }

    #[test]
    fn effective_auth_is_exactly_the_active_scheme() {
        let mut auth = every_scheme_filled();
        let cases = [
            (AuthKind::None, Auth::None),
            (
                AuthKind::Basic,
                Auth::Basic {
                    user: "u",
                    pass: "p",
                },
            ),
            (AuthKind::Bearer, Auth::Bearer { token: "t" }),
            (
                AuthKind::ApiKey,
                Auth::ApiKey {
                    name: "k",
                    value: "v",
                    location: ApiKeyLocation::Query,
                },
            ),
            (AuthKind::Cookie, Auth::Cookie { cookies: "c=1" }),
            (
                AuthKind::Jwt,
                Auth::Jwt {
                    secret: "s",
                    subject: "sub",
                },
            ),
            (
                AuthKind::OAuth2,
                Auth::OAuth2 {
                    access_token: "atok",
                    grant: "client_credentials",
                    token_url: "https://idp/token",
                    client_id: "cid",
                    client_secret: "csecret",
                    scopes: "read write",
                    credentials_placement: "body",
                    username: "owner",
                    password: "ownerpass",
                    expires_at: Some(1_800_000_000),
                },
            ),
            (
                AuthKind::Digest,
                Auth::Digest {
                    user: "du",
                    pass: "dp",
                },
            ),
            (
                AuthKind::Ntlm,
                Auth::Ntlm {
                    user: "nu",
                    pass: "np",
                    domain: "CORP",
                },
            ),
            (
                AuthKind::AwsV4,
                Auth::AwsV4 {
                    access_key_id: "AKID",
                    secret_access_key: "awssecret",
                    session_token: "awstoken",
                    service: "execute-api",
                    region: "eu-west-1",
                    profile_name: "work",
                },
            ),
            (
                AuthKind::OAuth1,
                Auth::OAuth1 {
                    consumer_key: "ck",
                    consumer_secret: "cs",
                    access_token: "o1tok",
                    access_token_secret: "o1secret",
                    callback_url: "https://app/cb",
                    verifier: "ver",
                    signature_method: "HMAC-SHA256",
                    private_key: "pk",
                    private_key_type: "text",
                    timestamp: "123",
                    nonce: "nn",
                    version: "1.0",
                    realm: "realm",
                    placement: "query",
                    include_body_hash: true,
                },
            ),
        ];
        for (kind, expected) in cases {
            auth.active = kind;
            assert_eq!(auth.effective(), expected, "{kind:?}");
        }
    }

    #[test]
    fn basic_auth_with_only_a_password_sends_its_header() {
        let basic = |user: &str, pass: &str| {
            Auth::Basic {
                user: user.to_owned(),
                pass: pass.to_owned(),
            }
            .header()
            .map(|(name, value)| (name.to_owned(), value))
        };
        assert_eq!(
            basic("", "PAT"),
            Some(("Authorization".to_owned(), "Basic OlBBVA==".to_owned()))
        );
        assert_eq!(
            basic("bob", ""),
            Some(("Authorization".to_owned(), "Basic Ym9iOg==".to_owned()))
        );
        assert_eq!(basic("", ""), None);
    }

    #[test]
    fn effective_body_is_exactly_the_active_kind() {
        let mut body = BodySettings {
            kind: BodyKind::None,
            text: "{\"a\":1}".into(),
            graphql_variables: "{}".into(),
            form: Vec::new(),
            file_path: "/tmp/big.bin".into(),
            file_name: "big.bin".into(),
            file_mime: String::new(),
            file_tus: false,
            binary: BinaryBody::default(),
        };
        assert_eq!(body.effective(), Body::None, "text is present but not sent");
        body.kind = BodyKind::Raw(RawBodyType::Json);
        assert_eq!(
            body.effective(),
            Body::Raw {
                kind: RawBodyType::Json,
                text: "{\"a\":1}"
            }
        );
        body.kind = BodyKind::GraphQl;
        assert_eq!(
            body.effective(),
            Body::GraphQl {
                query: "{\"a\":1}",
                variables: "{}"
            }
        );
        body.kind = BodyKind::FormData;
        assert_eq!(body.effective(), Body::FormData(&[]));
        body.kind = BodyKind::Binary;
        assert_eq!(
            body.effective(),
            Body::Binary {
                path: "/tmp/big.bin",
                name: "big.bin",
                mime: "",
                tus: false,
                binary: &BinaryBody::default()
            }
        );
    }

    #[test]
    fn kinds_map_to_the_legacy_enums_and_back() {
        for kind in [
            AuthKind::None,
            AuthKind::Basic,
            AuthKind::Bearer,
            AuthKind::ApiKey,
            AuthKind::Cookie,
            AuthKind::Jwt,
            AuthKind::OAuth2,
            AuthKind::Digest,
            AuthKind::Ntlm,
            AuthKind::AwsV4,
            AuthKind::OAuth1,
        ] {
            assert_eq!(AuthKind::from(AuthType::from(kind)), kind);
        }
        for kind in [
            BodyKind::None,
            BodyKind::Raw(RawBodyType::Json),
            BodyKind::Raw(RawBodyType::Text),
            BodyKind::FormData,
            BodyKind::UrlEncoded,
            BodyKind::Binary,
            BodyKind::GraphQl,
        ] {
            assert_eq!(BodyKind::from(BodyType::from(kind)), kind);
        }
    }

    #[test]
    fn oauth_fields_are_absent_from_the_file_when_empty() {
        let saved = SavedRequest::new_in("c".into(), "r".into());
        let json = serde_json::to_string(&saved).unwrap();
        assert!(!json.contains("oauth_"), "{json}");

        let model: Request = saved.into();
        let json = serde_json::to_string(&model).unwrap();
        assert!(!json.contains("oauth_"), "{json}");
    }

    #[test]
    fn oauth2_settings_survive_saved_model_and_json_round_trips() {
        let mut saved = SavedRequest::new_in("c".into(), "r".into());
        saved.auth_type = AuthType::OAuth2;
        saved.oauth_token_url = "https://idp.example/token".into();
        saved.oauth_auth_url = "https://idp.example/authorize".into();
        saved.oauth_client_id = "cid".into();
        saved.oauth_client_secret = "csecret".into();
        saved.oauth_scopes = "read write".into();
        saved.oauth_access_token = "atok".into();
        saved.oauth_refresh_token = "rtok".into();
        saved.oauth_expires_at = Some(1_800_000_000);

        let json = serde_json::to_string(&saved).unwrap();
        for key in [
            "oauth_token_url",
            "oauth_auth_url",
            "oauth_client_id",
            "oauth_client_secret",
            "oauth_scopes",
            "oauth_access_token",
            "oauth_refresh_token",
            "oauth_expires_at",
        ] {
            assert!(json.contains(key), "{key} in {json}");
        }

        let back: SavedRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.auth_type, AuthType::OAuth2);
        assert_eq!(back.oauth_token_url, "https://idp.example/token");
        assert_eq!(back.oauth_auth_url, "https://idp.example/authorize");
        assert_eq!(back.oauth_client_id, "cid");
        assert_eq!(back.oauth_client_secret, "csecret");
        assert_eq!(back.oauth_scopes, "read write");
        assert_eq!(back.oauth_access_token, "atok");
        assert_eq!(back.oauth_refresh_token, "rtok");
        assert_eq!(back.oauth_expires_at, Some(1_800_000_000));

        let model = Request::from(back.clone());
        assert_eq!(model.auth.active, AuthKind::OAuth2);
        assert_eq!(
            model.auth.oauth2,
            OAuth2Auth {
                token_url: "https://idp.example/token".into(),
                auth_url: "https://idp.example/authorize".into(),
                client_id: "cid".into(),
                client_secret: "csecret".into(),
                scopes: "read write".into(),
                access_token: "atok".into(),
                refresh_token: "rtok".into(),
                expires_at: Some(1_800_000_000),
                ..OAuth2Auth::default()
            }
        );
        assert_eq!(
            model.auth.effective(),
            Auth::OAuth2 {
                access_token: "atok",
                grant: "",
                token_url: "https://idp.example/token",
                client_id: "cid",
                client_secret: "csecret",
                scopes: "read write",
                credentials_placement: "",
                username: "",
                password: "",
                expires_at: Some(1_800_000_000),
            }
        );

        // The borrowed (`SavedRequestRef`) serialization carries the new
        // fields too, and reads back through `SavedRequest`.
        let model_json = serde_json::to_string(&model).unwrap();
        assert!(
            model_json.contains(r#""oauth_refresh_token":"rtok""#),
            "{model_json}"
        );
        assert!(
            model_json.contains(r#""oauth_expires_at":1800000000"#),
            "{model_json}"
        );
        let reparsed: SavedRequest = serde_json::from_str(&model_json).unwrap();
        assert_eq!(reparsed.oauth_refresh_token, "rtok");
        assert_eq!(reparsed.oauth_expires_at, Some(1_800_000_000));

        let resaved = SavedRequest::from(model);
        assert_eq!(resaved.oauth_token_url, saved.oauth_token_url);
        assert_eq!(resaved.oauth_auth_url, saved.oauth_auth_url);
        assert_eq!(resaved.oauth_client_id, saved.oauth_client_id);
        assert_eq!(resaved.oauth_client_secret, saved.oauth_client_secret);
        assert_eq!(resaved.oauth_scopes, saved.oauth_scopes);
        assert_eq!(resaved.oauth_access_token, saved.oauth_access_token);
        assert_eq!(resaved.oauth_refresh_token, saved.oauth_refresh_token);
        assert_eq!(resaved.oauth_expires_at, saved.oauth_expires_at);
        assert_eq!(resaved.timeout_ms, back.timeout_ms);
    }

    #[test]
    fn oauth2_without_an_access_token_sends_no_header() {
        let mut auth = every_scheme_filled();
        auth.active = AuthKind::OAuth2;
        auth.oauth2.access_token.clear();
        assert_eq!(auth.effective().map(str::to_owned).header(), None);
        auth.oauth2.access_token = "atok".into();
        assert_eq!(
            auth.effective().map(str::to_owned).header(),
            Some(("Authorization", "Bearer atok".to_owned()))
        );
    }
}
