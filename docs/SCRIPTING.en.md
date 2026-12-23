# Scripting in Nyawit API

Pre-request and test scripts are full JavaScript with Bruno's API
surface (`bru.*`, `req.*`, `res.*`), run by QuickJS — the same engine
as Bruno's sandbox. The declarative **Assert** tab covers checks
without code. **Global scripts** (Settings → General) run before each
request's script, so shared setup is not copied into every request. The
old language reference (nyawit-engine) is in
[scripting.html](scripting.html); old scripts keep running.

## When scripts run

1. The global pre-request script, then the request's pre-request
   script: before the request is sent. This is where `req.*` modifies
   the request and `bru.setVar` prepares variables.
2. The request is sent.
3. The test script: after the response is received. `res.*` reads the
   response, `test(name, fn)` and `expect(...)` record results into the
   **Tests** tab, `console.log(...)` into the **Console** tab.

In `nyawit-cli run` the same order applies, and a variable set by one
request is read by the next request; `--no-scripts` turns it off.

## API surface

- `bru.getVar(name)` / `bru.setVar(name, value)` — runtime variables
  that live for the session/run; readable as `{{name}}`.
- `bru.getEnvVar(name)` / `bru.setEnvVar(name, value)` — variables of
  the active environment.
- `bru.sendRequest(...)` — sends an HTTP request from a script, for
  example to fetch a token before the main request.
- `bru.sleep(ms)` — a pause.
- `req.setUrl`, `req.setMethod`, `req.setHeader`, `req.deleteHeader`,
  `req.setBody` — modify the request about to be sent (pre-request).
- `res.getStatus()`, `res.getStatusText()`, `res.getBody()`,
  `res.getHeader(name)`, `res.getHeaders()`, `res.getResponseTime()`,
  `res.getUrl()` — read the response (test). The properties
  `res.status`, `res.body`, and friends are also available.
- `test(name, fn)` and chai-style `expect(value)` — assertions whose
  results appear by name in the Tests tab; a failed assertion makes the
  request count as failed, including in the CLI (exit status 1).

## Examples

Pre-request: fetch a token and store it as a variable.

```js
const res = await bru.sendRequest({
  method: "POST",
  url: "{{base_url}}/auth/login",
  headers: { "Content-Type": "application/json" },
  data: { username: bru.getEnvVar("username"), password: bru.getEnvVar("password") },
});
bru.setVar("token", res.data.token);
```

Test: check the status and the response contents.

```js
test("status 200", () => {
  expect(res.getStatus()).to.equal(200);
});
test("has an id", () => {
  expect(res.getBody()).to.have.property("id");
});
```

## Limits and security

- Scripts run in a QuickJS sandbox with a 256 MiB memory limit; a
  script that fails (exception, timeout) is reported as a script
  failure, not crashing the application.
- A script is code from your collection: opening someone else's
  collection means its scripts run when a request is sent. Read a
  foreign collection's scripts before sending its requests, just as in
  Bruno/Postman.
- Environment secret values are not written to project files by
  scripts; `bru.setEnvVar` changes the runtime/local environment value.
  Do not `console.log` secrets — logs appear in the Console and can end
  up in reports.
- The old script language (nyawit-engine, `set_env(...)`,
  `test(name, condition)`) is still run for old scripts: a script with
  a JavaScript/Bruno marker is treated as JavaScript, one without a
  marker is tried as the old language first. Write new scripts in
  JavaScript.
