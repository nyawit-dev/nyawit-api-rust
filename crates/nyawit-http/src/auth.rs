use nyawit_core::domain::model::Auth;
use reqwest::header::{HeaderName, HeaderValue};

use crate::error::SendError;

/// The header `auth` adds, as [`Auth::header`] spells it.
pub(crate) fn auth_header(
    auth: &Auth<String>,
) -> Result<Option<(HeaderName, HeaderValue)>, SendError> {
    let Some((name, value)) = auth.header() else {
        return Ok(None);
    };
    let name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| SendError::ApiKeyHeader(name.to_owned()))?;
    match HeaderValue::try_from(value) {
        Ok(value) => Ok(Some((name, value))),
        Err(_) => Err(SendError::HeaderValue(name.as_str().to_owned())),
    }
}

/// Resolve auth headers (including pre-request signing schemes like AWS `SigV4`,
/// OAuth 1.0 header placement, and NTLM Type 1, plus Bearer/Basic/ApiKey/Cookie/
/// JWT/OAuth2) for a WebSocket or SSE handshake URL. Non-HTTP schemes (`ws://`,
/// `wss://`, `sse://`, `sses://`) are mapped to `http://`/`https://` while
/// constructing the signing request.
pub fn handshake_auth_headers(
    method: &str,
    raw_url: &str,
    user_headers: &[(String, String)],
    auth: &Auth<String>,
) -> Result<Vec<(String, String)>, String> {
    let mut out = user_headers.to_vec();
    if let Some((name, value)) = auth_header(auth).map_err(|e| e.to_string())? {
        let name_str = name.as_str().to_owned();
        let value_str = value
            .to_str()
            .map_err(|_| SendError::HeaderValue(name_str.clone()).to_string())?
            .to_owned();
        out.retain(|(k, _)| !k.eq_ignore_ascii_case(&name_str));
        out.push((name_str, value_str));
        return Ok(out);
    }

    let http_url = if let Some(rest) = raw_url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = raw_url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if let Some(rest) = raw_url.strip_prefix("sses://") {
        format!("https://{rest}")
    } else if let Some(rest) = raw_url.strip_prefix("sse://") {
        format!("http://{rest}")
    } else {
        raw_url.to_owned()
    };
    let Ok(parsed) = reqwest::Url::parse(&http_url) else {
        return Ok(out);
    };
    let http_method =
        reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = reqwest::Request::new(http_method, parsed);
    for (k, v) in user_headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::try_from(v.as_str()),
        ) {
            req.headers_mut().insert(name, val);
        }
    }
    let before: std::collections::HashSet<String> = req
        .headers()
        .keys()
        .map(|k| k.as_str().to_ascii_lowercase())
        .collect();
    apply_signing(&mut req, auth).map_err(|e| e.to_string())?;
    for (name, value) in req.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if !before.contains(&lower)
            && let Ok(val) = value.to_str()
        {
            out.retain(|(k, _)| !k.eq_ignore_ascii_case(name.as_str()));
            out.push((name.as_str().to_owned(), val.to_owned()));
        }
    }
    Ok(out)
}

/// Signs `request` in place for the schemes that sign before sending
/// (AWS `SigV4`, OAuth 1.0) and opens the NTLM handshake with its Type 1
/// message. Digest waits for the server's challenge; every other
/// scheme already sent its header in [`auth_header`].
pub(crate) fn apply_signing(
    request: &mut reqwest::Request,
    auth: &Auth<String>,
) -> Result<(), SendError> {
    match auth {
        Auth::AwsV4 {
            access_key_id,
            secret_access_key,
            session_token,
            service,
            region,
            profile_name,
        } => sign_aws_v4(
            request,
            access_key_id,
            secret_access_key,
            session_token,
            service,
            region,
            profile_name,
        ),
        Auth::OAuth1 { .. } => sign_oauth1(request, auth),
        Auth::Ntlm { domain, .. } => {
            let header = format!("NTLM {}", nyawit_core::auth_sign::ntlm_type1(domain, ""));
            set_header(request, "Authorization", &header)?;
            // The handshake is one connection's conversation.
            set_header(request, "Connection", "keep-alive")
        }
        _ => Ok(()),
    }
}

