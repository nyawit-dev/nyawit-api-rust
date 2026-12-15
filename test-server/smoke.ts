/**
 * Smoke test for server.ts: exercises CRUD, the OAuth2 authorization-code
 * flow with PKCE (including refresh rotation), SSE, and WebSocket echo.
 * Run the server first (`bun run server.ts`), then `bun run smoke.ts`.
 * Exits nonzero on the first failed check.
 */

import { createHash, randomBytes } from "node:crypto";

const BASE = process.env.SMOKE_BASE ?? "http://127.0.0.1:4567";

function check(label: string, ok: boolean, detail = ""): void {
  if (!ok) {
    console.error(`FAIL ${label} ${detail}`);
    process.exit(1);
  }
  console.log(`ok   ${label}`);
}

function b64url(bytes: Buffer): string {
  return bytes.toString("base64").replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

// --- CRUD -------------------------------------------------------------------
const created = await fetch(`${BASE}/api/items`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ name: "Smoke widget", price: 42 }),
});
check("create item -> 201", created.status === 201, `got ${created.status}`);
const item = (await created.json()) as { id: number; name: string };
check("create returns the item", item.name === "Smoke widget" && item.id > 0);

const bad = await fetch(`${BASE}/api/items`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ name: "" }),
});
check("create without name -> 422", bad.status === 422, `got ${bad.status}`);

const list = (await (await fetch(`${BASE}/api/items`)).json()) as { total: number };
check("list contains the item", list.total >= 1);

// --- OAuth2 + PKCE ------------------------------------------------------------
const verifier = b64url(randomBytes(32));
const challenge = b64url(createHash("sha256").update(verifier).digest());
const authorize = new URL(`${BASE}/oauth/authorize`);
authorize.searchParams.set("response_type", "code");
authorize.searchParams.set("client_id", "smoke-client");
authorize.searchParams.set("redirect_uri", "http://127.0.0.1:9/callback");
authorize.searchParams.set("scope", "read write");
authorize.searchParams.set("state", "smoke-state");
authorize.searchParams.set("code_challenge", challenge);
authorize.searchParams.set("code_challenge_method", "S256");

const authResp = await fetch(authorize, { redirect: "manual" });
check("authorize redirects", authResp.status === 302, `got ${authResp.status}`);
const location = new URL(authResp.headers.get("location") ?? "");
const code = location.searchParams.get("code") ?? "";
check("authorize returns a code + state", code.length > 0 && location.searchParams.get("state") === "smoke-state");

const tokenResp = await fetch(`${BASE}/oauth/token`, {
  method: "POST",
  headers: { "content-type": "application/x-www-form-urlencoded" },
  body: new URLSearchParams({
    grant_type: "authorization_code",
    code,
    code_verifier: verifier,
    client_id: "smoke-client",
    redirect_uri: "http://127.0.0.1:9/callback",
  }),
});
check("token exchange -> 200", tokenResp.status === 200, await tokenResp.clone().text());
const tokens = (await tokenResp.json()) as {
  access_token: string;
  refresh_token: string;
  expires_in: number;
};
check("tokens issued", tokens.access_token.startsWith("access_") && tokens.expires_in === 900);

const replay = await fetch(`${BASE}/oauth/token`, {
  method: "POST",
  headers: { "content-type": "application/x-www-form-urlencoded" },
  body: new URLSearchParams({
    grant_type: "authorization_code",
    code,
    code_verifier: verifier,
    client_id: "smoke-client",
    redirect_uri: "http://127.0.0.1:9/callback",
  }),
});
check("code is single-use", replay.status === 400);

const me = await fetch(`${BASE}/api/me`, { headers: { authorization: `Bearer ${tokens.access_token}` } });
check("/api/me accepts the access token", me.status === 200, `got ${me.status}`);

const refreshedResp = await fetch(`${BASE}/oauth/token`, {
  method: "POST",
  headers: { "content-type": "application/x-www-form-urlencoded" },
  body: new URLSearchParams({
    grant_type: "refresh_token",
    refresh_token: tokens.refresh_token,
    client_id: "smoke-client",
  }),
});
check("refresh -> 200", refreshedResp.status === 200);
const refreshed = (await refreshedResp.json()) as { access_token: string; refresh_token: string };
check("refresh rotates both tokens", refreshed.access_token !== tokens.access_token && refreshed.refresh_token !== tokens.refresh_token);

const staleRefresh = await fetch(`${BASE}/oauth/token`, {
  method: "POST",
  headers: { "content-type": "application/x-www-form-urlencoded" },
  body: new URLSearchParams({
    grant_type: "refresh_token",
    refresh_token: tokens.refresh_token,
    client_id: "smoke-client",
  }),
});
check("rotated-away refresh token is rejected", staleRefresh.status === 400);

// --- SSE ----------------------------------------------------------------------
{
  const ctrl = new AbortController();
  const resp = await fetch(`${BASE}/events`, { signal: ctrl.signal });
  check("SSE content type", (resp.headers.get("content-type") ?? "").includes("text/event-stream"));
  const reader = resp.body!.getReader();
  const decoder = new TextDecoder();
  let buf = "";
  const deadline = Date.now() + 5000;
  while (!buf.includes("event: tick") && Date.now() < deadline) {
    const { value, done } = await reader.read();
    if (done) break;
    buf += decoder.decode(value);
  }
  ctrl.abort();
  check("SSE ready + tick events arrive", buf.includes("event: ready") && buf.includes("event: tick"), buf);
}

// --- WebSocket ------------------------------------------------------------------
await new Promise<void>((resolve, reject) => {
  const ws = new WebSocket(`${BASE.replace("http", "ws")}/ws`);
  const timer = setTimeout(() => reject(new Error("websocket timed out")), 5000);
  ws.onopen = () => ws.send("ping");
  ws.onmessage = (ev) => {
    const data = String(ev.data);
    if (data === "pong") {
      clearTimeout(timer);
      ws.close();
      resolve();
    }
  };
  ws.onerror = () => {
    clearTimeout(timer);
    reject(new Error("websocket error"));
  };
});
check("websocket ping -> pong", true);

// --- Cleanup ------------------------------------------------------------------
const del = await fetch(`${BASE}/api/items/${item.id}`, { method: "DELETE" });
check("delete item -> 204", del.status === 204, `got ${del.status}`);

console.log("smoke ok");
