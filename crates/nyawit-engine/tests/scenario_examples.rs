//! Example integration tests for nyawit-engine, using only the public API.
//!
//! The final API used here: `Engine::new(Limits::default())`,
//! `engine.run(source, globals, &mut host) -> Result<Value, Error>`
//! with `globals: Vec<(String, Value)>`, and the one-method `Host`
//! trait `call(&mut self, name: &str, args: &[Value]) -> Result<Value,
//! Error>`. Named calls that are neither user functions nor builtins
//! are forwarded to `Host::call` as-is (including dotted names like
//! `obj.method`); the example host below decides what
//! `get_var`/`set_var`/`test`/`print`/`log` (and the legacy aliases
//! `env`/`set_env`) mean, exactly like the application's integration
//! layer. The language semantics tested are the contract in
//! `../README.md`.

use std::collections::BTreeMap;

use nyawit_engine::{Engine, Error, Host, Limits, Value};

#[derive(Default)]
struct TestHost {
    variables: BTreeMap<String, Value>,
    test_results: Vec<(String, bool)>,
    log: Vec<String>,
}

impl Host for TestHost {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        // Names this example host knows; the rest are host errors, just
        // as the application rejects functions outside its surface.
        let var_name = |args: &[Value]| match args.first() {
            Some(Value::String(name)) => Ok(name.clone()),
            _ => Err(Error::host(format!("{name} needs a string name"))),
        };
        match name {
            "get_var" | "env" => Ok(self
                .variables
                .get(&var_name(args)?)
                .cloned()
                .unwrap_or(Value::Null)),
            "set_var" | "set_env" => {
                let value = args.get(1).cloned().unwrap_or(Value::Null);
                self.variables.insert(var_name(args)?, value);
                Ok(Value::Null)
            }
            "test" => {
                let name = var_name(args)?;
                let passed = matches!(args.get(1), Some(Value::Bool(true)));
                self.test_results.push((name, passed));
                Ok(Value::Bool(passed))
            }
            // print/log are not engine builtins: both reach the host,
            // which records them (in the application: the Console tab).
            "print" | "log" => {
                let line = args
                    .iter()
                    .map(Value::display)
                    .collect::<Vec<_>>()
                    .join(" ");
                self.log.push(line);
                Ok(Value::Null)
            }
            other => Err(Error::host(format!("unknown function '{other}'"))),
        }
    }
}

/// Run a script with default limits and no globals.
fn run_script(source: &str, host: &mut TestHost) -> Result<Value, nyawit_engine::Error> {
    run_with(Engine::new(Limits::default()), source, Vec::new(), host)
}

/// Run a script with a specific engine and globals.
fn run_with(
    engine: Engine,
    source: &str,
    globals: Vec<(String, Value)>,
    host: &mut TestHost,
) -> Result<Value, nyawit_engine::Error> {
    engine.run(source, globals, host)
}

/// A `response` global as injected by the application: status + text body.
fn global_response(status: u16, body: &str) -> Vec<(String, Value)> {
    vec![(
        "response".to_string(),
        Value::Map(BTreeMap::from([
            ("status".to_string(), Value::Number(f64::from(status))),
            ("body".to_string(), Value::String(body.to_string())),
        ])),
    )]
}

fn number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        other => panic!("expected a number, got {other:?}"),
    }
}

