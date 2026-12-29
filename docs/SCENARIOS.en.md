# Scenario tester: Flow Simulation and Performance/Load

A scenario is a named test flow bound to one collection, saved as
`scenarios/<name>.yml` in the collection root and versioned with it.
It only references that collection's requests, by relative path, with
no IDs or UUIDs in the file. This is a Nyawit API feature; it is not
part of, and does not try to be compatible with, Bruno.

The same scenario runs in two modes, chosen in the GUI run panel, with
`--mode` in the CLI, or with `mode` over MCP:

| | Flow Simulation (`flow`) | Performance/Load (`load`) |
|---|---|---|
| Question | "Is the flow correct?" | "Does the server hold up?" |
| Users | 1–20 | tens to hundreds |
| Focus | every step passes | throughput, p95/p99, saturation |
| On failure | stop that user, show why | keep going, measure error % |
| Report | steps + failed examples | time charts + thresholds |
| Pass | every required step passes | thresholds hold |

## Example: register 100 users, log in, book, check out

```yaml
info:
  name: Register Login Booking Checkout
  type: nyawit-scenario
  version: 1
mode: flow
simulation:
  executor: per-vu-iterations
  users: 100
  iterations_per_user: 1
  ramp_up: 30s
  think_time: { min: 500ms, max: 1500ms }
  thresholds:
    error_rate_max: 1%
    p95_max: 800ms
    p99_max: 1500ms
  limits:
    max_users: 200
    max_duration: 10m
    max_requests: 100000
setup: []
teardown: []
steps:
  - name: Prepare unique identity
    set:
      email: "tester-{{run_id}}-{{vu}}@example.test"
      password: "Secret-{{run_id}}-{{vu}}"
  - name: Register
    request: auth/register.yml
    extract:
      - { var: user_id, from: "$.data.id" }
    assert:
      - { expression: "res.status", operator: in, value: [200, 201] }
    on_failure: stop-user
  - name: Login with the registered account
    request: auth/login.yml
    extract:
      - { var: token, from: "$.data.token" }
    assert:
      - { expression: "res.body.data.user.id", operator: eq, value: "{{user_id}}" }
  - name: Booking
    request: booking/create.yml
    extract:
      - { var: booking_id, from: "$.data.id" }
  - name: Checkout
    request: booking/checkout.yml
    when: "{{booking_id}} != null"
  - name: Wait for confirmation
    loop:
      max_iterations: 10
      interval: 2s
      until: "{{status}} == 'confirmed'"
      steps:
        - name: Check status
          request: booking/status.yml
          extract:
            - { var: status, from: "$.data.status" }
```

Each virtual user is isolated: its own variables, cookie jar, script
engine and data row. The account a user's register step creates is
the account that same user's login sends; `{{vu}}` and `{{run_id}}`
keep 100 registrations from colliding, across runs too. Passwords
and tokens are masked in every report.

## Steps

`request`, `set`, standalone `assert`, `delay`, `loop` (bounded,
`max_iterations` is mandatory), `scenario` (sub-flow of the same
collection, cycles refused) and `script` (nyawit-engine only;
Bruno/Postman JavaScript is not run). Any step may carry `when` and
`on_failure: stop-user | continue | stop-run`. A request step fails
exactly like a collection-runner request: transport/script error,
status ≥ 400, failed test/assertion, or contract violation.

Assertions use the runner's operators over `res.status`,
`res.body.data.id`, `res.headers.x-id`, `{{variables}}` and bare
variable names. Extraction reads JSON paths (`$.data.token`),
`header:Name`, or `$status`.

## Simulation

Executors: `per-vu-iterations`, `constant-vus`, `ramping-vus`
(stages of duration + target), `shared-iterations`. Load presets
`fixed`, `ramp-up`, `spike`, `peak` compile to stages. Think time is
fixed or a random range, per scenario or per step. Data comes from a
CSV/JSON file in the collection (`data: {file, mode: per-user |
shared-cursor, on_exhausted: stop | wrap}`) — rows never repeat
silently. `setup`/`teardown` run once per run; setup variables seed
every user. Safety limits (`max_users`, `max_duration`,
`max_requests`, request timeout) are always visible before a run;
there is no unlimited. A load run at a non-local target needs explicit
confirmation.

## Running

GUI: collection menu → **Scenarios…** — step editor, mode switch,
live charts (active users, throughput, p95, error rate), step table,
history with comparison, HTML/JSON/JUnit export, and migration of the
local request chain into a scenario.

CLI:

```bash
nyawit-cli scenario run ./collection scenarios/register-login-booking-checkout.yml \
  --mode flow --env staging --users 5
nyawit-cli scenario run ./collection scenarios/register-login-booking-checkout.yml \
  --mode load --env staging --users 100 --ramp-up 30s --yes \
  --reporter-html load-report.html
# exit 0 passed, 1 failed/threshold broke, 2 scenario invalid
nyawit-cli scenario list ./collection
nyawit-cli scenario validate ./collection
nyawit-cli scenario history ./collection
```

MCP: `scenario.list`, `scenario.run`, `scenario.report` — only
collections the user checked, send permission, the allowed-host
guard, GET-only honoured, at most 20 virtual users.

Run history is local (`.nyawit/scenario-history.json` in the
collection, outside Git), capped, and comparable between runs and
modes. The HTML report carries the same charts as the live view,
plus the per-step table (passed/failed/skipped, average, median,
p90/p95/p99, max), thresholds, a saturation heuristic, and masked
error examples.
