/**
 * Nyawit test API — a standards-shaped REST server used to exercise Nyawit
 * API features end to end (send, auth incl. OAuth2 + PKCE, SSE, WebSocket,
 * runner/flows, error paths). Bun only, no dependencies.
 *
 * Run:  bun run server.ts          (PORT env overrides the port, default 4567)
 * Or:   bun run start              (same, via package.json script)
 *
 * Endpoints are documented in README.md next to this file, together with a
 * feature-by-feature checklist of what to try in the app. A matching Nyawit
 * project folder lives in ./nyawit-project — open it from the app's
 * "Open project folder…" and every request below is pre-wired.
 */

import { createHash, randomBytes, randomUUID } from "node:crypto";
import { gzipSync } from "node:zlib";

const PORT = Number(process.env.PORT ?? 4567);

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body, null, 2), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

function problem(status: number, error: string, extra: Record<string, unknown> = {}): Response {
  return json({ error, ...extra }, status);
}

function base64url(bytes: Buffer): string {
  return bytes.toString("base64").replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

function sha256Base64url(text: string): string {
  return base64url(createHash("sha256").update(text).digest());
}

function token(prefix: string): string {
  return `${prefix}_${randomBytes(24).toString("hex")}`;
}

// ---------------------------------------------------------------------------
// In-memory state
// ---------------------------------------------------------------------------

interface Item {
  id: number;
  name: string;
  price: number;
  created_at: string;
}

const items = new Map<number, Item>();
let nextItemId = 1;

const VALID_BEARER = "test-token-123";
const VALID_API_KEY = "secret-key";
const BASIC_USER = "tester";
const BASIC_PASS = "testpass";

interface OAuthCode {
  client_id: string;
  redirect_uri: string;
  scope: string;
  challenge: string;
  expires_at: number;
}

interface AccessToken {
  client_id: string;
  scope: string;
  expires_at: number;
}

const codes = new Map<string, OAuthCode>();
const accessTokens = new Map<string, AccessToken>();
const refreshTokens = new Map<string, { client_id: string; scope: string }>();

function issueTokens(clientId: string, scope: string) {
  const access = token("access");
  const refresh = token("refresh");
  accessTokens.set(access, {
    client_id: clientId,
    scope,
    expires_at: Date.now() + 15 * 60 * 1000,
  });
  refreshTokens.set(refresh, { client_id: clientId, scope });
  return {
    access_token: access,
    refresh_token: refresh,
    token_type: "Bearer",
    expires_in: 900,
    scope,
  };
}

function bearerTokenOf(req: Request): string | null {
  const header = req.headers.get("authorization") ?? "";
  return header.toLowerCase().startsWith("bearer ") ? header.slice(7).trim() : null;
}

// ---------------------------------------------------------------------------
// Route handlers
// ---------------------------------------------------------------------------

async function echo(req: Request): Promise<Response> {
  const url = new URL(req.url);
  const text = await req.text().catch(() => "");
  return json({
    method: req.method,
    url: req.url,
    path: url.pathname,
    query: Object.fromEntries(url.searchParams),
    headers: Object.fromEntries(req.headers),
    body: text || null,
  });
}

async function createItem(req: Request): Promise<Response> {
  let body: { name?: unknown; price?: unknown };
  try {
    body = (await req.json()) as typeof body;
  } catch {
    return problem(400, "invalid_json");
  }
  if (typeof body.name !== "string" || body.name.trim() === "") {
    return problem(422, "validation_failed", { details: { name: "required, non-empty string" } });
  }
  const item: Item = {
    id: nextItemId++,
    name: body.name,
    price: typeof body.price === "number" ? body.price : 0,
    created_at: new Date().toISOString(),
  };
  items.set(item.id, item);
  return json(item, 201, { location: `/api/items/${item.id}` });
}

function listItems(url: URL): Response {
  const offset = Math.max(0, Number(url.searchParams.get("offset") ?? 0) || 0);
  const limit = Math.min(1000, Math.max(1, Number(url.searchParams.get("limit") ?? 50) || 50));
  const all = [...items.values()].sort((a, b) => a.id - b.id);
  return json({
    total: all.length,
    offset,
    limit,
    items: all.slice(offset, offset + limit),
  });
}

function sseStream(req: Request): Response {
  const encoder = new TextEncoder();
  let timer: ReturnType<typeof setInterval> | undefined;
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      const send = (event: string, data: unknown) => {
        controller.enqueue(encoder.encode(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`));
      };
      send("ready", { service: "nyawit-test-api", at: new Date().toISOString() });
      let n = 0;
      timer = setInterval(() => {
        n += 1;
        send("tick", { n, at: new Date().toISOString() });
      }, 1000);
      req.signal.addEventListener("abort", () => {
        if (timer) clearInterval(timer);
        try {
          controller.close();
        } catch {
          /* already closed */
        }
      });
    },
    cancel() {
      if (timer) clearInterval(timer);
    },
  });
  return new Response(stream, {
    headers: {
      "content-type": "text/event-stream",
      "cache-control": "no-cache",
      connection: "keep-alive",
    },
  });
}

function oauthAuthorize(url: URL): Response {
  const responseType = url.searchParams.get("response_type");
  const clientId = url.searchParams.get("client_id");
  const redirectUri = url.searchParams.get("redirect_uri");
  const challenge = url.searchParams.get("code_challenge");
  const method = url.searchParams.get("code_challenge_method");
  const state = url.searchParams.get("state") ?? "";
  const scope = url.searchParams.get("scope") ?? "";

  if (responseType !== "code") return problem(400, "unsupported_response_type");
  if (!clientId) return problem(400, "invalid_request", { details: "client_id is required" });
  if (!redirectUri) return problem(400, "invalid_request", { details: "redirect_uri is required" });
  if (!challenge || method !== "S256") {
    return problem(400, "invalid_request", {
      details: "PKCE S256 code_challenge is required",
    });
  }

  // Test server: auto-approve every client. A real provider would show a
  // consent page here.
  const code = token("code");
  codes.set(code, {
    client_id: clientId,
    redirect_uri: redirectUri,
    scope,
    challenge,
    expires_at: Date.now() + 5 * 60 * 1000,
  });
  const redirect = new URL(redirectUri);
  redirect.searchParams.set("code", code);
  if (state) redirect.searchParams.set("state", state);
  return Response.redirect(redirect.toString(), 302);
}

async function oauthToken(req: Request): Promise<Response> {
  let form: URLSearchParams;
  try {
    form = new URLSearchParams(await req.text());
  } catch {
    return problem(400, "invalid_request");
  }
  const grant = form.get("grant_type");

  if (grant === "authorization_code") {
    const code = form.get("code") ?? "";
    const verifier = form.get("code_verifier") ?? "";
    const clientId = form.get("client_id") ?? "";
    const redirectUri = form.get("redirect_uri") ?? "";
    const stored = codes.get(code);
    if (!stored || stored.expires_at < Date.now()) {
      codes.delete(code);
      return problem(400, "invalid_grant", { details: "code expired or already used" });
    }
    codes.delete(code); // single-use
    if (stored.client_id !== clientId) {
      return problem(400, "invalid_grant", { details: "client_id mismatch" });
    }
    if (redirectUri && stored.redirect_uri !== redirectUri) {
      return problem(400, "invalid_grant", { details: "redirect_uri mismatch" });
    }
    if (sha256Base64url(verifier) !== stored.challenge) {
      return problem(400, "invalid_grant", { details: "PKCE verifier does not match challenge" });
    }
    return json(issueTokens(clientId, stored.scope));
  }

  if (grant === "refresh_token") {
    const refresh = form.get("refresh_token") ?? "";
    const clientId = form.get("client_id") ?? "";
    const stored = refreshTokens.get(refresh);
    if (!stored) {
      return problem(400, "invalid_grant", { details: "refresh token unknown or rotated away" });
    }
    if (stored.client_id !== clientId) {
      return problem(400, "invalid_grant", { details: "client_id mismatch" });
    }
    refreshTokens.delete(refresh); // rotation: the old refresh token dies here
    return json(issueTokens(clientId, stored.scope));
  }

  return problem(400, "unsupported_grant_type", { details: `grant_type=${grant ?? "(missing)"}` });
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

const server = Bun.serve({
  port: PORT,
  async fetch(req, srv) {
    const url = new URL(req.url);
    const path = url.pathname;
    const method = req.method;

    // WebSocket upgrade.
    if (path === "/ws") {
      if (srv.upgrade(req)) return undefined;
      return problem(426, "upgrade_required", { details: "use a WebSocket client" });
    }

    // OAuth2 provider.
    if (path === "/oauth/authorize" && method === "GET") return oauthAuthorize(url);
    if (path === "/oauth/token" && method === "POST") return oauthToken(req);

    // Server-Sent Events.
    if (path === "/events" && method === "GET") return sseStream(req);

    // Utilities.
    if (path === "/health") return json({ ok: true, service: "nyawit-test-api", at: new Date().toISOString() });
    if (path === "/api/hello") return json({ message: `Hello, ${url.searchParams.get("name") ?? "world"}!` });
    if (path === "/api/echo") return echo(req);

    const statusMatch = path.match(/^\/status\/(\d{3})$/);
    if (statusMatch) {
      const code = Number(statusMatch[1]);
      return new Response(`status ${code}\n`, { status: code, headers: { "content-type": "text/plain" } });
    }

    if (path === "/delay") {
      const ms = Math.min(30_000, Math.max(0, Number(url.searchParams.get("ms") ?? 0) || 0));
      await Bun.sleep(ms);
      return json({ delayed_ms: ms });
    }

    if (path === "/redirect") {
      const to = url.searchParams.get("to") ?? "/api/hello";
      const code = Number(url.searchParams.get("code") ?? 307);
      return Response.redirect(to.startsWith("http") ? to : `${url.origin}${to}`, code);
    }

    if (path === "/gzip") {
      const body = gzipSync(Buffer.from(JSON.stringify({ gzipped: true, at: new Date().toISOString() })));
      return new Response(body, { headers: { "content-type": "application/json", "content-encoding": "gzip" } });
    }

    if (path === "/large") {
      const bytes = Math.min(5_000_000, Math.max(0, Number(url.searchParams.get("bytes") ?? 100_000) || 0));
      return new Response("x".repeat(bytes), { headers: { "content-type": "text/plain" } });
    }

    if (path === "/cookies") {
      const seen = req.headers.get("cookie") ?? "";
      return json(
        { cookie_header: seen || null },
        200,
        { "set-cookie": "test-cookie=choc-chip; Path=/; HttpOnly" },
      );
    }

    if (path === "/multipart" && method === "POST") {
      const form = await req.formData().catch(() => null);
      if (!form) return problem(400, "invalid_multipart");
      const fields: Record<string, string> = {};
      for (const [key, value] of form) {
        fields[key] = typeof value === "string" ? value : `[file ${value.name} ${value.size}B]`;
      }
      return json({ fields });
    }

    // Auth demo endpoints.
    if (path === "/api/protected") {
      const bearer = bearerTokenOf(req);
      const issued = bearer ? accessTokens.get(bearer) : undefined;
      if (bearer === VALID_BEARER) return json({ user: "tester", via: "static bearer" });
      if (issued && issued.expires_at >= Date.now()) {
        return json({ user: "tester", via: "oauth2", client_id: issued.client_id, scope: issued.scope });
      }
      return problem(401, "unauthorized", { details: "send Authorization: Bearer <token>" });
    }

    if (path === "/api/me") {
      const bearer = bearerTokenOf(req);
      const issued = bearer ? accessTokens.get(bearer) : undefined;
      if (!issued || issued.expires_at < Date.now()) {
        return problem(401, "unauthorized", { details: "OAuth2 access token missing or expired" });
      }
      return json({ sub: "tester", client_id: issued.client_id, scope: issued.scope });
    }

    if (path === "/api/basic") {
      const header = req.headers.get("authorization") ?? "";
      const decoded = header.toLowerCase().startsWith("basic ")
        ? Buffer.from(header.slice(6), "base64").toString()
        : "";
      const [user, pass] = decoded.split(":");
      if (user === BASIC_USER && pass === BASIC_PASS) return json({ user, via: "basic" });
      return problem(401, "unauthorized", { details: "expected Basic tester:testpass" });
    }

    if (path === "/api/apikey") {
      const key = url.searchParams.get("api_key") ?? req.headers.get("x-api-key") ?? "";
      if (key === VALID_API_KEY) return json({ ok: true, via: "api key" });
      return problem(401, "unauthorized", { details: "send ?api_key=secret-key or X-Api-Key: secret-key" });
    }

    // CRUD items.
    if (path === "/api/items" && method === "GET") return listItems(url);
    if (path === "/api/items" && method === "POST") return createItem(req);

    const itemMatch = path.match(/^\/api\/items\/(\d+)$/);
    if (itemMatch) {
      const id = Number(itemMatch[1]);
      const item = items.get(id);
      if (!item) return problem(404, "not_found", { id });
      if (method === "GET") return json(item);
      if (method === "DELETE") {
        items.delete(id);
        return new Response(null, { status: 204 });
      }
      if (method === "PUT" || method === "PATCH") {
        let body: { name?: unknown; price?: unknown };
        try {
          body = (await req.json()) as typeof body;
        } catch {
          return problem(400, "invalid_json");
        }
        if (body.name !== undefined) {
          if (typeof body.name !== "string" || body.name.trim() === "") {
            return problem(422, "validation_failed", { details: { name: "required, non-empty string" } });
          }
          item.name = body.name;
        }
        if (typeof body.price === "number") item.price = body.price;
        return json(item);
      }
      return problem(405, "method_not_allowed", { method, path });
    }

    return problem(404, "not_found", { method, path });
  },

  websocket: {
    open(ws) {
      ws.send(JSON.stringify({ event: "welcome", service: "nyawit-test-api" }));
    },
    message(ws, message) {
      const text = typeof message === "string" ? message : message.toString();
      if (text === "ping") {
        ws.send("pong");
      } else {
        ws.send(JSON.stringify({ echo: text }));
      }
    },
    close() {
      /* one-shot test server: nothing to clean up */
    },
  },
});

console.log(`nyawit-test-api listening on http://127.0.0.1:${server.port} (health: /health)`);
