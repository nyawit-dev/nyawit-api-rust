# Nyawit test API (Bun)

A small, dependency-free REST server used as a live counterpart when testing
Nyawit API features. It is test material, not part of the app: nothing here
is compiled into Nyawit API.

## Run

```sh
cd test-server
bun run server.ts        # or: bun run start
# listening on http://127.0.0.1:4567  (PORT env var overrides)
```

Requires Bun ≥ 1.1. No `bun install` needed (zero dependencies).

## Open it in Nyawit API

1. Start the server (above).
2. In Nyawit API: **Import → Open project folder…** and pick
   `test-server/nyawit-project`. The collection, its folders and the
   `local` environment import in one go (this exercises the project-folder
   import from batch H).
3. Select the `local` environment (`baseUrl` = `http://127.0.0.1:4567`) and
   send the requests. Use **Run collection** on the collection to send them
   in order and export HTML/JUnit reports.

## Endpoints

| Route | Purpose |
|---|---|
| `GET /health` | Liveness probe |
| `GET /api/hello?name=` | Trivial JSON |
| `POST /api/echo` (any method on `/api/echo`) | Reflects method/url/headers/query/body |
| `GET/POST /api/items`, `GET/PUT/PATCH/DELETE /api/items/:id` | In-memory CRUD (`422` on missing name, `404` unknown id, `204` on delete) |
| `GET /api/protected` | Bearer `test-token-123`, or a live OAuth2 access token |
| `GET /api/basic` | Basic `tester:testpass` |
| `GET /api/apikey` | `?api_key=secret-key` or `X-Api-Key: secret-key` |
| `GET /oauth/authorize` | OAuth2 authorization endpoint (auto-approve, PKCE S256 required) |
| `POST /oauth/token` | `authorization_code` (PKCE-verified, single-use codes) and `refresh_token` (rotating) grants |
| `GET /api/me` | OAuth2-only profile (`401` when the token is missing/expired) |
| `GET /events` | Server-Sent Events: `ready`, then `tick` every second |
| `GET /ws` (upgrade) | WebSocket echo; `ping` answers `pong` |
| `GET /status/:code`, `/delay?ms=`, `/redirect?to=&code=`, `/gzip`, `/large?bytes=`, `/cookies`, `POST /multipart` | Negative-path and body-handling probes |

## Feature checklist to exercise against this server

- [ ] Send each sample request (JSON body, query params, headers, redirects)
- [ ] Collection runner + HTML/JUnit export (`02-crud` folder order)
- [ ] Flow: create item → list items (env carry-over)
- [ ] Auth tabs: Bearer (static `test-token-123`), Basic, API key
- [ ] OAuth2: auth tab with Auth URL `http://127.0.0.1:4567/oauth/authorize`,
      Token URL `http://127.0.0.1:4567/oauth/token`, any Client ID →
      **Get token in browser** → `/api/me` returns the tester profile;
      send again after expiry to see refresh rotation
- [ ] SSE: open the `SSE events` request (`sse://…`), Connect, watch ticks
- [ ] WebSocket: `ws://127.0.0.1:4567/ws`, Connect, send `ping`
- [ ] Per-request timeout: `/delay?ms=5000` with a 2 s request timeout
- [ ] Multipart upload to `/multipart`, gzip decoding on `/gzip`,
      truncated preview on `/large?bytes=6000000` (capped at 5 MB)
- [ ] Variables: dynamic `{{$guid}}`/`{{$timestamp}}`, recursive env values,
      unresolved-token warning before send
- [ ] Export this collection back as a **Nyawit project folder** and reopen
      the exported folder (`02-crud` round-trip)

## Notes

- State is in-memory only; restarting the server resets items and tokens.
- OAuth2 codes/tokens are random per run — nothing to configure.
- The server logs one line at startup; request logging is intentionally off.
