# Protocols: gRPC, SSE/WebSocket, OAuth2, and retry

Behaviour notes for the protocol stage. The mock server remains
deferred and is not built in this stage.

## gRPC

- Four call patterns: unary, server-streaming, client-streaming, and
  bidirectional. Streaming methods are marked in the picker; Call runs
  them live and response messages are appended one per line in the
  Response panel (limited to ±1 MiB of text, the rest counted in the
  status).
- Request JSON editor contents for streaming: one object, a JSON array
  (one message per element), or one object per line (NDJSON).
  Server-streaming uses the first message; client/bidirectional stay
  open — the **Send** button sends the editor contents again,
  **Half-close** closes the request side, **Cancel** cancels the actual
  call.
- Schema: server reflection `v1` by default, automatically falling back
  to `v1alpha` when an old server does not serve `v1`. The **Local
  schema** field accepts `.proto` paths (several files separated by
  `;`, imports looked up in that file's folder) or one descriptor set
  file (`protoc --descriptor_set_out`). With a local schema, Discover
  needs no connection and a server without reflection can still be
  called.
- Metadata comes from the tab's header rows. For keys ending in `-bin`
  the value is base64 (standard/URL-safe, with/without padding) and is
  sent as binary metadata; duplicate keys are added, not overwritten.
- `grpcs://` TLS verifies against the system roots plus a custom CA and
  client identity (mTLS) from the same network Settings as HTTP.
- Honest limits: there is no per-request certificate pinning yet (tonic
  does not provide a pinned leaf in its TLS configuration), the JSON
  response omits fields with default values, and the local schema path
  is per-tab runtime state (not stored in the collection file).

## SSE and WebSocket

- Both reconnect automatically with measured backoff (500 ms doubling
  up to 30 s, jitter, max 10 attempts; a fresh budget again after a
  connection has carried data). The tab status shows the attempt and
  its reason; a manual Disconnect stops reconnecting.
- SSE: reconnecting carries `Last-Event-ID`, honours the server's
  `retry:` hint, has a 10 s dial timeout, and a stream silent for a
  full 90 s is considered dead and redialled. A 4xx rejection (other
  than 408/429) is final.
- WebSocket: 10 s dial timeout, a ping every 30 s, 90 s of silence is
  considered dead. Messages sent while reconnecting queue in a bounded
  queue (64) and are sent after reconnecting.
- Backpressure: all queues are bounded. A slow consumer holds back
  socket reading (SSE/gRPC) or makes the sender wait (WS/gRPC), rather
  than piling up without limit.

## OAuth2

- The refresh token is exchanged automatically when the access token is
  empty/expired, with bounded retries only for transient failures
  (429/5xx, connection failure). `invalid_grant` is not retried: a dead
  refresh token is cleared from the tab and the status asks for
  sign-in again.
- Refresh token rotation from the provider is always stored; a provider
  that sends no rotation keeps the old token.
- The **Revoke tokens** button (RFC 7009) revokes the refresh token
  then the access token, then clears both from the tab. The revocation
  URL can be filled in manually; empty means it is derived from the
  Access Token URL (`/token` → `/revoke`), and if it cannot be derived
  the user is asked to fill it in — tokens are not sent to a guessed
  address.
- Honest limit: the revocation URL is per-tab runtime state (the Bruno
  format has no field for it).

## HTTP retry policy and collection runner

- The measured policy in `nyawit-core::retry`: max 3 attempts, 200 ms
  backoff doubling up to 5 s with jitter, `Retry-After` (seconds or an
  HTTP-date) honoured up to 30 s, and all of it within one request
  timeout deadline.
- Only idempotent methods (GET/HEAD/PUT/DELETE/OPTIONS) are resent, and
  only for transient statuses 408/429/502/503/504 and connection/body
  read failures. POST/PATCH and 500 are not retried, so as not to
  duplicate a request that may already have landed.
- The number of attempts is recorded in the response (`attempts`),
  shown in the runner table and reports (JSON/HTML) when greater than
  one.