/// Re-signs `request` after a same-origin redirect: the signature and
/// any challenge answer covered the old URL, so they come off and the
/// scheme signs (or, for Digest/NTLM, waits to answer) afresh.
pub(crate) fn resign_after_redirect(
    request: &mut reqwest::Request,
    auth: &Auth<String>,
) -> Result<(), SendError> {
    let headers = request.headers_mut();
    headers.remove(reqwest::header::AUTHORIZATION);
    headers.remove("x-amz-date");
    headers.remove("x-amz-security-token");
    if let Auth::OAuth1 { placement, .. } = auth
        && placement.trim().eq_ignore_ascii_case("body")
        && let Some(bytes) = request.body().and_then(|b| b.as_bytes())
    {
        // The old signature rides in the form body; take its pairs out
        // so the fresh signing joins a clean body.
        let kept: Vec<&str> = std::str::from_utf8(bytes)
            .unwrap_or_default()
            .split('&')
            .filter(|pair| !pair.starts_with("oauth_"))
            .collect();
        *request.body_mut() = Some(kept.join("&").into());
    }
    apply_signing(request, auth)
}

fn set_header(
    request: &mut reqwest::Request,
    name: &'static str,
    value: &str,
) -> Result<(), SendError> {
    let value = HeaderValue::try_from(value)
        .map_err(|_| SendError::HeaderValue(name.to_ascii_lowercase()))?;
    let name = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| SendError::HeaderName(name.to_owned()))?;
    request.headers_mut().insert(name, value);
    Ok(())
}

fn now_seconds() -> u64 {
    u64::try_from(nyawit_core::time::now_millis() / 1000).unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn sign_aws_v4(
    request: &mut reqwest::Request,
    access_key_id: &str,
    secret_access_key: &str,
    session_token: &str,
    service: &str,
    region: &str,
    profile_name: &str,
) -> Result<(), SendError> {
    let (mut key, mut secret, mut token) = (
        access_key_id.to_owned(),
        secret_access_key.to_owned(),
        session_token.to_owned(),
    );
    if !profile_name.trim().is_empty() {
        // Bruno resolves the profile over whatever is typed.
        match aws_profile(profile_name.trim()) {
            Some((k, s, t)) => {
                key = k;
                secret = s;
                if !t.is_empty() {
                    token = t;
                }
            }
            None if key.is_empty() || secret.is_empty() => {
                return Err(SendError::Auth(format!(
                    "AWS profile \"{}\" was not found in the credentials file",
                    profile_name.trim()
                )));
            }
            None => {}
        }
    }
    if key.trim().is_empty() || secret.trim().is_empty() {
        return Err(SendError::Auth(
            "AWS Signature v4 needs an access key id and a secret access key".to_owned(),
        ));
    }
    let url = request.url().clone();
    let host = match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        _ => String::new(),
    };
    let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(content_type) = request.headers().get(reqwest::header::CONTENT_TYPE)
        && let Ok(value) = content_type.to_str()
    {
        headers.push(("content-type".to_owned(), value.to_owned()));
    }
    let payload_hash = match request.body() {
        None => nyawit_core::auth_sign::sha256_hex(b""),
        Some(body) => match body.as_bytes() {
            Some(bytes) => nyawit_core::auth_sign::sha256_hex(bytes),
            None => "UNSIGNED-PAYLOAD".to_owned(),
        },
    };
    let region = if region.trim().is_empty() {
        "us-east-1"
    } else {
        region.trim()
    };
    let service_owned;
    let service = if service.trim().is_empty() {
        service_owned = guess_service(&host);
        &service_owned
    } else {
        service.trim()
    };
    let datetime = nyawit_core::auth_sign::amz_datetime(now_seconds());
    let signed = nyawit_core::auth_sign::sigv4_headers(&nyawit_core::auth_sign::SigV4Request {
        method: request.method().as_str(),
        host: &host,
        path: url.path(),
        query: &query,
        headers: &headers,
        payload_hash: &payload_hash,
        region,
        service,
        access_key_id: &key,
        secret_access_key: &secret,
        session_token: &token,
        datetime: &datetime,
    });
    for (name, value) in signed {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| SendError::HeaderName(name.clone()))?;
        let value = HeaderValue::try_from(value)
            .map_err(|_| SendError::HeaderValue(name.as_str().to_owned()))?;
        request.headers_mut().insert(name, value);
    }
    Ok(())
}

/// The service Bruno's signer derives from the host when none is typed:
/// `execute-api` for API Gateway hosts, else the first host label.
fn guess_service(host: &str) -> String {
    let host = host.split(':').next().unwrap_or_default();
    if host.contains(".execute-api.") {
        return "execute-api".to_owned();
    }
    host.split('.').next().unwrap_or_default().to_owned()
}

/// `(access_key_id, secret, session_token)` for `profile` in the AWS
/// credentials file (`$AWS_SHARED_CREDENTIALS_FILE` or
/// `~/.aws/credentials`), as Bruno reads it through the AWS SDK.
fn aws_profile(profile: &str) -> Option<(String, String, String)> {
    let path = std::env::var_os("AWS_SHARED_CREDENTIALS_FILE")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| std::path::PathBuf::from(home).join(".aws/credentials"))
        })?;
    let text = std::fs::read_to_string(path).ok()?;
    parse_aws_profile(&text, profile)
}

