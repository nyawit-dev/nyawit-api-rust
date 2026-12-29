<p align="center">
  <img src="public/nyawit-wordmark.png" alt="Nyawit API" width="600" />
</p>

# Nyawit API

Fork of [Rustman](https://github.com/rust-man-org/rustman) by [Animesh Chaudhri](https://github.com/animeshchaudhri), rebranded to **Nyawit API** by Nyawit Dev.

---

A free and open source API client built in Rust with iced. Native, no webview.

Nothing you do in it leaves your machine.

**[Download](https://github.com/nyawit-dev/nyawit-api-rust/releases/latest)** · **[Source](https://github.com/nyawit-dev/nyawit-api-rust)**

---

## What's new in 0.12.0

0.12.0 brings the experimental branch home: free plugin panels, animated icons, and a stricter, safer `.bru` migration.

- **Free plugin panels.** Extensions can now open their own panels docked in the sidebar, the bottom panel, a main-area tab, or a dialog, declared in the manifest with `[[views]]` locations and rendered through the declarative UiTree contract — no SDK required, gated by the `ui.panel` permission, and closed immediately by Safe Mode, disable, or uninstall. Built-in panels stay exactly as they were. See [docs/PLUGIN-PANEL.md](docs/PLUGIN-PANEL.md).
- **Animated Lucide-style icons.** Every interactive icon now has light hover/press micro-motion with no new dependency and no idle redraw, and Extensions wears a modern blocks icon everywhere instead of the old code glyph.
- **`.bru` migration is now mandatory and safer.** Legacy Bruno folders must migrate to YAML (OpenCollection) on every entry path — open/switch/boot workspace, open collection, Git clone/pull, import, drag-drop, reload, save, CLI and MCP. The dialog offers an optional backup of the original `.bru` files first, and the result is reported in a dialog with per-folder counts, failed files, and the backup location. Cancelling leaves the folder untouched and unopened.
- **Create collection and workspace switching fixed.** Dialogs autofocus, the command palette finds "Create Collection" and can switch workspaces, switching to a workspace whose folder vanished is refused instead of silently recreating it, and a pending `.bru` prompt can no longer leak into another workspace.
- **Get started, completed.** Import collection opens the full import dialog, and Open collection folder… and Clone Git repository sit beside the existing actions.

## What's new in 0.11.0

0.11.0 is the hardening release: everything found by testing every UI action end to end is fixed, and the extension platform fails closed.

- **No more silent data loss.** Folders, requests inside folders and clones are written to disk the moment they are created — a folder request can no longer report "Saved!" while writing nothing. Unsaved protocol tabs (WebSocket, SSE, gRPC) and expanded tree state survive a restart, even after a forced kill, through session autosave.
- **Extensions fail closed.** A package can no longer smuggle capabilities beyond what the catalogue entry declared and you approved; install and update dialogs show capabilities, with new ones marked. Secrets are redacted before anything reaches a transform, codegen, exporter or protocol extension, including literal tokens that do not look like credentials. A broken or quarantined auth/transform extension cancels the send instead of silently sending unsigned, Safe Mode disables everything including built-ins, and the open WIT contract (now with real v0.3 support) is documented in detail with no SDK required.
- **Protocols polished.** WebSocket gained Params/Headers/Auth tabs, timestamps, copy and clear; SSE shows its reconnect count and summary honestly; gRPC shows status, duration and metadata, validates the request JSON live and clears stale results when it becomes invalid.
- **Every action answers.** Settings gear, command palette (Ctrl+K), notifications, environment dropdown scrolling, keyboard menu navigation, Escape handling, theme switches (exactly one ON), workspace and folder names from their files, `.bru` projects opening without a blocking dialog, and CLI help for every subcommand all work; panels no longer blacken after opening.

## What's new in 0.10.0

0.10.0 is the extension release: Nyawit API gains a VS Code-style Extensions panel, a registry-backed Marketplace and custom stores, and sandboxed WASM extensions.

- **Extensions, Marketplace and stores.** Installed, Marketplace and Stores live in their own panel. The five default extensions are downloaded from the separate `nyawit-extensions` registry on first run instead of being bundled in the main repository; only the package you choose is downloaded. You can add your own store, install a chosen version, pin, update, roll back, enable, disable and uninstall extensions, and read each extension's Markdown documentation before installing.
- **WASM extension platform.** Extensions run sandboxed in Wasmtime through a versioned Component Model contract, with a manifest, declared permissions and an extension standard for other developers. Themes and icon packs can offer several variants with one active choice; snippets, dynamic variables, custom auth/signing, transforms, validation, importers, exporters, code generators, integrations, declarative UI panels, protocols and component slots are wired into the application and runner where their contribution points apply.
- **Safer extension management.** Packages are checksum-verified before unpacking, unpacking rejects traversal and symlink entries, Safe Mode and per-extension error quarantine are available, dev/local extensions can be loaded from a folder, and extension settings, commands, views and slots refresh when extensions are disabled or removed.
- **Environment UI for large workspaces.** The environment menu scrolls with a pinned Manage footer, Compare uses a searchable picker dialog, and boot notices no longer block Settings or application modals.

## What's new in 0.9.0

0.9.0 is the big plan release: protocols completed, giant files streamed, secrets encrypted, and the whole UI made responsive.

- **Giant files and responses, streamed.** Uploads stream from disk and downloads stream to disk in small reused chunks, so a 100 GB file or response needs only a small buffer of RAM, with progress, cancel, an incremental checksum, disk-full warnings, Range resume for downloads and tus resume for uploads where the server supports it. Only a capped preview lives in memory.
- **Protocols completed.** gRPC streaming (server, client and bidirectional) plus local `.proto`/descriptor loading, reflection v1alpha, binary `-bin` metadata and custom CA; SSE and WebSocket reconnect with backpressure; OAuth2 refresh-token failure handling and revoke, PKCE and device code; a measurable retry policy for HTTP and the collection runner; GraphQL subscriptions over WebSocket and a schema explorer.
- **Secrets encrypted.** Environment secret values are stored encrypted (AES-256-GCM) in local app data, with an end-to-end secret suite covering MCP, export, Git, cookies, headers, environments and query parameters, MCP audit-log retention, and a panic log instead of silent aborts.
- **Search, cookies, network.** Global full-text search and replace across collections, a persistent cookie jar with its own UI, per-request network settings (redirects, TLS, proxy) and per-environment manual HTTP/HTTPS/SOCKS5 proxy with bypass plus DNS/hosts overrides, connection diagnostics (DNS/TCP/TLS/TTFB, remote IP, certificate expiry), and higher-fidelity Postman/Insomnia import.
- **Response tools.** Diff against examples, history and previous runs, JSONPath query, array-of-objects table view, custom HTTP methods, and raw/binary file bodies.
- **Runner and scripting.** `set_next_request`/`skip_request` flow control in Nyawit Dev's own nyawit-engine script language (not JavaScript; Bruno's `bru.*` and Postman's `pm.*` are refused with a migration message), JSON Schema/OpenAPI contract validation, visual request chaining, dynamic variables and faker tokens, favorites/pinned/tag filtering and bulk edit (open the chain panel from Ctrl+K, "Open Request Chain").
- **Tools and codegen.** JWT/base64/timestamp/UUID tools, OpenAPI generation from a collection, CLI parity (ad-hoc request, import/export, codegen, validate, parallel runner), extra MCP tools inside the same guardrails, and codegen for Rust, Kotlin, C#, Swift and Node.
- **Faster and lighter.** The editor draws only the visible viewport, workspace saving tracks dirty collections, the watcher is incremental, one crypto/TLS stack instead of three, and the dependency tree shrank from 755 to 674 packages.
- **Responsive everywhere.** Request and response tab bars scroll horizontally with a visible overflow chevron instead of cutting tabs off on small windows, the response pane fills from the top with no empty gap, the OAuth2 form shows only the main fields with the rest folded into Advanced, the sidebar has a 224px minimum so Collections and New are never truncated, and the app boots straight into your saved theme, collections and environment instead of a black default frame.
- **Distribution.** CI/CD is a strict gate on master only, and releases are drafted until every platform artefact plus SHA256SUMS is verified present, then published complete.

## What's new in 0.8.0

0.8.0 makes the app AI-friendly on your terms, and polishes the Git Log.

- **AI agents over MCP, off by default.** The app itself is an MCP server while it is open (loopback only), and `nyawit-cli mcp` bridges an agent to the open window or works headless when the app is closed. Nothing runs until you switch it on in Settings → AI / MCP and check the collections the AI may control — unchecked collections are invisible to the agent, secrets never leave, and unchecking or Disconnect cuts access immediately. The workspace, Git mutations and shell stay human; the AI has no CLI path. See [docs/MCP.en.md](docs/MCP.en.md).
- **Git Log graph, redrawn.** Colourful per-branch lanes with rounded branch/merge elbows, ringed commit dots, and message | date | author | hash columns, drawn by the new `GitLogGraph` component from nyawit-editor-components. Diff stays a full-width editor tab and its right side is editable with an explicit save.
- **Notifications and version, separated.** The bell opens notifications only; the version opens version/update detail only. Long notification text wraps inside the panel instead of being cut off, and the window buttons wear macOS colours (yellow, blue, red).
- **`.bru` folders open from everywhere.** Open Collection… now goes through the same optional-migration dialog as every other path: migrate to YAML with detailed progress, open without migrating and fully working, or cancel.
- **Moving between monitors no longer shakes the window.** A DPI change mid-drag no longer relayouts and redraws the window on every rescale flip.
- **Chain, favorites, bulk edit, faker.** One panel (Ctrl+K, "Open Request Chain"): filter requests by text/tag/favorite/pin (pinned and favorites sort first), build a visual request chain that extracts values (`$.data.token`, `header:X-Id`, `$status`) into `{{variables}}` for later steps, bulk-edit tags/headers/URL/method across checked requests, and insert dynamic/faker tokens (`$randomEmail`, `$randomCity`, `$faker.name`, …) with a live preview. Favorites, pins and the chain are local session data — collection files stay pure Bruno. See `docs/PRODUCTIVITY.md`.
- **Settings you can actually scroll.** The scrollbar is visible with its own gutter, so switches and text are never covered, and the MCP collection list sits right under the main switch instead of below the fold.

## What's new in 0.7.0

0.7.0 is about working fast in large, Git-backed Bruno workspaces.

- **Git, split the Android Studio way.** A slim Commit panel in the sidebar (grouped changes with checkboxes, commit message, Commit / Commit and Push), the Log in its own bottom panel with a branch graph, the branch in the status bar with a popup, push/pull and conflict resolution as their own dialogs, and file diffs opening as a full-width editor tab. `nyawit-cli git` covers status, diff, stage, commit, log, branch, pull and push from the terminal.
- **Optional `.bru` migration.** Opening a legacy Bruno `.bru` folder asks first: migrate to YAML with detailed progress, open it as-is and fully working without migrating (the first save asks again — nothing migrates silently), or cancel.
- **Hover a `{{variable}}`** anywhere it appears to see its value and edit it in place.
- **Lazy per-folder loading.** Opening a large collection reads the folder tree first and loads each folder's requests when the folder is opened, VS Code style, in the background with a spinner on the folder row. Restored session tabs lazy-load their editors too.
- **Enterprise auth.** Digest, NTLM, AWS Signature v4, OAuth 1.0 and OAuth2 client-credentials join the existing auth types.
- **Full JavaScript scripting** for pre-request and test scripts, plus a declarative Assert tab. (Historical: scripts are written in the nyawit-engine language now — see [Scripting](#scripting).)
- **Runner reports and data-driven runs.** JUnit, HTML and JSON reports, with CSV/JSON data files driving iterations.
- **Standalone HTML docs** generated from a collection, secrets masked; Bruno docs, tags and assertions have a full home in the request file.
- **Create Collection dialog and collection menu** following Bruno, and environment secret values now persist in local app data across restarts.
- **Session tabs come back** after closing and reopening the app, and migrated folder names keep their original case.
- **One editor everywhere, in the app theme.** The request body (JSON, text, GraphQL query and variables, expanded form values) now uses the same nyawit-editor-components editor as the script editor and response viewer, and all of them follow the active app theme instead of a separate editor theme.
- **Version and notifications, bottom-right.** The status bar's right end always shows the running version and a notifications bell; one click opens a panel with the update check and recent notifications together. Unresolved `{{variables}}` are now a calm, clear red everywhere they are highlighted, instead of the glaring error red.

## What's new in 0.6.0

0.6.0 makes the storage model Bruno's, end to end: Bruno/OpenCollection YAML workspaces and collections that open directly in Bruno and here with no ids in the files, saved response examples, Environments the Bruno way with a Variable | Value | Description table, `{{variable}}` highlighting across URL, params, headers, auth, body and form, the script editor and response viewer on nyawit-editor-components, and background loading for large collections.

## Free, and staying that way

Nyawit API is free and open source, and it will stay that way.

- No paid plans or subscriptions.
- No account.
- No telemetry or analytics.
- Your collections, history and environments live on your machine.

The app makes no network call you didn't ask for. The one you can turn on is the update check: **Check on launch** under Settings → About → Updates, off by default. The **Check for updates** button there works any time. Everything else happens on demand: your requests, and whatever you sync or download.

## Why Nyawit API

Nyawit API is a fork of [Rustman](https://github.com/rust-man-org/rustman)
(MIT), kept connected to upstream so Rustman's improvements keep flowing
in. The table below compares Nyawit API with its upstream and with the two
clients most people come from.

| | Nyawit API | Rustman (upstream) | Postman | Bruno |
|---|---|---|---|---|
| Price | Free forever | Free | Freemium / $14mo | Free |
| Install size | ~30 MB | ~30 MB | ~350 MB | ~100 MB |
| No account | Yes | Yes | No | Yes |
| Zero telemetry | Yes | Yes | No | Yes |
| Native GUI (no webview) | Yes | Yes | No | No |
| Native HTTP (no CORS) | Yes | Yes | No | No |
| Collection format | Bruno/OpenCollection YAML, opens in Bruno directly | Own SQLite storage | Cloud / JSON export | `.bru` / YAML files |
| WebSocket / SSE / gRPC | Yes, incl. gRPC streaming | WebSocket | Yes | No |
| Git for collections | Yes (workspace, collection and hybrid, Bruno's three ways) | Yes | No | Yes |
| Command palette | Yes | Yes | Yes | Yes |
| Pre/post scripts | Yes (own nyawit-engine language, plus assertions) | Own scripting language | Yes | Yes |
| Command line runner | Yes (`nyawit-cli`) | Yes | Yes (Newman) | Yes (Bruno CLI) |
| Large files and responses | Streamed to/from disk, minimal RAM | In memory | No | No |
| AI agents (MCP) | Yes, off by default, per-collection permission | No | No | No |
| Editor | nyawit-editor-components, app-themed | syntect-based | Monaco | CodeMirror |

What Nyawit API adds over upstream Rustman: the Bruno workspace/collection
model with two-way Bruno interoperability and optional `.bru` migration,
Postman-standard body types, its own nyawit-engine scripting language, the Android
Studio-style Git UI with a Zed-style Log graph, MCP for AI agents inside
collections you check, encrypted environment secrets, giant-file streaming,
and the responsive tab/pane UI. What stays Rustman's: the native iced GUI,
the reqwest engine, no account, no telemetry, and the MIT licence of the
upstream parts (the linked nyawit-editor-components library is GPL-3.0-or-later,
so combined binaries follow GPL obligations).

## Features

### Interface

- **Native GUI.** Built with [iced](https://github.com/iced-rs/iced) and drawn with wgpu. No webview and no Electron.
- **The 0.4.0 layout.** Underline tabs, one URL field with the method inside it, and the response status, time and size in the response tab bar. Loading and error states have a Retry button. The title bar has a search box; **Use system title bar** in Settings → General switches to your desktop's window frame.
- **Command palette.** Ctrl/Cmd+K (or Ctrl/Cmd+P) searches open tabs, saved requests, history and commands, shown in groups.
- **Settings pages.** General (title bar, request timeout, global scripts), Appearance (theme, layout, zoom), Network & TLS, Git, AI / MCP, Shortcuts, and About (version and updates).
- **Themes.** Nine themes (Violet, Amber, Midnight, Nord, Dracula, Kanagawa, Solarized, Light and Hutan Malam), picked from preview cards in Settings → Appearance. The whole window, title bar included, follows the active theme.
- **Sessions.** Open tabs, unsaved edits included, come back on the next launch with the layout, split, zoom and sidebar. The session is written when you save it manually (Ctrl/Cmd+Shift+S or **Save Session** in the command palette) and when the app exits — there is no background autosave timer, and unsaved request edits stay unsaved until you save the request.
- **Portable Linux build.** No WebKitGTK, GTK or pdfium dependency, so one binary runs on Debian, Arch, NixOS, immutable distros and minimal systems. HTML responses show as readable text.

### Requests and responses

- **HTTP through reqwest.** No browser CORS limits. gzip, deflate, brotli and zstd responses are decoded, and the response keeps its real `Content-Encoding`, `Content-Length` and size on the wire. The response header shows how many redirects were followed.
- **Large responses.** Responses stream to disk in small reused chunks with a capped in-memory preview, so even a 100 GB response needs little RAM. The viewer pages through the body, search covers all of it, and downloads can resume with Range where the server supports it.
- **Network & TLS.** Send HTTP/1.1 only, ignore certificate errors (the status bar shows a **TLS checks off** chip while that is on), or force TLS 1.2 or 1.3.
- **Timeout.** Settings → General → Request timeout applies to every request. The default is 30 s.
- **Auth.** Bearer, Basic, API key (header or query), Cookie, JWT (HS256), and OAuth2 (authorization code + PKCE in the browser, device code, client-credentials and password grants, refresh-token storage in a local-only token store with auto-renew, manual refresh, and token revocation).
- **Bodies, the Postman way.** `none`, `form-data` (text and file fields mixed in one multipart request), `x-www-form-urlencoded`, `raw` (JSON, XML, text, HTML or JavaScript, with `//` and `/* */` comments stripped from raw JSON before sending), `binary` (one file streamed from disk as the whole body, tus resume where supported), and GraphQL with separate Query and Variables panes split by a draggable divider.
- **Environment variables.** `{{variable}}` from the active environment works in the URL, params, headers, auth fields, form fields, the body and WebSocket URLs. Hover any `{{variable}}` to see and edit its value; typing `{{` never steals focus, and a long URL scrolls with the cursor so its end stays reachable and copyable.
- **GraphQL subscriptions.** Write a `subscription { … }` operation in a GraphQL body and hit **Subscribe**: it runs over WebSocket against the same endpoint (`http(s)://` becomes `ws(s)://`), speaking modern `graphql-ws` or the legacy Apollo `subscriptions-transport-ws` dialect (toggle beside the button). Variables and `{{environment}}` expansion work as for a send, enabled header rows ride the handshake (an `Authorization` row also goes in the `connection_init` payload), payloads stream into a feed under the variables editor, and a dropped socket reconnects with backoff (1 s doubling to 30 s, 10 attempts) until you hit **Stop**.
- **WebSocket, SSE and gRPC.** Start one from the "+" menu on the tab strip, the sidebar New menu, or the command palette — or type a `ws://`, `sse://` or `grpc://` URL and the panel switches mode. The URL bar's protocol menu converts a tab between HTTP, WebSocket, SSE and gRPC. Binary frames show as size and hex, and the message list keeps the newest 1,000.
- **Code editor.** Syntax highlighting and line numbers for the request body and the response, with full text selection.
- **Scripting.** Pre-request and test scripts in Nyawit Dev's own nyawit-engine language (not JavaScript), plus a declarative Assert tab. See [Scripting](#scripting).

### Import and export

- **cURL import.** Paste a command into the URL bar, or press Ctrl/Cmd+I to import one from the clipboard. "Copy as cURL" from Chrome, Firefox and Edge works in its bash, Windows cmd and PowerShell forms. Anything that can't be imported, such as a `-d @file` body, `-k`, digest auth or a proxy, is listed in a note rather than dropped. HTTPie commands import the same way.
- **cURL export.** Ctrl/Cmd+E copies the request as a cURL command, with `{{variables}}` filled in, or kept as written with **Keep {{variables}}**.
- **Postman.** Import v2.0 and v2.1 collections with their folders, auth (inherited auth too), text and XML bodies, URL-encoded and form-data bodies with file fields, and disabled rows. Export a collection as Postman v2.1, or as Nyawit API JSON, which imports back without loss. **Include secrets** in the export dialog is off by default: passwords, tokens, API keys, cookies and credential headers are left out of the file, and `{{variables}}` are always kept.
- **OpenAPI.** Import a JSON or YAML spec from the file picker. Generate one back from any collection (**Generate OpenAPI** on its menu, or the command palette): preview the YAML or JSON, copy it, or save it, with secrets left out unless you ask for them.
- **Developer tools.** The command palette's **Developer Tools** opens one dialog with a JWT decoder (with HS256/384/512 verification), Base64 encode/decode, a Unix timestamp converter, a UUID generator/inspector, the OpenAPI generator above, and a GraphQL schema explorer that browses types and fields from the active tab's fetched schema or a pasted introspection response and inserts a starter selection into the query.
- **From a URL.** Import an OpenAPI spec, Postman collection or Nyawit API export from a URL, with a header for specs behind auth and `{{variables}}` from the active environment. The collection remembers where it came from: **Refresh** on it fetches it again, shows what would be added, changed and removed, and updates it in place, so open tabs, unsaved edits and the secrets you set stay.
- Import errors and warnings name the item at fault. Importing a collection you already have asks whether to replace it, skip it or import a copy.

### Collections, history and Git

- **Collections.** Folders, drag and drop, and Duplicate from a request's menu. Ctrl/Cmd+S saves a tab to its collection; a new tab asks where. Deleting a collection or folder asks first; deleting a request or an environment shows an Undo toast for 8 seconds. If a file can't be written, the status bar says so and the tab stays marked unsaved.
- **Tabs.** Clicking a request in the sidebar opens or focuses its tab, and a closed tab reopens from the sidebar, Open in New Tab, or Ctrl/Cmd+Shift+T for recently closed. The open-tabs menu pins a tab (pinned tabs group first and survive bulk closes), duplicates it as an unsaved draft, moves it, closes the others or everything to its right — tabs with unsaved changes are kept and reported, never dropped — and reopens the most recently closed tab.
- **Environments.** An environment's menu duplicates it as "<name> copy" in the same scope (secret values copy into local app data, never into the file) and compares it against another environment variable by variable: only in one side, different, and matching, with secrets masked.
- **History.** Each entry records the request as it was sent, and opens as a new draft. Search by method, URL or status, delete single entries, clear everything, or delete entries older than 30 days.
- **Git for collections.** The Source Control panel commits the workspace and collection YAML files as they are on disk, shows the log and the working diff, restores any commit, makes and switches branches, and handles several repos. Clone, fetch, pull and push go through your system git, so they use the SSH keys and logins you already have.
  - The Git window's **Manage** tab stashes uncommitted work (optionally with untracked files; apply, pop or drop each entry), creates lightweight or annotated tags on HEAD, and manages every remote — add, rename, repoint, remove, fetch or push to a chosen one.
  - Tokens, passwords, API keys and cookies are stripped from the files Nyawit API commits and kept in the local database. A pull, branch switch or restore keeps your local values.
  - Commits use the name and email `git commit` would use in that repo, unless you set both in Settings → Git. Nyawit API never changes your git config.
  - Switching branches with uncommitted changes asks you to commit or discard them first. After a pull, branch switch or restore, tabs without edits update in place, and edited tabs offer **Reload** or **Keep mine**.
  - Opening a folder that isn't a repo asks before running `git init`.

### Keyboard

Ctrl on Linux and Windows, Cmd on macOS. Settings → Shortcuts has the same list.

| Action | Keys |
|---|---|
| Send request | Ctrl/Cmd+Enter |
| New tab, close tab | Ctrl/Cmd+T, Ctrl/Cmd+W |
| Save request | Ctrl/Cmd+S |
| Command palette | Ctrl/Cmd+K |
| Focus the URL | Ctrl/Cmd+L |
| Find in the response (with the response focused) | Ctrl/Cmd+F |
| Copy as cURL | Ctrl/Cmd+E |
| Import cURL from the clipboard | Ctrl/Cmd+I |
| Next or previous tab | Ctrl/Cmd+Tab and Ctrl/Cmd+Shift+Tab, or Ctrl/Cmd+PageDown and PageUp |
| Go to tab 1–9 | Alt+1 to Alt+9 |
| Zoom in, out, reset | Ctrl/Cmd+=, Ctrl/Cmd+-, Ctrl/Cmd+0 |

### Self update

Settings → About → Updates checks GitHub releases and installs a newer one in place. The download is checked against the release's `SHA256SUMS`, and an older version is never installed. Before replacing the binary the updater keeps the running version beside it as `nyawit-previous`, so rolling back is swapping the two files. Package builds leave the updater out and say so in Settings → About: the package manager owns the binary, delivers updates, and rolls back by reinstalling the previous package. Full procedure: [docs/DISTRIBUTION.en.md](docs/DISTRIBUTION.en.md).

## Scripting

![Nyawit API Scripting](docs/nyawit-scripting.png)

Pre-request and test scripts are written in **nyawit-engine**, Nyawit
Dev's own small scripting language (a workspace crate, not
JavaScript): `let`/`fn`/`if`/`for`/`while`, list and map literals,
closures, and a standard surface — the `request` and `response` maps,
`get_env`/`set_env`, `get_var`/`set_var`,
`get_collection_var`/`set_collection_var`, `get_header`/`set_header`,
`set_body`/`set_url`/`set_method`, `test(name, passed)`, `log(...)`
(also spelled `print(...)`), `send_request(...)`, and
`assert`/`assert_eq` builtins. Test results land in the response's
**Tests** tab and `log` lines in the **Console**. A declarative
**Assert** tab covers checks that need no code. **Global scripts**
(Settings → General) run before every request's own scripts, so
common setup isn't copied into each request. The engine is sandboxed
(step, time, memory and call-depth limits; no file, process or
network access beyond `send_request`, which the MCP allowed-host
guard judges like any other send). Bruno's `bru.*` and Postman's
`pm.*` JavaScript is not run: a script still written against them is
refused with a migration error naming what to write instead (see
[docs/SCRIPTING.en.md](docs/SCRIPTING.en.md)). In a collection run —
the app's runner dialog, the CLI, or MCP's `runner.run` —
`set_next_request(name)` jumps to another request (backwards too,
for polling loops; a loop that never ends is stopped and reported),
`set_next_request(null)` ends the iteration, and `skip_request()` in
a pre-request script leaves the request unsent, reported as skipped
rather than failed.

## Command line

`nyawit-cli run` sends every request in a collection, in the order the app lists them, and prints one line per request. It is meant for scripts and CI.

Each release ships it as `nyawit-cli-<arch>-<os>` next to the app downloads. To build it yourself:

```sh
cargo build --release -p nyawit-cli
target/release/nyawit-cli run api.postman_collection.json --var base_url=https://staging.example.com
```

```
200       12 ms     1.5 KB  GET List items
                             failed: has id

1 request, 1 failed
```

- `SOURCE` is a collection file (Nyawit API or Postman), or the name or id of a collection saved in the app.
- `--env <NAME>` fills in `{{variables}}` from a saved environment, and `--var KEY=VALUE` sets one on top; repeat it as needed.
- `--request <NAME>` sends only the requests with that name or id.
- Pre-request and test scripts run, plus the app's global scripts for a saved collection. What one request's scripts set, the next one reads. `--no-scripts` turns them off.
- `--json` prints the results as JSON. `--timeout <MS>` (default 30000), `--insecure` and `--data-dir <DIR>` cover the rest; `nyawit-cli --help` lists everything.
- Reports, with Bruno's option names: `--reporter-json <PATH>`, `--reporter-html <PATH>` and `--reporter-junit <PATH>` write each format (the JSON is Bruno's per-iteration shape, the JUnit one suite per request per iteration, the HTML a standalone page with a section per iteration), and `-o <PATH> -f json|junit|html` writes one of them. `--html`/`--junit` still work as aliases.
- Data-driven runs, as in Bruno: `--csv-file-path <PATH>` runs the collection once per CSV row (the header names the variables) and `--json-file-path <PATH>` once per object of a JSON array; `--iteration-count <N>` repeats it N times instead. A row's variables are available as `{{variables}}` and through `get_var` for that iteration. `--bail` stops at the first failure, `--tests-only` skips requests without tests or assertions, and `--delay <MS>` waits between requests. The app's collection runner dialog takes the same CSV/JSON data file and exports the same three reports.
- `--contract <PATH>` checks every exchange against an OpenAPI/Swagger document (JSON or YAML): the operation must exist, the status must be declared, required response headers must be present and fit their schemas, and the request and response JSON bodies must fit theirs (JSON Schema, `$ref`s included). A violation fails the request and is listed under it. The app's runner dialog takes the same contract file beside its data file.
- A request fails when no response came back, its status is 400 or more, a test or assertion failed, or it broke the contract. A request its script skipped is reported as skipped, not failed. The exit status is 0 when nothing failed, 1 when a request failed, and 2 when nothing could be run.

Each release ships `nyawit-cli` next to the app downloads as `nyawit-cli-<arch>-<os>` archives.

## AI agents (MCP)

An AI agent (Claude Code, Claude Desktop, OpenCode, Cursor, VS Code, …) can
build API docs inside your collections over MCP — folders, requests, examples,
tests, environments — but only inside the collections you check in
**Settings → AI / MCP**, each with its own permissions (read, write, delete,
send, UI, read-only, allowed hosts). The workspace, unchecked collections,
secret values and Git stay yours: those tools do not exist for the agent,
unchecking cuts access immediately even mid-session, and every call is
audit-logged. Like PhotoCraft, the open app itself is the MCP server
(loopback HTTP, address and token in the AI / MCP menu) so changes appear in
your window live, with `ui.inspect`/`ui.screenshot` for the agent;
`nyawit-cli mcp` bridges to the open window or serves headless when the app
is closed. Copy the ready-made configuration from the AI / MCP menu into
your agent.
Full guide: [docs/MCP.en.md](docs/MCP.en.md) (English), [docs/MCP.md](docs/MCP.md) (Indonesian).

## What works and what does not

A few things are still missing.

- **Variable scopes merge, with the active environment winning.** Global < collection < active environment, plus dynamic values (`{{$guid}}`, `{{$timestamp}}`, `{{$randomInt}}`, `{{$randomString}}`) and recursive resolution (capped; a cycle is left as written). A name no scope defines, or any `{{var}}` with no environment active, goes out as written.
- **Git commits are manual by default.** The optional **Commit on save** in Settings → Git commits a workspace folder after autosave. Merge conflicts can be resolved in the app's conflict dialog.
- **Query-param secrets are stripped by name.** Git commits and exports blank auth fields, cookies, credential headers and query params whose name looks like a credential — a secret under an innocent param name stays in the file.
- **Timeouts: global default, per-request override.** Settings → General sets the default (30 s); a request can carry its own timeout beside Send.
- **The CLI doesn't save what scripts change.** `set_env` in a `nyawit-cli` run lasts for that run only.

## Download

Grab the latest build from the [releases page](https://github.com/nyawit-dev/nyawit-api-rust/releases/latest).

| Platform | File |
|---|---|
| macOS (Apple Silicon + Intel) | `Nyawit-macos-universal.dmg` |
| Windows x86_64 | `nyawit-x86_64-setup.exe` or `nyawit-windows-x86_64.zip` |
| Windows arm64 | `nyawit-aarch64-setup.exe` or `nyawit-windows-aarch64.zip` |
| Linux x86_64 | `nyawit_<version>_amd64.deb` or `nyawit-linux-x86_64.tar.gz` |
| Linux arm64 | `nyawit_<version>_arm64.deb` or `nyawit-linux-aarch64.tar.gz` |

From 0.4.0 on, each release also has a `SHA256SUMS` file for checking the downloads.

The Linux archive holds the binary, its icon and desktop entry, and `install-desktop-entry.sh`, which installs the last two for your user so the app shows its own icon. The binary has no WebKitGTK, GTK or PDF runtime dependency. HTML responses show as readable text, and PDFs as a binary-response summary.

## Build from source

You need:

- [Rust](https://www.rust-lang.org/tools/install) 1.88 or newer. Nyawit API uses edition 2024 and let chains, and some dependencies need 1.88. The latest stable Rust works.
- A C compiler and CMake. git2 builds vendored libgit2 from source.
- On Linux, the system libraries listed below.

The editor library (nyawit-editor-components) comes from GitHub, pinned by revision. Cargo fetches it, so there is nothing extra to clone.

```sh
git clone https://github.com/nyawit-dev/nyawit-api-rust
cd nyawit-api-rust
cargo build --release
```

The app ends up at `target/release/nyawit`. `cargo build --release -p nyawit-cli` builds the command line runner at `target/release/nyawit-cli`. The longer guide is [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

Package managers should build with `--no-default-features`:

```sh
cargo build --release --no-default-features
```

That compiles the in-app updater out: no launch check, no Updates card in Settings → About, no update banner, and none of the code that replaces the running binary. The package manager stays the only thing that changes the installed executable. The default build keeps the updater.

### Linux system dependencies

```sh
sudo apt-get install -y \
  libxkbcommon-dev libxkbcommon-x11-dev libxi-dev libx11-dev \
  libxcb1-dev libxcb-xkb-dev libdbus-1-dev \
  pkg-config cmake build-essential
```

macOS needs the Xcode command line tools and Windows the MSVC build tools, plus CMake on both.

### Development

```sh
cargo run
cargo test --workspace
```

## Tech stack

- **GUI.** [iced](https://github.com/iced-rs/iced) 0.14, drawn with wgpu.
- **HTTP.** reqwest with rustls.
- **WebSocket.** tokio-tungstenite.
- **Storage.** Bruno/OpenCollection YAML folders are the source of truth; session, history and other machine-local state live in the app data directory, outside the project folder.
- **Collection version control.** git2 (vendored libgit2) for local work, and your system git for remotes. Git follows Bruno's three shapes: workspace-level, collection-level, or a collection connected to its own repo inside a workspace (Connect to Git), with a Git icon beside connected collections.
- **Code editor and highlighting.** Every editor surface — request body, GraphQL, scripts, response viewer, examples, Git diff and the gRPC request JSON — uses [nyawit-editor-components](https://github.com/nyawit-dev/nyawit-editor-components), Nyawit Dev's own editor and component library, through an iced adapter themed from the app.
- **Self update.** self-replace.
- **Scripting.** Nyawit Dev's own nyawit-engine language — a workspace crate (`crates/nyawit-engine`, GPL-3.0-or-later) with a sandboxed tree-walking interpreter — behind the standard surface in `nyawit-script`. No JavaScript engine is linked.

## Documentation

- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): building, the workspace crates, the app's architecture, persistence and testing.
- English guides: [docs/MCP.en.md](docs/MCP.en.md) (AI agents), [docs/GIT.en.md](docs/GIT.en.md) (Git: workspace, collection and Connect to Git), [docs/BODY.en.md](docs/BODY.en.md) (request body types), [docs/GRPC.en.md](docs/GRPC.en.md), [docs/PROTOCOL.en.md](docs/PROTOCOL.en.md), [docs/SCRIPTING.en.md](docs/SCRIPTING.en.md), [docs/FORMAT-WORKSPACE.en.md](docs/FORMAT-WORKSPACE.en.md) (workspace/collection format), [docs/BRUNO-WORKSPACE-MODEL.md](docs/BRUNO-WORKSPACE-MODEL.md), [docs/CORE-FEATURES.md](docs/CORE-FEATURES.md), [docs/PRODUCTIVITY.en.md](docs/PRODUCTIVITY.en.md), [docs/tab-behaviour.en.md](docs/tab-behaviour.en.md), [docs/DISTRIBUTION.en.md](docs/DISTRIBUTION.en.md) (packages, updates, rollback), [docs/BENCHMARK.en.md](docs/BENCHMARK.en.md) (10k/50k-request benchmark), [docs/LICENSE.en.md](docs/LICENSE.en.md) (licence).
- Indonesian guides: [docs/MCP.md](docs/MCP.md), [docs/GRPC.md](docs/GRPC.md), [docs/SCRIPTING.md](docs/SCRIPTING.md), [docs/FORMAT-WORKSPACE.md](docs/FORMAT-WORKSPACE.md), [docs/DISTRIBUSI.md](docs/DISTRIBUSI.md), [docs/BENCHMARK.md](docs/BENCHMARK.md), [docs/LISENSI.md](docs/LISENSI.md).
- [nyawit-dev.github.io/nyawit-api-rust/scripting.html](https://nyawit-dev.github.io/nyawit-api-rust/scripting.html): the scripting reference, with worked examples and an LLM prompt you can copy.
- [nyawit-dev.github.io/nyawit-api-rust/#roadmap](https://nyawit-dev.github.io/nyawit-api-rust/#roadmap): what I am building next.

## Thanks

The scripting language, **nyawit-engine**, lives in this repository as
a workspace crate (`crates/nyawit-engine`), written for Nyawit API and
licensed GPL-3.0-or-later like the rest of Nyawit Dev's own code.

Nyawit API also stands on [iced](https://github.com/iced-rs/iced), [reqwest](https://github.com/seanmonstar/reqwest), [tokio](https://github.com/tokio-rs/tokio) and [git2-rs](https://github.com/rust-lang/git2-rs).

## AI and contributions

Nyawit API is built with help from AI coding tools, and pull requests made with AI are welcome. Every PR, AI-assisted or not, is held to the same bar: idiomatic Rust, SOLID design, clean code with few comments (only where the reason isn't obvious), no dead code, and a test for every fix.

New features go through an issue first: open one and agree on the design, then send the PR. Bug fixes can go straight to a PR.

## License

Nyawit Dev contributions are GPL-3.0-or-later and the Rustman heritage stays MIT (SPDX: `GPL-3.0-or-later AND MIT`); see [LICENSE](LICENSE), [LICENSE-MIT](LICENSE-MIT) and [LICENSE-GPL-3.0-or-later](LICENSE-GPL-3.0-or-later), explained in [docs/LICENSE.en.md](docs/LICENSE.en.md). Nyawit API also links [nyawit-editor-components](https://github.com/nyawit-dev/nyawit-editor-components) (GPL-3.0-or-later), so distributing the combined binary follows the GPL-3.0-or-later obligations, with the corresponding source in this repository. The licence texts ship inside every release package.
