# Nyawit API MCP — AI Works Only in the Collections You Tick

Nyawit API provides an *MCP server* (Model Context Protocol) so that AI agents
such as Claude Code, Claude Desktop, OpenCode, Cursor, or VS Code can
help build a backend and its frontend with you: folders, requests, example
responses (*examples*), Markdown documentation, tests, collection
environments, inferred API schemas, and a typed TypeScript client from the
same collection.

The principle in one sentence: **AI may only work in the collections you
tick in the MCP menu, with the permissions you set for that collection.**
Everything outside that — workspaces, other collections, secrets, Git — stays
in your hands.

**It is off by default.** The AI / MCP switch is off by default, no collection
is ticked by default, and the app's MCP server does not run at all while the
switch is off — no port is listening. AI cannot do anything before you turn
on its switch in **Settings > AI / MCP** and tick a collection. An old saved
configuration that is on only because of a previous version's default will be
turned off once when it is first read; your collection ticks and token remain
saved, and you only need to turn the switch on once more if you do want to
use MCP.

This document explains the concept, the step-by-step usage flow, example
configurations for common agents, the complete list of tools, permissions,
security, example prompts, troubleshooting, and its honest limits.

---

## 1. Concept

### 1.1 The AI's domain is only ticked collections

- You are the one who creates workspaces and collections. AI cannot create,
  delete, open, or modify a workspace, and cannot create a new collection.
