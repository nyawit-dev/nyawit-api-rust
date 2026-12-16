# Servertest

Mock API server for exercising the **nyawit** API client: HTTP (all common
methods), WebSocket, SSE, chunked streaming, auth demos, OAuth2/PKCE and
in-memory CRUD. Every canned response and fixture is loaded from
[`data/responses.json`](data/responses.json), so you can edit data without
rebuilding.

It also serves the same paths as the old `test-server/server.ts`
(`/api/hello`, `/api/echo`, `/api/protected`, `/api/basic`, `/api/apikey`,
`/api/items`, `/oauth/authorize`, `/oauth/token`, `/events`, `/ws`, …), so the
existing nyawit sample collections can point at this server.

## Run

```powershell
cargo run -- 3000                 # http://127.0.0.1:3000
cargo run -- 0.0.0.0:3000         # listen on all interfaces
```

`SERVERTEST_ADDR` (e.g. `3000` or `0.0.0.0:3000`) and `SERVERTEST_DATA`
(path to another JSON file) are also supported.

`GET /` returns a live endpoint index; `GET /health` is a health check.

## Endpoints

### HTTP helpers

| Method | Path | Purpose |
| --- | --- | --- |
| ANY | `/echo`, `/api/echo` | Echo method, path, query, headers and body |
| GET | `/echo/headers` | Request headers as JSON |
| POST | `/echo/body`, `/multipart`, `/upload` | Echo raw body / multipart fields |
| ANY | `/methods` | GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS, TRACE |
| GET | `/status`, ANY `/status/{code}` | Status code + message (echoes body) |
| GET | `/delay?ms=`, `/delay/{ms}`, `/delay/{ms}/status/{code}` | Delays |
| GET | `/response/{json,text,html,xml,unicode,binary,empty}` | Canned bodies |
| GET | `/response/large/{bytes}`, `/large?bytes=` | Large payloads |
| GET | `/headers`, `/cookies` | Custom headers and multiple `Set-Cookie` |
| GET | `/redirect?to=&code=`, `/redirect/{code}` | Redirects |
| GET | `/gzip` | gzip-compressed JSON (`Content-Encoding: gzip`) |
| ANY | `/auth/{bearer,basic,apikey}` | Report whether an auth header is present |
| GET | `/error/invalid-json`, `/error/panic` | Error paths |

### Auth demos and CRUD

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/api/hello?name=` | Greeting from a JSON template |
| GET | `/api/protected` | Static bearer `test-token-123`, OAuth2 token, or 401 |
| GET | `/api/me` | Requires an OAuth2 access token |
| GET | `/api/basic` | Basic `tester:testpass` |
| GET | `/api/apikey` | `?api_key=secret-key` or `X-Api-Key: secret-key` |
| GET/POST | `/api/items` | List (offset/limit) / create; seeds come from JSON |
| GET/PUT/PATCH/DELETE | `/api/items/{id}` | CRUD with 400/404/422 error paths |

### OAuth2 provider (PKCE S256)

- `GET /oauth/authorize?response_type=code&client_id=…&redirect_uri=…&code_challenge=…&code_challenge_method=S256&state=…&scope=…`
  auto-approves and redirects with `code` (and `state`).
- `POST /oauth/token` with form fields:
  - `grant_type=authorization_code` + `code`, `code_verifier`, `client_id`,
    optional `redirect_uri` — verifies PKCE via SHA-256 base64url and issues
    `access_token` + `refresh_token`. Codes are single-use.
  - `grant_type=refresh_token` + `refresh_token`, `client_id` — rotates the
    refresh token and issues a new pair.

Tokens expire according to `oauth.code_ttl_ms` / `oauth.access_ttl_ms` in the
JSON file.

### Realtime

| URL | Purpose |
| --- | --- |
| `ws://…/ws` | Legacy: welcome event, `{"echo": …}`, `ping` → `pong` |
| `ws://…/ws/echo` | Echo text and binary frames verbatim |
| `ws://…/ws/greeting` | Configured greeting, then echo |
| `ws://…/ws/count/{n}` | `n` configured messages, then close |
| `ws://…/ws/close/{code}` | Message then close with a code |
| `ws://…/ws/ping` | Server pings periodically |
| `GET /events` | Legacy SSE: `ready` then `tick` events forever |
| `GET /sse`, `/sse/infinite` | Configured finite / endless SSE |
| `GET /stream/{chunks}/{delay_ms}` | Chunked text response |

## Editing `data/responses.json`

Loaded once at startup; restart after editing. If missing or malformed, the
server warns and uses built-in defaults.

- `info` — shown at `/`.
- `limits` — body/delay/large-payload/chunk caps.
- `responses.<kind>` — `status`, `content_type`, `body` (any JSON), `body_text`
  (verbatim), `body_bytes` (array of byte values) and `headers`. Header values
  may be strings or arrays (repeated headers).
- `headers` — headers/cookies for `/headers` and `/cookies`.
- `redirects`, `status`, `stream`, `sse`, `websocket` — canned values and
  templates (`{index}`, `{total}`, `{n}`, `{at}`, `{code}`, `{reason}`).
- `compat` — templates for the legacy endpoints (`hello_template`,
  `ws_welcome`, `ws_ping_reply`, `events_tick_template`, `gzip_body`, …).
- `auth_demo` — static bearer, API key, Basic user/pass and 401 messages.
- `oauth` — token prefixes, TTLs and whether PKCE is required.
- `items` — initial CRUD seed rows and list limits.

State (created items and OAuth tokens) is in memory only and resets on
restart.