fn text(value: &Value) -> &str {
    match value {
        Value::String(s) => s,
        other => panic!("expected a string, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Language basics: arithmetic, conditions, loops, functions
// ---------------------------------------------------------------------------

#[test]
fn arithmetic_and_precedence() {
    let mut host = TestHost::default();
    let result = run_script("2 + 3 * 4 - (10 / 2) + 7 % 3", &mut host).unwrap();
    assert_eq!(number(&result), 10.0);

    let result = run_script("let x = -5; x * x", &mut host).unwrap();
    assert_eq!(number(&result), 25.0);
}

#[test]
fn if_else_if_else_conditions() {
    let mut host = TestHost::default();
    let source = r#"
        fn classify(status) {
            if status >= 200 && status < 300 {
                return "ok";
            } else if status == 404 {
                return "not found";
            } else {
                return "failed";
            }
        }
        classify(201) + "/" + classify(404) + "/" + classify(500)
    "#;
    let result = run_script(source, &mut host).unwrap();
    assert_eq!(text(&result), "ok/not found/failed");
}

#[test]
fn while_for_loops_and_break_continue() {
    let mut host = TestHost::default();
    let source = r#"
        let total = 0;
        let i = 0;
        while i < 10 {
            i = i + 1;
            if i == 3 {
                continue;
            }
            if i > 6 {
                break;
            }
            total = total + i;
        }
        for n in range(5) {
            total = total + n;
        }
        for word in ["a", "b", "c"] {
            total = total + len(word);
        }
        total
    "#;
    // while: 1+2+4+5+6 = 18; range: 0+1+2+3+4 = 10; words: 3 -> 31
    let result = run_script(source, &mut host).unwrap();
    assert_eq!(number(&result), 31.0);
}

#[test]
fn functions_recursion_and_scope() {
    let mut host = TestHost::default();
    let source = r#"
        fn factorial(n) {
            if n <= 1 {
                return 1;
            }
            return n * factorial(n - 1);
        }
        let x = 10;
        if true {
            let x = 99;
        }
        factorial(5) + x
    "#;
    // 120 + 10: the x inside the block does not overwrite the outer x.
    let result = run_script(source, &mut host).unwrap();
    assert_eq!(number(&result), 130.0);
}

#[test]
fn strings_arrays_objects_and_indexes() {
    let mut host = TestHost::default();
    let source = r#"
        let data = { name: "sara", tags: ["admin", "active"], age: 30 };
        assert_eq(data.tags[0], "admin");
        assert(contains(data.tags, "active"));
        assert(data.address == null);
        data.name + ":" + str(len(data.tags)) + ":" + type_of(data)
    "#;
    let result = run_script(source, &mut host).unwrap();
    assert_eq!(text(&result), "sara:2:map");
    // An out-of-range list index is an error (not null); only a
    // missing map field reads as null.
    assert!(run_script("let a = [1]; a[99]", &mut host).is_err());
}

// ---------------------------------------------------------------------------
// API scenario: extract a token from JSON, assert status, set var
// ---------------------------------------------------------------------------

#[test]
fn extract_token_from_json_and_set_var() {
    let mut host = TestHost::default();
    let globals = global_response(200, r#"{"token":"abc-123","user":{"id":7}}"#);
    let source = r#"
        assert(response.status == 200, "status must be 200");
        let data = json_parse(response.body);
        assert(data.token != null, "response must have a token");
        set_var("token", data.token);
        set_var("user_id", json_get(data, "user.id"));
        test("has token", data.token != null);
        data.token
    "#;
    let result = run_with(Engine::new(Limits::default()), source, globals, &mut host).unwrap();
    assert_eq!(text(&result), "abc-123");
    assert_eq!(
        host.variables.get("token"),
        Some(&Value::String("abc-123".to_string()))
    );
    assert_eq!(host.variables.get("user_id"), Some(&Value::Number(7.0)));
    assert_eq!(host.test_results, vec![("has token".to_string(), true)]);
}

#[test]
fn register_login_booking_scenario() {
    // One host serves three sequential runs, like three requests in one
    // collection: variables stored by an earlier run are read by the
    // next run through get_var.
    let engine = Engine::new(Limits::default());
    let mut host = TestHost::default();

    // 1. Register.
    let source = r#"
        assert(response.status == 201, "register must be 201");
        let data = json_parse(response.body);
        assert(data.id != null, "register response must have an id");
        set_var("user_id", data.id);
        test("register succeeded", data.id != null);
    "#;
    run_with(
        Engine::new(Limits::default()),
        source,
        global_response(201, r#"{"id":42,"name":"sara"}"#),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.variables.get("user_id"), Some(&Value::Number(42.0)));

    // 2. Login: store the token.
    let source = r#"
        assert(response.status == 200, "login must be 200");
        let data = json_parse(response.body);
        assert(data.token != null, "login response must have a token");
        set_var("token", data.token);
        print("token saved for booking");
    "#;
    run_with(
        Engine::new(Limits::default()),
        source,
        global_response(200, r#"{"token":"tok-xyz"}"#),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.variables.get("token"),
        Some(&Value::String("tok-xyz".to_string()))
    );
    // print() is not a builtin: it reaches the host as a log line.
    assert_eq!(host.log, vec!["token saved for booking".to_string()]);

    // 3. Booking: the login token is read back, status and body checked.
    let source = r#"
        assert(get_var("token") == "tok-xyz", "login token must be readable");
        assert(get_var("user_id") == 42);
        assert(response.status == 201, "booking must be 201");
        let data = json_parse(response.body);
        assert_eq(data.status, "confirmed");
        set_var("booking_id", data.id);
        test("booking confirmed", data.id != null);
    "#;
    run_with(
        engine,
        source,
        global_response(201, r#"{"id":"bk-1","status":"confirmed"}"#),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.variables.get("booking_id"),
        Some(&Value::String("bk-1".to_string()))
    );
    assert!(host.test_results.iter().all(|(_, passed)| *passed));
    assert_eq!(host.test_results.len(), 2);
}

#[test]
fn failed_assert_stops_the_script() {
    let mut host = TestHost::default();
    let globals = global_response(500, r#"{"error":"boom"}"#);
    let source = r#"
        assert(response.status == 200, "status must be 200");
        set_var("must_not_be_saved", true);
    "#;
    let err = run_with(Engine::new(Limits::default()), source, globals, &mut host).unwrap_err();
    assert!(
        err.message().contains("status must be 200"),
        "the assert message must be carried: {err}"
    );
    assert!(!host.variables.contains_key("must_not_be_saved"));
}

// ---------------------------------------------------------------------------
// Sandbox limits
// ---------------------------------------------------------------------------

#[test]
fn step_limit_stops_an_infinite_loop() {
    let mut host = TestHost::default();
    let limits = Limits {
        max_steps: 1_000,
        ..Limits::default()
    };
    let err = run_with(
        Engine::new(limits),
        "let i = 0; while true { i = i + 1; }",
        Vec::new(),
        &mut host,
    )
    .unwrap_err();
    let message = err.message().to_lowercase();
    assert!(
        message.contains("step"),
        "the error must mention the step limit: {err}"
    );
}

#[test]
fn depth_limit_stops_infinite_recursion() {
    let mut host = TestHost::default();
    let limits = Limits {
        max_call_depth: 16,
        ..Limits::default()
    };
    let err = run_with(
        Engine::new(limits),
        "fn spin(n) { return spin(n + 1); } spin(0)",
        Vec::new(),
        &mut host,
    )
    .unwrap_err();
    let message = err.message().to_lowercase();
    assert!(
        message.contains("depth"),
        "the error must mention the call depth limit: {err}"
    );
}

#[test]
fn sandbox_has_no_file_or_system_builtins() {
    // These names must not exist: calling them errors instead of
    // silently working. This is the sandbox surface the README promises.
    for source in [
        r#"read_file("/etc/passwd")"#,
        r#"open("/etc/passwd")"#,
        r#"write_file("x", "y")"#,
        r#"exec("ls")"#,
        r#"system("ls")"#,
        r#"eval("1 + 1")"#,
        r#"import("os")"#,
        r#"require("fs")"#,
        r#"getenv("HOME")"#,
    ] {
        let mut host = TestHost::default();
        assert!(
            run_script(source, &mut host).is_err(),
            "the sandbox script must be rejected: {source}"
        );
    }
}

// ---------------------------------------------------------------------------
// Errors carry line and column
// ---------------------------------------------------------------------------

#[test]
fn runtime_errors_carry_line_and_column() {
    let mut host = TestHost::default();
    let source = "let token = \"abc\";\nlet result = tokne + \"!\";\nresult";
    let err = run_script(source, &mut host).unwrap_err();
    assert_eq!(err.line(), Some(2), "the typo is on line 2: {err}");
    assert!(
        err.column().is_some_and(|c| c >= 1),
        "columns start at 1: {err}"
    );
}

#[test]
fn syntax_errors_carry_line_and_column() {
    let mut host = TestHost::default();
    let source = "let a = 1;\nlet b = ;\na";
    let err = run_script(source, &mut host).unwrap_err();
    assert_eq!(err.line(), Some(2), "the broken syntax is on line 2: {err}");
    assert!(
        err.column().is_some_and(|c| c >= 1),
        "columns start at 1: {err}"
    );
}

#[test]
fn division_by_zero_and_wrong_types_are_errors() {
    let mut host = TestHost::default();
    assert!(run_script("1 / 0", &mut host).is_err());
    assert!(run_script("1 % 0", &mut host).is_err());
    assert!(run_script("\"a\" - 1", &mut host).is_err());
    // Conditions use truthiness: 0 and "" are false, the rest true.
    let result = run_script("if 0 { \"wrong\" } else { \"right\" }", &mut host);
    // (An if expression as a value is not promised; statement form below.)
    let _ = result;
    let result = run_script(
        "let x = \"initial\"; if 0 { x = \"wrong\"; } else { x = \"right\"; } x",
        &mut host,
    )
    .unwrap();
    assert_eq!(text(&result), "right");
}

// ---------------------------------------------------------------------------
// JSON and other builtins
// ---------------------------------------------------------------------------

#[test]
fn json_parse_stringify_round_trip() {
    let mut host = TestHost::default();
    let source = r#"
        let data = json_parse("{\"items\":[1,2,3],\"ok\":true}");
        assert(data.ok == true);
        assert_eq(data.items, [1, 2, 3]);
        json_stringify({ total: len(data.items) })
    "#;
    let result = run_script(source, &mut host).unwrap();
    assert_eq!(text(&result), r#"{"total":3}"#);

    // Invalid JSON is an error, not null (unlike the old language).
    assert!(run_script(r#"json_parse("not json")"#, &mut host).is_err());
}

#[test]
fn string_builtins_and_legacy_aliases() {
    let mut host = TestHost::default();
    // set_env/env are legacy aliases this example host accepts (in the
    // application both are a separate environment surface); unset reads
    // as null.
    let source = r#"
        assert(env("not_set_yet") == null);
        set_env("city", upper(trim("  london ")));
        assert_eq(get_var("city"), "LONDON");
        join(split("a,b,c", ","), "-") + ":" + lower("ABC")
    "#;
    let result = run_script(source, &mut host).unwrap();
    assert_eq!(text(&result), "a-b-c:abc");
    assert_eq!(
        host.variables.get("city"),
        Some(&Value::String("LONDON".to_string()))
    );
}