fn parse_aws_profile(text: &str, profile: &str) -> Option<(String, String, String)> {
    let mut in_profile = false;
    let (mut key, mut secret, mut token) = (String::new(), String::new(), String::new());
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_profile = line
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .trim_start_matches("profile ")
                .trim()
                == profile;
            continue;
        }
        if !in_profile {
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            match name.trim() {
                "aws_access_key_id" => value.trim().clone_into(&mut key),
                "aws_secret_access_key" => value.trim().clone_into(&mut secret),
                "aws_session_token" => value.trim().clone_into(&mut token),
                _ => {}
            }
        }
    }
    (!key.is_empty() && !secret.is_empty()).then_some((key, secret, token))
}

#[allow(clippy::too_many_lines)]
fn sign_oauth1(request: &mut reqwest::Request, auth: &Auth<String>) -> Result<(), SendError> {
    let Auth::OAuth1 {
        consumer_key,
        consumer_secret,
        access_token,
        access_token_secret,
        callback_url,
        verifier,
        signature_method,
        timestamp,
        nonce,
        version,
        realm,
        placement,
        include_body_hash,
        ..
    } = auth
    else {
        return Ok(());
    };
    let url = request.url().clone();
    let base_url = format!(
        "{}://{}{}",
        url.scheme(),
        match (url.host_str(), url.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.to_owned(),
            _ => String::new(),
        },
        url.path()
    );
    let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let content_type = request
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let is_form = content_type.split(';').next().is_some_and(|t| {
        t.trim()
            .eq_ignore_ascii_case("application/x-www-form-urlencoded")
    });
    let body_bytes: Vec<u8> = request
        .body()
        .and_then(|b| b.as_bytes())
        .map_or_default(<[u8]>::to_vec);
    let form: Vec<(String, String)> = if is_form {
        form_pairs(&body_bytes)
    } else {
        Vec::new()
    };
    let method = if signature_method.is_empty() {
        "HMAC-SHA1"
    } else {
        signature_method.as_str()
    };
    let body_hash = (*include_body_hash && !is_form)
        .then(|| nyawit_core::auth_sign::oauth1_body_hash(&body_bytes, method));
    let timestamp_owned;
    let timestamp = if timestamp.trim().is_empty() {
        timestamp_owned = now_seconds().to_string();
        &timestamp_owned
    } else {
        timestamp.trim()
    };
    let nonce_owned;
    let nonce = if nonce.trim().is_empty() {
        nonce_owned = nyawit_core::auth_sign::hex(&nyawit_core::oauth::random_bytes()[..16]);
        &nonce_owned
    } else {
        nonce.trim()
    };
    let params =
        nyawit_core::auth_sign::oauth1_signed_params(&nyawit_core::auth_sign::OAuth1Request {
            method: request.method().as_str(),
            base_url: &base_url,
            query: &query,
            form: &form,
            consumer_key,
            consumer_secret,
            access_token,
            access_token_secret,
            callback_url,
            verifier,
            signature_method: method,
            timestamp,
            nonce,
            version,
            realm,
            body_hash,
        })
        .map_err(SendError::Auth)?;
    match placement.trim().to_ascii_lowercase().as_str() {
        "query" => {
            let mut url = request.url().clone();
            {
                let mut pairs = url.query_pairs_mut();
                for (key, value) in &params {
                    pairs.append_pair(key, value);
                }
            }
            *request.url_mut() = url;
        }
        "body" => {
            // Bruno: the parameters join (or become) the form body.
            let mut pairs = if is_form { form } else { Vec::new() };
            pairs.extend(params);
            let encoded = pairs
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}={}",
                        nyawit_core::url::percent_encode(k),
                        nyawit_core::url::percent_encode(v)
                    )
                })
                .collect::<Vec<_>>()
                .join("&");
            *request.body_mut() = Some(encoded.into());
            set_header(request, "Content-Type", "application/x-www-form-urlencoded")?;
        }
        _ => {
            let header = nyawit_core::auth_sign::oauth1_header(&params, realm);
            set_header(request, "Authorization", &header)?;
        }
    }
    Ok(())
}

