# Scripting in Nyawit API

Pre-request and test scripts are written in the **nyawit-engine**
language — Nyawit Dev's own scripting language, run by a Rust
interpreter with a strict sandbox and clear resource limits. The API
surface is the standard Nyawit surface (below), not Bruno's
(`bru.*`/`req.*`/`res.*`) or Postman's (`pm.*`): Bruno and Postman
JavaScript is **not supported, by the Nyawit API owner's decision**. An
old script still written against those surfaces, or in the old
nyawit-engine language, is refused with a migration message naming
what to write instead, not an unexplained failure. The declarative
**Assert** tab covers checks without code. **Global scripts**
(Settings → General) run before each request's script, so shared setup
is not copied into every request. The language reference lives in the
`crates/nyawit-engine` crate (its README); this page is the script API
surface.

## When scripts run

1. The global pre-request script, then the request's pre-request
   script: before the request is sent. This is where
   `set_header`/`set_body` and friends modify the request and
   `set_var` prepares variables.
2. The request is sent.
3. The test script: after the response is received. The `response`
   map reads the response, `test(name, condition)` records results
   into the **Tests** tab, `log(...)` into the **Console** tab.

In `nyawit-cli run` the same order applies, and a variable set by one
request is read by the next request; `--no-scripts` turns it off.

## API surface

Two global maps, a snapshot of the state when the script starts:

- `request` — `url`, `method`, `name`, `body`, `headers` (header
  names lowercased), `cookies`.
- `response` — `status`, `status_text`, `body` (also
  `response_body`), `headers`, `response_time_ms`; `null` in a
  pre-request script. `body` is text; use `json_parse(...)` to read
  it as a value.

Host functions:

- `get_env(name)` / `set_env(name, value)` / `delete_env(name)` —
  variables of the active environment; a missing one reads `null`.
- `get_var(name)` / `set_var(name, value)` / `delete_var(name)` —
  runtime variables that live for the session/run, readable as
  `{{name}}`, keeping their types (a number stays a number).
- `get_collection_var(name)` / `set_collection_var(name, value)` /
  `delete_collection_var(name)` — collection variables.
- `get_header(name)` — a request header (pre-request) or a response
  header (test), case-insensitively.
- `set_header(name, value)` / `delete_header(name)`,
  `set_body(value)`, `set_url(url)`, `set_method(method)` — modify
  the request about to be sent (pre-request). A map/list value is
  written as its JSON.
- `get_cookie(name)` — a request cookie.
- `test(name, condition)` and `test(name, condition, message)` —
  records a named result in the Tests tab without stopping the
  script; a failed test makes the request count as failed, including
  in the CLI (exit status 1).
- `log(...)` — writes one line to the Console tab.
- `send_request({url, method, headers, body, params, timeout_ms})`
  (or `send_request(url)`) — sends an HTTP request from a script, for
  example to fetch a token before the main request; answers a
  `{status, status_text, headers, body, data}` map where `data` is
  the body parsed as JSON (or `null`). A refused or failed send is
  the script's error, with the reason.
- `set_next_request(name)` / `set_next_request(null)` /
  `skip_request()` — steer the runner: jump to a named request, end
  the iteration, or skip this request.
- `sleep(ms)` — a pause, at most 60 seconds and clamped to the time
  left before the script deadline.

Beyond that, the nyawit-engine language provides its own builtins
(`json_parse`, `json_stringify`, `len`, `contains`, `assert`, and so
on; see the engine crate's README). A script has no access to files,
processes, or the operating system's environment; the surface above
is its only way out.

Builtin names, the host function names above, and the
`request`/`response` globals are reserved: they cannot be
redeclared, shadowed, or assigned, and redeclaring a name in the
same scope is refused too. Member/index access on `null` (for
example `response.status` in a pre-request script) reads `null`,
like a missing map key. `set_var`/`set_env` refuse `null` and
non-finite numbers — removing a value is `delete_var`/`delete_env`.
Effects a script already asked for before it failed (a `test`
result, a `log` line, a `set_var`) stay recorded; only applying
header/body/url/method changes to the outgoing request waits for
the pre-request phase to succeed whole.

The declarative assertions of the **Assert** tab are still evaluated
(in Rust, without JavaScript) with the same 28 operators: `eq`,
`neq`, `gt`, `gte`, `lt`, `lte`, `in`, `notIn`, `contains`,
`notContains`, `length`, `matches`, `notMatches`, `startsWith`,
`endsWith`, `between`, `isEmpty`, `isNotEmpty`, `isNull`,
`isUndefined`, `isDefined`, `isTruthy`, `isFalsy`, `isJson`,
`isNumber`, `isString`, `isBoolean`, `isArray`. The expression is a
path like `res.status` or `res.body.id` (`response.`/`request.` are
accepted too, as is a bare variable name), and the compared value may
carry `{{variables}}`. `isTruthy`/`isFalsy` follow the language's
truthiness (only undefined/`null`/`false`/`0`/the empty string are
falsy), a missing field fails `matches`/`contains`/`startsWith` and
their negations, and `in` lists honour commas inside quotes.

## Examples

Pre-request: fetch a token and store it as a variable.

```nyawit
let login = send_request({
  url: get_env("base_url") + "/auth/login",
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: { username: get_env("username"), password: get_env("password") }
});
set_var("token", login.data.token);
```

Test: check the status and the response contents.

```nyawit
let data = json_parse(response.body);
test("status 200", response.status == 200);
test("has an id", data.id != null);
log("response in", response.response_time_ms, "ms");
```

## Limits and security

- Scripts run in the nyawit-engine sandbox with step, wall-clock, and
  memory limits; a script that fails or crosses a limit is reported
  as a script failure, not crashing the application.
- A script is code from your collection: opening someone else's
  collection means its scripts run when a request is sent. Read a
  foreign collection's scripts before sending its requests.
- `send_request` lives under the same host guard as the main request
  send on the MCP path: the guard judges the final URI (after
  `params` are percent-encoded), a URL the human never approved is
  refused before it leaves, and redirects are not followed under a
  guard. The `Host`, `Content-Length`, and `Transfer-Encoding`
  headers cannot be set from a script, and sent/received bodies are
  capped at the script string limit (1,000,000 bytes).
- Environment secret values are not written to project files by
  scripts; `set_env` changes the runtime/local environment value. Do
  not `log` secrets — logs appear in the Console and can end up in
  reports.
- Bruno/Postman JavaScript scripts and old-language scripts no longer
  run: one detected using `bru.`, `pm.`, `console.log`, `const`,
  `=>`, and the like is refused with a migration message pointing at
  the surface above. Rewrite it in the nyawit-engine language.
