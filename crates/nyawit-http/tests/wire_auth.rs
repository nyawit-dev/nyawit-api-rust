//! Enterprise auth over the wire: Digest, NTLM, AWS `SigV4`, OAuth 1.0
//! and `OAuth2` client-credentials against local servers that verify
//! what the client sent (the signing math itself is held to the RFC
//! and AWS vectors in `nyawit-core`'s `auth_sign` tests).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose};
use nyawit_core::auth_sign;
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::request::{AuthType, HttpMethod};
use nyawit_core::domain::response::HttpResponse;
use nyawit_core::run::{Runner, SendOptions};
use nyawit_http::{ReqwestTransport, TlsOptions, build_client_with};

type Handler = Arc<dyn Fn(&Captured) -> Vec<u8> + Send + Sync>;
type CapturedList = Arc<Mutex<Vec<Captured>>>;

#[derive(Clone)]
struct Captured {
    head: String,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<String> {
        self.head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find_map(|(k, v)| {
                k.trim()
                    .eq_ignore_ascii_case(name)
                    .then(|| v.trim().to_owned())
            })
    }
    fn target(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or_default()
    }
    fn method(&self) -> &str {
        self.head.split(' ').next().unwrap_or_default()
    }
}

/// Serves `handler` for every request on one address, keep-alive
/// included, recording what arrived.
fn serve<F>(handler: F) -> (String, CapturedList)
where
    F: Fn(&Captured) -> Vec<u8> + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = captured.clone();
    let handler: Handler = Arc::new(handler);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let sink = sink.clone();
            let handler = handler.clone();
            thread::spawn(move || connection(stream, &sink, &handler));
        }
    });
    (url, captured)
}

fn connection(mut stream: TcpStream, sink: &CapturedList, handler: &Handler) {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let head_end = loop {
            if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
        let length = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
            })
            .unwrap_or(0);
        while raw.len() < head_end + length {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        }
        let captured = Captured {
            head,
            body: raw[head_end..head_end + length].to_vec(),
        };
        raw.drain(..head_end + length);
        sink.lock().unwrap().push(captured.clone());
        let response = handler(&captured);
        if stream.write_all(&response).is_err() {
            return;
        }
        if String::from_utf8_lossy(&response)
            .to_ascii_lowercase()
            .contains("connection: close")
        {
            return;
        }
    }
}

fn respond(status: &str, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}

fn request(url: String, auth: AuthType) -> SavedRequest {
    let mut req = SavedRequest::new_in(String::new(), "test".to_owned());
    req.method = HttpMethod::Get;
    req.url = url;
    req.auth_type = auth;
    req
}

async fn send(req: &SavedRequest, env: Option<&AppEnvironment>) -> HttpResponse {
    let transport = ReqwestTransport::new(build_client_with(&TlsOptions::default()).unwrap());
    let options = SendOptions {
        timeout: Duration::from_secs(5),
        ..SendOptions::default()
    };
    HttpResponse::from(
        Runner::new(transport, options)
            .execute(req.resolve(env))
            .await,
    )
}

