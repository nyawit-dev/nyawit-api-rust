//! End to end against a local HTTP server: a JavaScript pre-request
//! script changes the request that goes out, `bru.sendRequest` reaches the
//! same server, and the test script plus declarative assertions judge the
//! response — the whole Bruno scripting loop in one run.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use nyawit_core::domain::collection::{Assertion, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::model::{Request, Scripts};
use nyawit_core::domain::request::{BodyType, HttpMethod, RawBodyType};
use nyawit_core::run::{Runner, SendOptions};
use nyawit_core::script::VarScopes;
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};
use nyawit_script::Engine;

/// An echo server on an ephemeral port: answers every request with the
/// JSON body it received, plus the `x-from-script` header it saw.
fn echo_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                // Read the head, then the body its Content-Length names.
                let mut body_at = None;
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if body_at.is_none() {
                        body_at = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                    }
                    if let Some(at) = body_at {
                        let head = String::from_utf8_lossy(&raw[..at]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= at + length {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let header = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("x-from-script")
                            .then(|| value.trim().to_owned())
                    })
                    .unwrap_or_default();
                let mut value: serde_json::Value =
                    serde_json::from_str(body).unwrap_or_else(|_| serde_json::json!({}));
                value["seenHeader"] = serde_json::json!(header);
                let out = value.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test(flavor = "current_thread")]
async fn scripts_change_the_request_and_assertions_judge_the_response() {
    let base = echo_server();
    let mut saved = SavedRequest::new_in("c".into(), "Echo".into());
    saved.method = HttpMethod::Post;
    saved.url = format!("{base}/echo");
    saved.body_type = BodyType::Raw(RawBodyType::Json);
    saved.body = "{\"a\": 1}".into();
    saved.pre_request_script = format!(
        "const ping = await bru.sendRequest({{ url: '{base}/ping', method: 'POST', data: {{ via: 'sendRequest' }} }});\n\
         bru.setVar('pingVia', ping.data.via);\n\
         req.setHeader('X-From-Script', bru.getEnvVar('token'));\n\
         req.setBody({{ a: 2, coll: bru.getCollectionVar('coll'), via: bru.getVar('pingVia') }});\n\
         console.log('pre-request ran');"
    );
    saved.test_script = "test('echoed', () => {\n\
            expect(res.status).to.equal(200);\n\
            expect(res.body.a).to.eql(2);\n\
            expect(res.body.seenHeader).to.equal('env-token');\n\
            expect(res.body.via).to.equal('sendRequest');\n\
        });\n\
        bru.setEnvVar('saved', String(res.body.a));"
        .into();
    saved.assertions = vec![
        Assertion::new("res.status".into(), "eq".into(), "200".into()),
        Assertion::new("res.body.a".into(), "gt".into(), "1".into()),
        Assertion::new(
            "res.body.coll".into(),
            "eq".into(),
            "from-collection".into(),
        ),
    ];

    let mut env = AppEnvironment {
        id: "e".into(),
        name: "dev".into(),
        variables: [("token".to_owned(), "env-token".to_owned())].into(),
        is_active: true,
        var_meta: Default::default(),
        extends: None,
    };
    let scopes = VarScopes {
        collection: vec![("coll".into(), "from-collection".into())],
        ..VarScopes::default()
    };
    let client = try_build_client(&TlsOptions::default()).expect("client");
    let runner = Runner::new(ReqwestTransport::new(client), SendOptions::default());
    let engine = Engine::new();
    let run = runner
        .run_scoped(
            &engine,
            &Scripts::default(),
            Request::from(saved),
            Some(&mut env),
            &scopes,
        )
        .await;

    assert_eq!(run.pre_request.error, None);
    assert!(
        run.pre_request
            .logs
            .iter()
            .any(|log| log.text == "pre-request ran"),
        "{:?}",
        run.pre_request.logs
    );
    let response = run.response.expect("a response");
    assert_eq!(response.status, 200, "{:?}", response.error);
    assert_eq!(run.tests.error, None);
    assert_eq!(run.tests.tests.len(), 1);
    assert!(run.tests.tests[0].passed, "{:?}", run.tests.tests);
    assert_eq!(run.tests.assertions.len(), 3);
    assert!(
        run.tests.assertions.iter().all(|a| a.passed),
        "{:?}",
        run.tests.assertions
    );
    assert_eq!(env.variables.get("saved").map(String::as_str), Some("2"));
}