/// Decoded pairs of a form-urlencoded body.
fn form_pairs(body: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(body);
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (
                nyawit_core::url::decode_query_component(key),
                nyawit_core::url::decode_query_component(value),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use nyawit_core::domain::collection::SavedRequest;
    use nyawit_core::domain::environment::AppEnvironment;
    use nyawit_core::domain::request::AuthType;

    use super::*;

    fn env_with(vars: &[(&str, &str)]) -> AppEnvironment {
        AppEnvironment {
            id: "test".to_owned(),
            name: "test".to_owned(),
            variables: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }
    }

    #[test]
    fn auth_fields_take_environment_variables() {
        let env = env_with(&[
            ("token", "abc"),
            ("user", "bob"),
            ("pass", "pw"),
            ("sid", "s1"),
        ]);
        let mut req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        let header = |req: &SavedRequest| {
            auth_header(&req.resolve(Some(&env)).auth)
                .unwrap()
                .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_owned()))
        };

        req.auth_type = AuthType::Bearer;
        req.bearer_token = "{{token}}".to_owned();
        assert_eq!(
            header(&req),
            Some(("authorization".to_owned(), "Bearer abc".to_owned()))
        );

        req.auth_type = AuthType::Basic;
        req.basic_user = "{{user}}".to_owned();
        req.basic_pass = "{{pass}}".to_owned();
        assert_eq!(
            header(&req),
            Some(("authorization".to_owned(), "Basic Ym9iOnB3".to_owned()))
        );

        req.auth_type = AuthType::Cookie;
        req.cookie_string = "sid={{sid}}".to_owned();
        assert_eq!(
            header(&req),
            Some(("cookie".to_owned(), "sid=s1".to_owned()))
        );

        req.auth_type = AuthType::Bearer;
        req.bearer_token = "{{missing}}".to_owned();
        let empty = env_with(&[("missing", "")]);
        assert!(
            auth_header(&req.resolve(Some(&empty)).auth)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_oauth2_access_token_is_sent_as_a_bearer_token() {
        let mut req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        req.auth_type = AuthType::OAuth2;
        assert!(auth_header(&req.resolve(None).auth).unwrap().is_none());
        req.oauth_access_token = "{{token}}".to_owned();
        let env = env_with(&[("token", "abc")]);
        let (name, value) = auth_header(&req.resolve(Some(&env)).auth).unwrap().unwrap();
        assert_eq!(
            (name.as_str(), value.to_str().unwrap()),
            ("authorization", "Bearer abc")
        );
    }

    #[test]
    fn an_api_key_without_a_value_sends_no_header() {
        let mut req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        req.auth_type = AuthType::ApiKey;
        req.api_key_name = "X-Api-Key".to_owned();
        assert!(auth_header(&req.resolve(None).auth).unwrap().is_none());
        req.api_key_value = "k".to_owned();
        assert!(auth_header(&req.resolve(None).auth).unwrap().is_some());
    }

    #[test]
    fn basic_auth_with_an_empty_user_is_sent() {
        let mut req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        req.auth_type = AuthType::Basic;
        req.basic_pass = "PAT".to_owned();
        let (name, value) = auth_header(&req.resolve(None).auth).unwrap().unwrap();
        assert_eq!(
            (name.as_str(), value.to_str().unwrap()),
            ("authorization", "Basic OlBBVA==")
        );
    }

    #[test]
    fn a_bad_auth_value_names_the_header_not_the_secret() {
        let mut req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        req.auth_type = AuthType::Bearer;
        req.bearer_token = "secret\nvalue".to_owned();
        let err = auth_header(&req.resolve(None).auth)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "Invalid value for header authorization");
    }

    #[test]
    fn handshake_auth_headers_covers_bearer_oauth2_and_aws_v4() {
        let mut bearer_req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        bearer_req.auth_type = AuthType::Bearer;
        bearer_req.bearer_token = "tok".to_owned();
        let out = handshake_auth_headers(
            "GET",
            "wss://example.com/ws",
            &[],
            &bearer_req.resolve(None).auth,
        )
        .unwrap();
        assert!(
            out.iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Bearer tok")
        );

        let mut oauth_req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        oauth_req.auth_type = AuthType::OAuth2;
        oauth_req.oauth_access_token = "oatok".to_owned();
        let out = handshake_auth_headers(
            "GET",
            "sse://example.com/events",
            &[],
            &oauth_req.resolve(None).auth,
        )
        .unwrap();
        assert!(
            out.iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Bearer oatok")
        );

        let mut aws_req = SavedRequest::new_in("c".to_owned(), "r".to_owned());
        aws_req.auth_type = AuthType::AwsV4;
        aws_req.aws_access_key_id = "AKIAEXAMPLE".to_owned();
        aws_req.aws_secret_access_key = "secret".to_owned();
        aws_req.aws_region = "us-east-1".to_owned();
        aws_req.aws_service = "execute-api".to_owned();
        let out = handshake_auth_headers(
            "GET",
            "wss://abc.execute-api.us-east-1.amazonaws.com/dev",
            &[],
            &aws_req.resolve(None).auth,
        )
        .unwrap();
        assert!(
            out.iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization")
                    && v.starts_with("AWS4-HMAC-SHA256"))
        );
        assert!(
            out.iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("x-amz-date"))
        );
    }
}