#[tokio::test]
async fn digest_answers_the_challenge_with_variables_expanded() {
    let challenge = "Digest realm=\"testrealm@host.com\", qop=\"auth\", \
                     nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", \
                     opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"";
    let (url, captured) = serve(move |req| {
        if req.header("authorization").is_none() {
            respond("401 Unauthorized", &[("WWW-Authenticate", challenge)], "")
        } else {
            respond("200 OK", &[("Connection", "close")], "ok")
        }
    });
    let mut req = request(format!("{url}/dir/index.html"), AuthType::Digest);
    req.digest_user = "{{user}}".to_owned();
    req.digest_pass = "{{pass}}".to_owned();
    let env = AppEnvironment {
        id: "e".into(),
        name: "e".into(),
        variables: HashMap::from([
            ("user".to_owned(), "Mufasa".to_owned()),
            ("pass".to_owned(), "Circle Of Life".to_owned()),
        ]),
        is_active: true,
        var_meta: Default::default(),
        extends: None,
    };
    let response = send(&req, Some(&env)).await;
    assert_eq!(response.error, None);
    assert_eq!(response.status, 200);

    let captured = captured.lock().unwrap();
    assert_eq!(captured.len(), 2, "challenge then answer");
    let answer = captured[1].header("authorization").unwrap();
    // Recompute with the client's own cnonce: the RFC vector test
    // pins the math, this pins the wire flow and variable expansion.
    let cnonce = answer
        .split("cnonce=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .to_owned();
    let parsed = auth_sign::parse_digest_challenge(challenge).unwrap();
    let want = auth_sign::digest_authorization(
        "Mufasa",
        "Circle Of Life",
        "GET",
        "/dir/index.html",
        b"",
        &parsed,
        &cnonce,
        1,
    )
    .unwrap();
    assert_eq!(answer, want);
}

#[tokio::test]
async fn oauth2_client_credentials_fetches_then_sends_the_token() {
    let (url, captured) = serve(|req| {
        if req.target() == "/token" {
            respond(
                "200 OK",
                &[("Content-Type", "application/json")],
                "{\"access_token\":\"cc-token\",\"token_type\":\"Bearer\",\"expires_in\":3600}",
            )
        } else {
            respond("200 OK", &[("Connection", "close")], "ok")
        }
    });
    let mut req = request(format!("{url}/items"), AuthType::OAuth2);
    req.oauth_grant = "client_credentials".to_owned();
    req.oauth_token_url = format!("{url}/token");
    req.oauth_client_id = "cid".to_owned();
    req.oauth_client_secret = "csecret".to_owned();
    req.oauth_scopes = "read".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.error, None);
    assert_eq!(response.status, 200);

    let captured = captured.lock().unwrap();
    assert_eq!(captured.len(), 2, "token fetch then the request");
    let token_req = &captured[0];
    assert_eq!(token_req.method(), "POST");
    // Bruno's default: credentials in the Basic header.
    assert_eq!(
        token_req.header("authorization").as_deref(),
        Some("Basic Y2lkOmNzZWNyZXQ=")
    );
    let body = String::from_utf8_lossy(&token_req.body);
    assert!(body.contains("grant_type=client_credentials"), "{body}");
    assert!(body.contains("scope=read"), "{body}");
    assert_eq!(
        captured[1].header("authorization").as_deref(),
        Some("Bearer cc-token")
    );
}

#[tokio::test]
async fn oauth2_client_credentials_can_put_credentials_in_the_body() {
    let (url, captured) = serve(|req| {
        if req.target() == "/token" {
            respond(
                "200 OK",
                &[("Content-Type", "application/json")],
                "{\"access_token\":\"cc-token\"}",
            )
        } else {
            respond("200 OK", &[("Connection", "close")], "ok")
        }
    });
    let mut req = request(format!("{url}/items"), AuthType::OAuth2);
    req.oauth_grant = "client_credentials".to_owned();
    req.oauth_credentials_placement = "body".to_owned();
    req.oauth_token_url = format!("{url}/token");
    req.oauth_client_id = "cid".to_owned();
    req.oauth_client_secret = "csecret".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.status, 200);
    let captured = captured.lock().unwrap();
    assert!(captured[0].header("authorization").is_none());
    let body = String::from_utf8_lossy(&captured[0].body);
    assert!(body.contains("client_id=cid"), "{body}");
    assert!(body.contains("client_secret=csecret"), "{body}");
}