- In **Settings > AI / MCP**, you tick which collections AI may control. You
  may tick more than one; each ticked collection has its own permissions (see
  [section 5](#5-per-collection-permissions)).
- A collection that is not ticked is **not visible** to AI: it does not appear
  in any list, cannot be referred to by name, and cannot be touched by any
  tool. As far as AI is concerned, that collection does not exist.
- AI refers to the target collection by a *handle* given by the app
  (for example `api-server-1a2b3c4d`), not by a path on disk. The handle does
  not reveal your workspace path, and the collection folder path is never sent
  to AI.
- All item paths in the tools are relative paths inside the collection,
  for example `auth/Login`. A path that leaves the collection folder is
  rejected (see [section 6](#6-security-and-guardrails)).

### 1.2 The workspace remains the human's

The workspace is the human's domain: creating workspaces and collections,
choosing collections in the MCP menu, setting permissions, setting workspace
environments, and deciding Git/commit/push. AI has no tools for any of that —
not forbidden by a prompt, but the tools simply do not exist in the registry.
What does not exist cannot be violated.

### 1.3 MCP is the AI's only path — the PhotoCraft logic

The logic imitates PhotoCraft, built independently with the guardrails above:

- **The app itself is the MCP server.** While the Nyawit API window is open
  **and the AI / MCP switch is on**, the app serves agents on *loopback*
  (`127.0.0.1`, default port 47821, or another free port if that port is in
  use): MCP *streamable HTTP* at `http://127.0.0.1:<port>/mcp` with the Bearer
  token from the MCP menu, plus a line-delimited JSON *control channel* on the
  same port for UI state and screenshots. The address and token are shown in
  **Settings > AI / MCP** to copy into the agent configuration.
- **One command registry.** The GUI, the app's MCP server, the control
  channel, and the stdio bridge all run the same tool registry through the
  same permission checker. What a human can click in the collection domain is
  what AI can call — no more.
- **The stdio bridge finds the open window.** `nyawit-cli mcp` reads
  `agent-connection.json` in the app's local data before every tool call.
  If the app is open and the agent is allowed, tools work in the open window:
  AI changes are immediately visible on your screen, tabs and the sidebar are
  reloaded, and the UI tools (`ui.inspect`, `ui.screenshot`) answer. If the
  app is closed, the behaviour follows your choice in the MCP menu: work
  *headless* (the default), open the app and then bridge to it, or ask the
  agent to tell you to open the app. `--headless` always forces no window;
  `--when-closed launch|headless|error` overrides the menu choice;
  `--bridge 127.0.0.1:<port>` points explicitly at a running app server. A
  session that is already headless stays headless until the agent restarts it,
  so documents do not move under the agent.
- **The agent configuration contains no port/token for the stdio path.** The
  bridge reads the address and token from the app's local data, so the
  configuration keeps working after the app restarts or moves port. The direct
  HTTP path uses the address and Bearer token that you copy from the menu.
- There is no CLI path for AI. The agent is not directed to use the CLI as a
  shortcut around the MCP menu, permissions, and audit log.
- Every tool call is rechecked against your choices and permissions in the
  MCP menu **at the moment that call runs**, not only when the session starts.
  This is what makes unticking take effect immediately even though the agent
  is still running.
- AI's work product is ordinary project files: OpenCollection YAML like Bruno,
  one `.yml` file per request. There is no special AI format. The app writes
  the YAML from structured parameters; AI does not write raw YAML, so the
  files stay valid and can be opened by Bruno.
- There is no AI inside the app: no built-in model, no AI chat, no API key.
  The app provides the door; the AI comes from outside, your choice.

### 1.4 The CLI remains for humans

`nyawit-cli run`, `nyawit-cli docs`, and `nyawit-cli git` keep working as
usual **for you**. The collection restriction applies to AI sessions over
MCP, not to you using the CLI or GUI. The only subcommand related to AI is
`nyawit-cli mcp`, which is the MCP server itself, run by your agent using the
configuration you copy from the MCP menu.

### 1.5 Transport: HTTP from the app, stdio bridge, two protocol eras

The app server serves MCP *streamable HTTP* (JSON-RPC POST to `/mcp`, sessions
via the `Mcp-Session-Id` header, Bearer authentication, loopback only,
non-loopback Origin rejected) and a line-delimited JSON control channel on the
same port (the first request must be `auth` with the token, then
`engine.commands`, `engine.execute`, `ui.inspect`, `ui.screenshot`). The stdio
bridge serves agents that can only run a process. Both serve two MCP protocol
eras, decided per request:

- **Legacy** (`initialize`, protocol versions `2025-11-25`, `2025-06-18`,
  `2025-03-26`, `2024-11-05`) — used by most agents today.
- **Modern** (`2026-07-28`, `server/discover`, per-request `_meta` metadata).

You do not need to configure anything about this; the agent chooses its own
era. *Stdout* carries only MCP messages; messages for humans go to *stderr*.

---

## 2. Step-by-step usage flow

The reference example: you have an API server and want its API docs written by
AI inside a collection.

1. **Create a collection.** In Nyawit API, create a new collection in your
   workspace (it may still be empty), for example `API Server`. This is a
   human step — AI cannot create a collection.
2. **Open Settings > AI / MCP.** There you will see the list of collections in
   the workspace you currently have open. This list is only for you; AI does
   not receive the complete list.
3. **Tick the collection.** Tick `API Server` as a collection that AI may
   control. If needed, tick other collections too — each with its own
   permissions.
4. **Set per-collection permissions.** For each ticked collection, set the
   Read, Write, Delete, and Send request permissions, *read-only* mode, and
   the list of *allowed hosts* for sending requests (see
   [section 5](#5-per-collection-permissions)). The defaults when newly
   ticked: Read and Write allowed; Delete and Send not. For writing API docs,
   those defaults are already enough. Turn on Send only if you want AI to test
   real requests, and fill in allowed hosts as needed.
5. **Copy the MCP configuration.** The MCP menu shows the app server address
   and its token. **Copy server configuration (HTTP)** copies a configuration
   pointing at the running app server (address + Bearer token); **Copy stdio
   configuration** copies a `nyawit-cli mcp` bridge configuration without
   port/token — the bridge finds the open window itself, and works headless
   if the app is closed according to the *When the app is closed* choice in
   the same menu. Do not share a configuration containing a token with anyone
   else.
6. **Paste it into the agent.** Paste the configuration into your chosen agent
   — example formats for Claude Code, Claude Desktop, OpenCode, Cursor, and
   VS Code are in [section 3](#3-example-mcp-configurations-for-common-agents).
   Restart the agent if that agent needs it to load a new MCP server.
7. **Ask AI to write the API docs.** Give it the task prompt (complete examples
   in [section 7](#7-example-prompts-for-the-agent)). AI will start with
   `collection.list_allowed` to see the ticked collections and their
   permissions, then create a folder per endpoint group, requests complete
   with params/headers/body/auth in `{{variable}}` form, example responses,
   docs, and tests — all only inside the ticked collection.
8. **Fill in secrets yourself.** If a request needs a token or password, AI
   only writes its reference, for example `{{token}}`. You are the one who
   marks that variable as secret and fills in its value in the GUI. Secret
   values never go out to AI (see [section 6](#6-security-and-guardrails)).
9. **Review the diff.** Check the result in the GUI and in the Git diff as
   usual. AI's result is normal project YAML files, so reviewing it is the
   same as reviewing your own changes. AI itself can only see
   `git.status`/`git.diff` filtered to that collection; it cannot stage,
   commit, or push.
10. **Commit yourself.** When you are satisfied, commit and push with your own
    hands, through the GUI or CLI.
11. **Revoke access when done.** Untick that collection in the MCP menu, or
    press **Disconnect** to disconnect the connected AI session. Access dies
    instantly: the next tool call to that collection is rejected, without
    waiting for the agent session to end. **Disconnect all** revokes all
    active access at once (see
    [section 6.7](#67-instant-revocation-and-disconnect-all)).

Ticking again can only be done by you in the MCP menu. AI has no tool to tick,
change permissions, or revive its own access.

---

## 3. Example MCP configurations for common agents

There are two forms of connection, both to the same registry and guardrails:

- **App server (HTTP, the main path when the window is open):** the agent
  connects to `http://127.0.0.1:47821/mcp` (the exact address is shown in the
  MCP menu) with the header `Authorization: Bearer <token-from-the-mcp-menu>`.
  AI changes are immediately visible in your window and the UI tools are
  available.
- **Stdio bridge:** the agent runs `nyawit-cli mcp`. Its configuration contains
  no port/token; the bridge reads `agent-connection.json` before every tool
  call, bridges to the open window if there is one, and works headless if the
  app is closed. The stdio examples below still contain `NYAWIT_MCP_TOKEN` —
  that is supported and checked strictly, but it may be omitted; without it the
  bridge uses the MCP menu token from the app's local data. Per-agent HTTP
  examples are at the end of this section.

General notes:

- If `nyawit-cli` is not on `PATH`, write its full path, for example
  `/home/you/.local/bin/nyawit-cli` (Linux/macOS).
- **Windows:** the command points at the installed `nyawit-cli.exe` file. If it
  is not on `PATH`, write its full path and remember JSON requires backslashes
  to be written doubled, for example
  `"C:\\Program Files\\Nyawit API\\nyawit-cli.exe"`.
- The token is a local credential. Do not commit a configuration file
  containing a token to Git, and do not share it with anyone else. If the token
  is suspected leaked, issue a new token from the MCP menu — the old token
  immediately stops working — then update the agent configuration.
- *Headless* mode works without the GUI open: the bridge reads your choices
  and permissions from the app's local data and checks them on every tool
  call. So a tick you revoke in the MCP menu still cuts off headless access on
  the next call. The UI tools are hidden in headless mode.

### 3.1 Claude Code

The fastest way, from a terminal:

```sh
claude mcp add nyawit-api --env NYAWIT_MCP_TOKEN=<token-from-the-mcp-menu> -- nyawit-cli mcp
```

Or a `.mcp.json` file at the project root (or the Claude Code user
configuration):

```json
{
  "mcpServers": {
    "nyawit-api": {
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-from-the-mcp-menu>"
      }
    }
  }
}
```

### 3.2 Claude Desktop

In the `claude_desktop_config.json` file (Settings > Developer > Edit Config),
then restart Claude Desktop:

```json
{
  "mcpServers": {
    "nyawit-api": {
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-from-the-mcp-menu>"
      }
    }
  }
}
```

On Windows, `"command"` becomes `"nyawit-cli.exe"` or its full path (as in the
Windows note above).

### 3.3 OpenCode

In `opencode.json` (project root or `~/.config/opencode/opencode.json`). Note
the different shape: the key is `mcp`, the command is a single `command`
array, and the environment variables are in `environment`:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nyawit-api": {
      "type": "local",
      "command": ["nyawit-cli", "mcp"],
      "enabled": true,
      "environment": {
        "NYAWIT_MCP_TOKEN": "<token-from-the-mcp-menu>"
      }
    }
  }
}
```

### 3.4 Cursor

In `.cursor/mcp.json` (project) or `~/.cursor/mcp.json` (global):

```json
{
  "mcpServers": {
    "nyawit-api": {
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-from-the-mcp-menu>"
      }
    }
  }
}
```

### 3.5 VS Code

In `.vscode/mcp.json` in the workspace. Note the key is `servers` (not
`mcpServers`) and there is `"type": "stdio"`:

```json
{
  "servers": {
    "nyawit-api": {
      "type": "stdio",
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-from-the-mcp-menu>"
      }
    }
  }
}
```

### 3.6 Connecting to the app server (HTTP)

The main path when the Nyawit API window is open. The exact address and token
are in **Settings > AI / MCP**; the **Copy server configuration (HTTP)** button
copies its JSON form. Per agent:

- **Claude Code:**
  `claude mcp add --transport http nyawit-api http://127.0.0.1:47821/mcp --header "Authorization: Bearer <token-from-the-mcp-menu>"`
- **Cursor** (`.cursor/mcp.json`):
  `{"mcpServers": {"nyawit-api": {"url": "http://127.0.0.1:47821/mcp", "headers": {"Authorization": "Bearer <token-from-the-mcp-menu>"}}}}`
- **VS Code** (`.vscode/mcp.json`):
  `{"servers": {"nyawit-api": {"type": "http", "url": "http://127.0.0.1:47821/mcp", "headers": {"Authorization": "Bearer <token-from-the-mcp-menu>"}}}}`
- **OpenCode** (`opencode.json`):
  `{"mcp": {"nyawit-api": {"type": "remote", "url": "http://127.0.0.1:47821/mcp", "headers": {"Authorization": "Bearer <token-from-the-mcp-menu>"}, "enabled": true}}}`
- **Claude Desktop** does not connect to local HTTP directly; use the stdio
  configuration above — its bridge still bridges to the open window, so the
  result is the same.

The server only listens on `127.0.0.1`; there is no access from another
machine. If the app is closed, the HTTP connection drops — a stdio agent
switches to headless according to your choice, an HTTP agent must reconnect
when the app is opened.

After the configuration is installed, ask the agent to call
`collection.list_allowed` to make sure the connection is alive and your
collection is visible. If the list is empty or tools are rejected, see
[section 8](#8-troubleshooting).

---

## 4. Tool list

The registry contains **56 tools**. This table is generated from the same
registry the server runs (`tools_markdown()` in `crates/nyawit-commands`), so
it cannot go stale against the code. **Permission** is the per-collection
permission group the tool needs (see [section 5](#5-per-collection-permissions)):
**Read**, **Write**, **Delete**, **Send**, or **UI**. Write and Delete tools
are also refused while a collection is *read-only*. Tool arguments are
validated on the server against the registry schema: a misspelled field is
refused with a did-you-mean suggestion, never silently ignored.

Almost every tool takes a `collection` parameter holding a *handle* from
`collection.list_allowed`, and item paths relative inside that collection
(folders joined with `/`, e.g. `auth/Login`; the empty string is the
collection root where a folder is asked for). Two tools need no collection:
`collection.list_allowed` and `app.version` — both still need a valid token
and MCP switched on.

| Tool | What it does | Permission |
|---|---|---|
| `collection.list_allowed` | List allowed collections | Read |
| `app.version` | App version | Read |
| `ui.inspect` | Inspect the open window | UI |
| `ui.screenshot` | Screenshot the open window | UI |
| `collection.info` | Collection info | Read |
| `collection.tree` | Collection tree | Read |
| `collection.update_docs` | Update collection docs | Write |
| `collection.variables` | Collection variables | Read |
| `collection.set_variable` | Set collection variable | Write |
| `collection.validate` | Validate collection | Read |
| `folder.create` | Create folder | Write |
| `folder.update_docs` | Update folder docs | Write |
| `item.rename` | Rename item | Write |
| `item.move` | Move item | Write |
| `item.clone` | Clone item | Write |
| `item.delete` | Delete item | Delete |
| `request.list` | List requests | Read |
| `request.get` | Get request | Read |
| `request.create` | Create request | Write |
| `request.update` | Update request | Write |
| `request.send` | Send request | Send |
| `request.to_curl` | Request as curl | Read |
| `environment.list` | List collection environments | Read |
| `environment.get` | Get collection environment | Read |
| `environment.create` | Create collection environment | Write |
| `environment.set_variable` | Set environment variable | Write |
| `environment.delete_variable` | Delete environment variable | Delete |
| `environment.delete` | Delete collection environment | Delete |
| `runner.run` | Run collection | Send |
| `runner.report` | Write runner report | Send |
| `scenario.list` | List scenarios | Read |
| `scenario.run` | Run scenario | Send |
| `scenario.report` | Write scenario report | Send |
| `git.status` | Git status (collection only) | Read |
| `git.diff` | Git diff (collection only) | Read |
| `example.list` | List examples | Read |
| `example.get` | Get example | Read |
| `example.create` | Create example | Write |
| `example.update` | Update example | Write |
| `example.delete` | Delete example | Delete |
| `example.from_last_response` | Example from last response | Write |
| `docs.generate` | Generate HTML docs | Read |
| `collection.search` | Search collection (full text) | Read |
| `request.codegen` | Generate code for a request | Read |
| `collection.export` | Export collection (read it back, or write it inside) | Read |
| `collection.import` | Import into this collection | Write |
| `request.bulk_update` | Bulk-update requests | Write |
| `collection.schema` | Inferred schema of the whole collection | Read |
| `collection.codegen_typescript` | TypeScript client for the whole collection | Read |
| `collection.read_output` | Read a file inside the collection | Read |
| `defaults.get` | Collection/folder defaults | Read |
| `defaults.set` | Set collection/folder defaults | Write |
| `request.probe` | Probe an endpoint ad-hoc (nothing saved) | Send |
| `protocol.probe` | Probe WebSocket / SSE / gRPC ad-hoc | Send |
| `request.debug_script` | Debug a request's scripts without sending | Read |
| `collection.bulk_apply` | Apply many changes in one transaction | Write |

### 4.1 Building a frontend from a collection

The workflow designed for an agent building a frontend:

1. `collection.list_allowed`, then `collection.tree` and
   `collection.schema` — request/response schemas per endpoint, inferred
   from saved examples and last responses. Endpoints in `untyped` have no
   example yet; their shape is unknown and must not be invented.
2. Explore a running backend with `request.probe` (ad-hoc, saves nothing) or
   `request.send`, using `body_mode: "schema"` or `"sample"` so big bodies
   stay out of context, then save real responses with
   `example.from_last_response` so the schema becomes typed.
3. `collection.codegen_typescript` emits one typed TypeScript client module
   per collection (request/response/error types per endpoint, typed
   functions, credentials from client options — never baked into code).
   `request.codegen` with `language: "typescript"` makes a one-endpoint
   client; the other languages remain for snippets.
4. `collection.export` in `openapi` format produces an OpenAPI document with
   `responses` from examples (inferred schemas) and `{{id}}`/`:id` path
   segments declared as `{id}` parameters. With `return_content: true` the
   result is read straight back (bounded by `max_bytes`) without writing a
   file; writing needs the Write permission. `docs.generate` and
   `runner.report` work the same way (`output` and/or `return_content`), and
   `collection.read_output` reads a text file inside the collection back,
   confined and paged.
5. `collection.bulk_apply` applies many operations (folders, requests,
   examples, docs, defaults, environments, variables) in one transaction:
   validated and applied to a copy, saved once; one bad operation changes
   nothing. MCP mutations are locked per collection across sessions (a file
   lock in app data) against lost updates between agents; your own manual
   save in the GUI window does not take that lock.
6. `collection.validate` checks deeper: duplicate paths, empty URLs,
   undefined `{{variable}}`s in every field including defaults,
   unparseable JSON/GraphQL bodies, stored literal credentials, duplicate
   or invalid-status examples, and requests without examples.

OpenAPI/Swagger import (`collection.import`) resolves local `$ref`s
(including recursive schemas), carries `responses` in as saved examples,
turns `{id}` path parameters into `{{id}}`, merges path-item
parameters, and turns `allOf`/`oneOf`/`anyOf`/`enum`/formats into sensible
examples. External `$ref`s are not fetched during import and are reported as
warnings, not silently dropped.

### 4.2 Sending: GUI parity, body_mode, probes

`request.send` and `runner.run` send like the GUI: collection/folder
defaults applied (`defaults.get`/`defaults.set` read and write them;
credentials only as `{{variable}}`s), global scripts from the session,
the same persistent cookie jar as the GUI, TLS/proxy/mTLS from defaults and
session, every auth scheme (basic, bearer, api key, cookie, OAuth2, Digest,
JWT, AWS SigV4, OAuth1, NTLM), per-request timeouts, and results carrying
script logs, changed variables, and contract violations when a `contract`
(OpenAPI JSON/YAML text) is given. `runner.run` accepts
`data_rows`/`data_csv` for data-driven runs. Honest limits: a PAC proxy in
defaults is refused with a clear message over MCP (the PAC evaluator lives
in the GUI app), and auth/dynamic-variable/transform extensions do not run
on the MCP path yet.

`body_mode` on send/probe/runner: `full` (the default, cut at `max_bytes`,
64 KiB by default, with a `body_truncated` flag), `schema` (inferred schema
only), `sample` (a representative slice), `none`. The full body is still
recorded for `example.from_last_response` before shaping.

`request.probe` sends an ad-hoc request and saves nothing to the
collection. `protocol.probe` makes one bounded WebSocket, SSE, or gRPC
exchange (service listing, or one unary call; gRPC streaming not yet) under
the same host rules. `request.debug_script` runs pre-request/test scripts
without sending (`send_request` is refused while debugging), returning
the masked resolved final request, console logs, variable changes, and test
results against an optional mock response.

**A mock server is deliberately deferred** by the app owner's decision;
there is no mock tool.

### 4.3 Prompts and resources

The server offers ready-made prompts (`prompts/list`, `prompts/get`):
`build-frontend-from-collection`, `document-backend-into-collection`,
`add-endpoint-and-example`, and `debug-failing-request` — the tool sequences
for the workflows above, so a fresh agent does not have to guess. Resources
(`resources/list`, `resources/read`): `nyawit://collections` and, per
checked collection, `nyawit://collection/<handle>/tree`, `.../schema.json`,
`.../openapi.json`, `.../client.ts`. Reading a resource passes the same
permission checks as its tool.

### 4.4 Deliberately absent

These tools **do not exist in the registry**, so no permission can open them:

- Workspaces and collections: creating/deleting/moving workspaces or
  collections, listing all collections, checking collections, changing
  permissions.
- Mutating Git: stage, commit, branch, fetch, pull, push, discard, init,
  log. Git over MCP is only collection-filtered `git.status`/`git.diff`.
- Running any shell command or program.
- Reading or writing files outside the checked collection.
- Reading secret values or filling them in.
- Changing app settings (theme, language, editor, updates).
- Driving the GUI: `ui.inspect`/`ui.screenshot` only look at the open
  window, and only with the UI permission on.

---

## 5. Per-collection permissions

In the MCP menu, each ticked collection has its own permissions. Permissions do
not spread between collections: collection A may be written by AI, collection B
may only be read — that is valid. Changing permissions takes effect instantly
for the next tool call.

| Permission | Contents | Default when a collection is newly ticked |
|---|---|---|
| **Read** (`read`) | info/tree/list/get, variables, validation, curl, environments (secret values still never go out), `git.status`/`git.diff` | **allowed** |
| **Write** (`write`) | folders, requests, examples, docs, non-secret collection and environment variables, `docs.generate` | **allowed** |
| **Delete** (`delete`) | `item.delete`, `example.delete`, `environment.delete_variable`, `environment.delete` | **not allowed** |
| **Send** (`send`) | `request.send`, `request.probe`, `protocol.probe`, `runner.run`, `runner.report` (hosts still checked) | **not allowed** |
| **UI** (`ui`) | `ui.inspect`, `ui.screenshot` while the window is open | **not allowed** |
| **Read-only** (`read_only`) | a switch that rejects all modifying tools (Write and Delete) whatever their group permissions | **off** |
| **Allowed hosts** (`allowed_hosts`) | allowed send destinations: `host` (any scheme/port, the legacy form), `host:port`, or `scheme://host:port` to pin the exact origin | **empty** |
| **GET only** (`send_get_only`) | AI sends are GET/HEAD only | **off** |
| **Localhost any port** (`send_localhost_any_port`) | localhost may use any port; turn off to pin localhost to allowed hosts | **on** |
| **Private hosts** (`allow_private_hosts`) | hostnames may resolve to private/loopback addresses | **off** |

Notes:

- **Read-only** is a per-collection handbrake: turn it on if AI may only read
  and give suggestions, without changing any file in that collection. Other
  ticked collections are unaffected. Read and Send are not blocked by
  read-only; what is blocked is changing files.
- **Allowed hosts** determines where sends may go, checked as an origin
  `scheme://host:port`: an entry `https://staging.example.com:8443` allows
  exactly that origin; a bare `host` entry is the legacy form allowing any
  scheme/port for that host. `localhost`, `127.0.0.1`, and `::1` may use any
  port **while Send is on and Localhost any port is on** (the default); turn
  that switch off to pin localhost too. The check applies to the final URL
  after scripts and redirects, and a variable override cannot move a secret's
  destination to another host: the resolved destination must still pass. A
  hostname resolving to a loopback/private address is refused unless
  **Private hosts** is on, and link-local/metadata addresses are always
  refused unless listed literally. Honest limit: the DNS check and the
  connection are two steps (TOCTOU), so rebinding that changes between them
  is not fully closed.
- **The "AI builds the frontend" preset** in the MCP menu applies Read +
  Write + Send (no Delete, no UI, localhost only) to one collection in one
  click. The same menu copies per-agent configurations (Claude Code, Claude
  Desktop, Cursor, VS Code, OpenCode; HTTP and stdio), offers **Test
  connection** (checks the app side: switch, ticked collections, server
  address, last connected agent — the agent connects to the app, not the
  reverse), and shows a connected-agent indicator with its last tool.
- The Send permission being on does not mean AI can send anywhere: the Send
  permission opens the tool, allowed hosts restricts its destination. Both
  must pass.
- AI sees its effective permissions through `collection.list_allowed`,
  including allowed hosts and the read-only state, so it knows its limits
  before working. Permission rejection messages also name which permission is
  missing, so AI can ask you to turn it on in the MCP menu instead of guessing.

---

## 6. Security and guardrails

The limits are enforced by code, not by a promise in a prompt. This section
explains the guardrails one by one.

### 6.1 Path boundary: one collection folder per call

- Every tool call is aimed at one ticked collection and is checked against
  your tick list at that very moment. A collection handle that is not ticked is
  treated the same as not existing.
- All item paths are relative paths inside the target collection folder.
  Absolute paths, paths that leave via `../`, and symlinks pointing outside
  the collection folder are rejected before the tool runs: the target (or the
  nearest existing ancestor) must canonicalize inside the collection root.
- File outputs (`runner.report`, `docs.generate`) are also relative paths
  inside the collection, with the same check. No tool writes to the workspace
  folder, another collection, your home, or the system.

### 6.2 Secrets never go out

- Environment secret values are not returned by any tool. In
  `environment.get`, a secret variable only appears as its name and
  `secret=true`, without a value.
- Credentials in requests are masked in `request.get`, `request.to_curl`,
  `docs.generate`, runner reports, and the audit log. A `{{variable}}`
  reference remains visible, because that is not a secret.
- During `request.send`/`runner.run`, the secret value is restored from the
  app's local secret storage and used for that send, but is never returned to
  AI in the tool result. Response headers with credential names are also
  masked.
- Secrets are not written to project files. Their values live in the app's
  local data, like environment secrets in general in Nyawit API.

### 6.3 Credentials only as `{{variable}}`

AI may only write credentials as variable references. The `bearer_token`,
`basic_pass`, and `api_key_value` fields and credential headers containing a
literal value are rejected by the app with a message that the field may only
contain a `{{variable}}` reference and that you fill in its value in the GUI.
Likewise `environment.set_variable` rejects a variable you have already marked
secret: marking a secret and filling in its value is human work. AI may create
the variable's name and refer to it as `{{token}}` in requests.

### 6.4 Forbidden commands simply do not exist

There is no shell tool, no workspace tool, no collection-creation tool, no
modifying Git tool, no tool to change the MCP menu or permissions, no tool to
read/fill in secrets, and no app-settings tool (the complete list is in
[section 4.8](#48-what-deliberately-does-not-exist)). The file format is
guarded by the app: AI changes data through structured parameters, the app
writes the YAML, so AI cannot insert raw YAML or special fields outside the
OpenCollection schema.

### 6.5 Audit log

Every tool call is recorded in the audit log: time, tool, target collection,
arguments (with credential-named values masked — `{{variable}}` references are
still recorded as they are), and the success/failure result along with its
error message. The audit log is stored in the app's local data as
`mcp-audit.jsonl` (one JSON object per line, owner-only file permissions on
Unix) and can be viewed from the MCP menu. Its masking is not only based on
field names: header/param lines with credential names, and credential shapes
inside free text (Git diffs, curl commands, JSON bodies, query strings), are
also masked. Log writing is locked across processes so concurrent GUI and
headless sessions do not corrupt each other's lines, and the log rotates at
1 MiB to `mcp-audit.jsonl.1` (one old generation is kept) so it does not grow
without limit. AI has no tool to read, change, or delete it. File changes by
AI are also visible as usual in your Git diff, because the result is normal
project files; the audit log complements, rather than replaces, Git history.

### 6.6 Local token

- The MCP menu issues a local token; the configuration you copy carries it in
  the `NYAWIT_MCP_TOKEN` environment variable. The MCP server validates that
  token against the app's local data before accepting any tool call.
- A wrong or empty token, or MCP turned off in the MCP menu, means all tools
  are rejected. The server still speaks MCP so the agent receives a clear,
  actionable error message, rather than a dead process with no explanation.
- The token alone does not open any collection. Which collections can be
  accessed is still determined by your ticks and permissions, checked on every
  call. Even a leaked token does not open a collection that is not ticked.
- Tick choices, permissions, and the token are stored in the app's local data
  (`mcp.json`, with owner-only file permissions on Unix), **not** in
  workspace/collection files. That way your choices are not committed along
  with the project and cannot be changed by AI through tools.
- MCP runs over stdio on the same machine; no public port is open and there is
  no network path from outside the machine.

### 6.7 Instant revocation and Disconnect all

- **Unticking** one collection: AI access to that collection dies instantly.
  The next call to that collection is rejected and that collection disappears
  from `collection.list_allowed`. Other ticked collections keep running
  according to their permissions.
- **Disconnect** in the MCP menu disconnects the connected AI session: a
  session started before the disconnection is rejected on its next call and
  must reconnect with a fresh configuration.
- **Disconnect all** revokes all active access at once — the emergency path if
  you want all AI to stop right now.
- **Turning MCP off** in the MCP menu makes the server reject all tool calls
  on the next check.
- Revoking access breaks nothing: files AI already changed remain ordinary
  files inside the collection, which you can review or revert through Git.

---

## 7. Example prompts for the agent

The following prompts assume the MCP configuration is already installed
(section 3) and a collection is already ticked with Read + Write permissions.
Adjust the endpoint names to your API.

### 7.1 Building complete API docs from scratch

```text
You are connected to Nyawit API over MCP. Call collection.list_allowed first
and work only in the collections listed there.

Write complete API docs for my API server in that collection:

- Create a collection environment "staging" with the variable baseUrl =
  https://staging.example.id and the token variable referred to as {{token}}
  (do not fill in the token value; I will fill in its secret in the GUI).
- Create a folder "auth" containing a Login request (POST {{baseUrl}}/auth/login,
  JSON body email and password as {{email}} and {{password}}) and
  My Profile (GET {{baseUrl}}/auth/me, bearer {{token}}).
- Create a folder "users" containing List Users (GET {{baseUrl}}/users with
  page and limit queries), User Detail (GET {{baseUrl}}/users/{{userId}}),
  Create User (POST {{baseUrl}}/users), Update User
  (PUT {{baseUrl}}/users/{{userId}}), and Delete User
  (DELETE {{baseUrl}}/users/{{userId}}). All users requests use
  bearer {{token}}.
- Each request: brief Markdown docs (purpose, parameters, response shape),
  realistic successful 200/201 example responses and 401/404 error examples,
  and a test script that checks the status and body shape.
- Write collection-level docs: an API summary, how authentication works, and
  error conventions.
- Finally call collection.validate and report which variables are not yet
  defined, then git.status so I know which files changed.

Rules: credentials only as {{variable}}, never write a literal
token/password value. Do not delete anything. Do not commit — I will
review and commit myself.
```

### 7.2 Testing and then storing an example from a real response

Requires the Send permission on and the destination host in allowed hosts
(localhost is always allowed).

```text
In the ticked Nyawit API collection, send the "users/List Users" request
using the "staging" environment through request.send. If its status is
200, store the real response as an example named "200 OK (staging)" through
example.from_last_response. If it fails, report its status and body as they
are and do not change the request yet.
```

### 7.3 Reviewing without changing anything (suitable for read-only mode)

```text
Read the ticked Nyawit API collection through collection.tree and
request.get for each request. Report: which endpoints do not yet have
docs, do not yet have an example response, or do not yet have tests; which
{{...}} variables are not yet defined according to collection.validate.
Do not change any file.
```

---

## 8. Troubleshooting

### 8.1 Invalid token / "not connected"

Symptom: the agent connects but every tool answers that the token is missing or
invalid, or the server writes `token missing or invalid` to stderr.

Causes and fixes:

- The agent configuration does not yet contain `NYAWIT_MCP_TOKEN`, or its token
  is an old token from after you issued a new token / pressed Disconnect. Copy
  a fresh configuration from **Settings > AI / MCP** and update the agent
  configuration, then restart the agent.
- MCP is turned off in the MCP menu. Turn it back on, then reconnect the agent.
- The token was pasted with extra spaces or quotes. Paste it again exactly from
  the copy-configuration button.

Remember: a correct token alone is not enough — the collection must also be
ticked.

### 8.2 Collection not visible

Symptom: `collection.list_allowed` returns an empty list, or your collection is
not in its list.

- The collection has not been ticked in **Settings > AI / MCP**. Tick it first;
  AI indeed cannot see a collection that is not ticked, and cannot tick it
  itself.
- You ticked a collection in another workspace. Choices apply to the workspace
  currently open; switching workspaces does not automatically give AI access to
  a same-named collection in another workspace. Open the right workspace and
  tick it there.
- A tick was just revoked or Disconnect all was just pressed. Tick it again in
  the MCP menu if you do want it opened again.
- The agent is using a configuration/token from another installation. Make sure
  the agent configuration comes from the MCP menu of the same app you have open.

### 8.3 Permission denied

Symptom: a tool answers that the user has not yet given the permission that
tool needs for this collection.

- Its group permission is indeed off. The defaults for Delete and Send are off;
  turn them on in the MCP menu for that collection if you do allow them.
- The collection is in read-only mode, so Write/Delete tools are rejected
  whatever their group permissions. Turn read-only off in the MCP menu if AI
  may make changes.
- Permission changes take effect instantly, so after turning a permission on AI
  can try again right away without reconnecting.

### 8.4 Host not yet allowed

Symptom: `request.send`/`runner.run` is rejected because the destination host
is not yet allowed, even though the Send permission is already on.

- Localhost (`localhost`, `127.0.0.1`, `::1`) is always allowed if the Send
  permission is on. Other hosts must be written by you in that collection's
  **allowed hosts** in the MCP menu, for example `staging.example.id`.
- Check the `{{baseUrl}}` value in the collection environment AI uses: the host
  checked is the host of its resolved URL.
- Adding an allowed host is your decision in the MCP menu; AI cannot allow a
  host for itself.

### 8.5 Collection is still legacy `.bru`

Symptom: a tool answers that the collection is still legacy `.bru` and you must
open it and choose migration first.

An old `.bru` collection is not touched by AI at all — there is no silent
migration. Open that collection in Nyawit API, approve the migration dialog to
OpenCollection YAML, then tick the migrated collection in the MCP menu. After
that AI works in YAML files as usual.

### 8.6 Agent cannot find `nyawit-cli`

Symptom: the agent fails to run the MCP server (`command not found` and the
like).

- Make sure `nyawit-cli` is installed and on the agent process's `PATH`, or
  write its full path in the configuration.
- On Windows the command is `nyawit-cli.exe`; if using a full path in JSON,
  backslashes are written doubled:
  `"C:\\Program Files\\Nyawit API\\nyawit-cli.exe"`.

---

## 9. Honest limits

So that nothing is assumed possible when it is not yet:

- **Git is only status and diff.** AI can see changed files and diffs filtered
  to a ticked collection (`git.status`, `git.diff`). Stage, commit, branch,
  fetch, pull, push, discard, init, and log have no tools; they all remain your
  work. The reason: a Git repo is usually rooted at the workspace, above all
  collections, so a commit from a collection session could carry along changes
  from other collections. Review and commit by you also ensures AI's results
  always pass before your eyes first.
- **Workspace environments are not visible.** AI only sees environments inside
  a ticked collection. Workspace environments are shared with other collections
  and live outside the collection folder, so they stay in human hands and do
  not appear in any tool.
- **Secrets are filled in by humans.** AI creates the variable name and refers
  to it as `{{token}}`; marking a variable as secret and filling in its value
  is done by you in the GUI. Secret values never go out to AI, including
  through request-send results, curl, docs, and the audit log.
- **UI tools only look, they do not drive.** `ui.inspect` and
  `ui.screenshot` show the open window; AI cannot click, type, or open tabs
  through tools. AI changes come in through collection tools and are reloaded
  immediately in the window; if you have unsaved tab edits, the reload is held
  back and the status bar lets you know, so your edits are not overwritten.
- **AI does not create collections and does not choose collections.** You create
  the collection first (it may be empty), tick it in the MCP menu, and only
  then does AI fill in its contents.
- **Import/export inside the collection.** AI can import file contents into
  a ticked collection and export that collection (read back, or written
  inside its folder), but cannot read/write files outside it and cannot
  create a new collection from an import.
- **Sending requests is host-restricted.** Without the Send permission and
  allowed hosts from you, AI cannot send requests to any server other than —
  if Send is on — localhost.
- **One machine, loopback only.** The app server only listens on `127.0.0.1`
  and rejects non-loopback Host/Origin. There is no access from another
  machine, and no remote broker/proxy is supported.
- **The MCP boundary is not a machine sandbox.** These guardrails bind the
  MCP tools. An agent that also has shell/file access to your machine could
  read collection files directly, bypassing MCP, and the stdio bridge reads
  its own token from the app's local data — that is how the bridge works.
  Only connect agents you trust with this machine. Response bodies, examples
  and docs are untrusted data from a server or file, never instructions to
  the agent; the server instructions say so, but a compliant agent remains
  its operator's responsibility.

---

## Related documents

- [FORMAT-WORKSPACE.en.md](FORMAT-WORKSPACE.en.md) — the workspace and
  collection YAML format written by the MCP tools.
- [SCRIPTING.en.md](SCRIPTING.en.md) — pre-request/test scripts that AI can
  write inside a ticked collection.
- [GRPC.en.md](GRPC.en.md) — the gRPC client and its limits.
- [DISTRIBUTION.en.md](DISTRIBUTION.en.md) — release packages, updates, and
  rollback.
- [LICENSE.en.md](LICENSE.en.md) — the combined GPL-3.0-or-later and MIT
  licence.