#[tokio::test]
async fn aws_sigv4_signs_the_request_it_sends() {
    let (url, captured) = serve(|_| respond("200 OK", &[("Connection", "close")], "ok"));
    let mut req = request(format!("{url}/items?b=2&a=1"), AuthType::AwsV4);
    req.aws_access_key_id = "AKIDEXAMPLE".to_owned();
    req.aws_secret_access_key = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_owned();
    req.aws_service = "execute-api".to_owned();
    req.aws_region = "eu-west-1".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.error, None);
    assert_eq!(response.status, 200);

    let captured = captured.lock().unwrap();
    let sent = &captured[0];
    let auth = sent.header("authorization").unwrap();
    let datetime = sent.header("x-amz-date").unwrap();
    assert!(
        auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"),
        "{auth}"
    );
    assert!(
        auth.contains("/eu-west-1/execute-api/aws4_request"),
        "{auth}"
    );
    assert!(auth.contains("SignedHeaders=host;x-amz-date"), "{auth}");
    // The server-side recomputation over what actually arrived.
    let host = sent.header("host").unwrap();
    let want = auth_sign::sigv4_headers(&auth_sign::SigV4Request {
        method: "GET",
        host: &host,
        path: "/items",
        query: &[
            ("b".to_owned(), "2".to_owned()),
            ("a".to_owned(), "1".to_owned()),
        ],
        headers: &[],
        payload_hash: &auth_sign::sha256_hex(b""),
        region: "eu-west-1",
        service: "execute-api",
        access_key_id: "AKIDEXAMPLE",
        secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        session_token: "",
        datetime: &datetime,
    });
    assert_eq!(auth, want[0].1);
}

#[tokio::test]
async fn oauth1_signs_in_the_header() {
    let (url, captured) = serve(|_| respond("200 OK", &[("Connection", "close")], "ok"));
    let mut req = request(format!("{url}/items?x=1"), AuthType::OAuth1);
    req.oauth1_consumer_key = "ck".to_owned();
    req.oauth1_consumer_secret = "cs".to_owned();
    req.oauth1_access_token = "tok".to_owned();
    req.oauth1_access_token_secret = "ts".to_owned();
    req.oauth1_timestamp = "1318622958".to_owned();
    req.oauth1_nonce = "fixednonce".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.status, 200);

    let captured = captured.lock().unwrap();
    let auth = captured[0].header("authorization").unwrap();
    assert!(auth.starts_with("OAuth "), "{auth}");
    assert!(auth.contains("oauth_consumer_key=\"ck\""), "{auth}");
    assert!(
        auth.contains("oauth_signature_method=\"HMAC-SHA1\""),
        "{auth}"
    );
    let want = auth_sign::oauth1_signed_params(&auth_sign::OAuth1Request {
        method: "GET",
        base_url: &format!("{url}/items"),
        query: &[("x".to_owned(), "1".to_owned())],
        form: &[],
        consumer_key: "ck",
        consumer_secret: "cs",
        access_token: "tok",
        access_token_secret: "ts",
        callback_url: "",
        verifier: "",
        signature_method: "HMAC-SHA1",
        timestamp: "1318622958",
        nonce: "fixednonce",
        version: "",
        realm: "",
        body_hash: None,
    })
    .unwrap();
    assert_eq!(auth, auth_sign::oauth1_header(&want, ""));
}

#[tokio::test]
async fn ntlm_runs_the_handshake() {
    // A Type 2 challenge as a server writes it.
    let target_info: Vec<u8> =
        [2, 0, 8, 0, b'C', 0, b'O', 0, b'R', 0, b'P', 0, 0, 0, 0, 0].to_vec();
    let mut type2 = Vec::new();
    type2.extend_from_slice(b"NTLMSSP\0");
    type2.extend_from_slice(&2u32.to_le_bytes());
    let buffer = |msg: &mut Vec<u8>, len: usize, offset: usize| {
        let len = u16::try_from(len).unwrap();
        msg.extend_from_slice(&len.to_le_bytes());
        msg.extend_from_slice(&len.to_le_bytes());
        msg.extend_from_slice(&u32::try_from(offset).unwrap().to_le_bytes());
    };
    buffer(&mut type2, 0, 56);
    type2.extend_from_slice(&0x0288_8205u32.to_le_bytes());
    type2.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    type2.extend_from_slice(&[0; 8]);
    buffer(&mut type2, target_info.len(), 56);
    type2.extend_from_slice(&[0x0a, 0, 0, 0, 0, 0, 0, 0x0f]);
    type2.extend_from_slice(&target_info);
    let challenge = format!("NTLM {}", general_purpose::STANDARD.encode(&type2));

    let (url, captured) = serve(move |req| {
        let auth = req.header("authorization").unwrap_or_default();
        let decoded = auth
            .strip_prefix("NTLM ")
            .and_then(|t| general_purpose::STANDARD.decode(t).ok())
            .unwrap_or_default();
        let kind = if decoded.len() >= 12 {
            u32::from_le_bytes([decoded[8], decoded[9], decoded[10], decoded[11]])
        } else {
            0
        };
        if kind == 3 {
            respond("200 OK", &[("Connection", "close")], "ok")
        } else {
            respond("401 Unauthorized", &[("WWW-Authenticate", &challenge)], "")
        }
    });
    let mut req = request(format!("{url}/secure"), AuthType::Ntlm);
    req.ntlm_user = "User".to_owned();
    req.ntlm_pass = "Password".to_owned();
    req.ntlm_domain = "Domain".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.error, None);
    assert_eq!(response.status, 200);

    let captured = captured.lock().unwrap();
    assert_eq!(captured.len(), 2, "Type 1 then Type 3");
    let type3 = general_purpose::STANDARD
        .decode(
            captured[1]
                .header("authorization")
                .unwrap()
                .strip_prefix("NTLM ")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(&type3[..8], b"NTLMSSP\0");
    // User and domain buffers read back as UTF-16LE.
    let buf = |at: usize| {
        let len = u16::from_le_bytes([type3[at], type3[at + 1]]) as usize;
        let offset =
            u32::from_le_bytes([type3[at + 4], type3[at + 5], type3[at + 6], type3[at + 7]])
                as usize;
        type3[offset..offset + len].to_vec()
    };
    let utf16 = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    assert_eq!(buf(36), utf16("User"));
    assert_eq!(buf(28), utf16("Domain"));
    // The NT response carries the target info the server sent.
    let nt = buf(20);
    assert!(
        nt.windows(target_info.len()).any(|w| w == target_info),
        "target info echoed in the blob"
    );
}

#[tokio::test]
async fn digest_reanswers_after_a_same_origin_redirect() {
    let challenge = "Digest realm=\"t\", qop=\"auth\", nonce=\"abc123\"";
    let (url, captured) = serve(move |req| match req.target() {
        "/old" => respond("302 Found", &[("Location", "/digest")], ""),
        _ if req.header("authorization").is_none() => {
            respond("401 Unauthorized", &[("WWW-Authenticate", challenge)], "")
        }
        _ => respond("200 OK", &[("Connection", "close")], "ok"),
    });
    let mut req = request(format!("{url}/old"), AuthType::Digest);
    req.digest_user = "Mufasa".to_owned();
    req.digest_pass = "Circle Of Life".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.status, 200);
    let captured = captured.lock().unwrap();
    assert_eq!(captured.len(), 3, "redirect, challenge, answer");
    let answer = captured[2].header("authorization").unwrap();
    assert!(answer.contains("uri=\"/digest\""), "{answer}");
}

#[tokio::test]
async fn digest_credentials_do_not_answer_another_origin() {
    let challenge = "Digest realm=\"t\", qop=\"auth\", nonce=\"abc123\"";
    let (other, other_captured) = serve(move |req| {
        if req.header("authorization").is_none() {
            respond("401 Unauthorized", &[("WWW-Authenticate", challenge)], "")
        } else {
            respond("200 OK", &[("Connection", "close")], "ok")
        }
    });
    let location = format!("{other}/digest");
    let (url, _captured) = serve(move |_| respond("302 Found", &[("Location", &location)], ""));
    let mut req = request(format!("{url}/old"), AuthType::Digest);
    req.digest_user = "Mufasa".to_owned();
    req.digest_pass = "Circle Of Life".to_owned();
    let response = send(&req, None).await;
    assert_eq!(response.status, 401, "the other origin's challenge stands");
    assert_eq!(other_captured.lock().unwrap().len(), 1);
}
