# Nyawit API development notes

This is the doc I keep for myself about how Nyawit API is built, what is solid, and what is still rough. Nyawit API is an [iced](https://iced.rs) API client in a Cargo workspace: the app in `src/` (about 46k lines) and library crates in `crates/` (about 34k), tests included, plus [nyawit-engine](https://github.com/nyawit-dev/nyawit-engine) for scripting. The app's entry point is `src/main.rs`, which calls `app::run` in `src/app/mod.rs`.

Where something is stubbed or half wired, I say so. Old AI plan documents were removed in 0.9.0; git history keeps them. The roadmap below is the implementation view.

## Toolchain

You need Rust 1.88 or newer: the code is edition 2024 and uses let chains, and several dependencies (wgpu, image, zip, time) need 1.88. The latest stable Rust works. The editor library comes from GitHub, pinned by revision, and cargo fetches it. You also need a C compiler and CMake, because git2 builds vendored libgit2 from source. On Linux add the X, xkb and dbus dev packages: `libxkbcommon-dev libxkbcommon-x11-dev libxi-dev libx11-dev libxcb1-dev libxcb-xkb-dev libdbus-1-dev pkg-config cmake build-essential`.

- `cargo build --release` builds the app at `target/release/nyawit`. A plain `cargo build` in the root builds only the app package.
- `cargo build --release -p nyawit-cli` builds the command line runner at `target/release/nyawit-cli`.
- `cargo run` for day to day work.

For distro packaging, build with `--no-default-features`. That compiles out the in-app updater (the launch check, the Updates card in Settings → About, the update banner, and the binary-swapping code), so the package manager is the only thing that delivers updates.

## Workspace layout

The root package is the `nyawit` app (iced). Everything below the UI lives in library crates under `crates/`, and none of them depends on iced. Dependencies point one way. `nyawit-core` and `nyawit-update` depend on no other Nyawit API crate, the other libraries depend on core alone, and only the app and `nyawit-cli` combine several. Each crate in the table depends only on crates above it.

| Crate | What it owns | Depends on |
|-------|--------------|------------|
| `nyawit-core` | The domain model, pure helpers and ports, no I/O. `domain::{collection, group, request, model, resolved, headers, ids, response, environment, history}`: `model::Request` keeps every auth scheme's and body kind's settings, and `effective()` is what is sent; `resolved::ResolvedRequest` is a request with its variables expanded, the one input to transports and exporters. `run` (`Runner`, the `HttpTransport` and `Clock` ports, `Response`, `SendOptions`), `script` (the `ScriptHost` port; `prepare` runs the pre-request scripts and `run_tests` the test scripts), `store` (`Workspace`, `Change`, and the `WorkspaceStore`/`HistoryStore`/`SessionStore` ports), `secrets` (which saved values are credentials, and `strip_secrets`), `template` (`substitute`, `resolve_url`), `text`, `url`, `time`, `jwt`. | serde, serde_json, uuid, base64, hmac, sha2 |
| `nyawit-formats` | Import and export. `curl` (shell → options → parser, and `export` from a `ResolvedRequest`), `import` (`FormatRegistry` ranking HTTPie, Postman, Bruno/OpenCollection, OpenAPI/Swagger and the native format by how sure each is; `import_collection` returns the collections with their warnings; `classify_pasted_command`; `ExportOptions` with `include_secrets`), `import::postman` and `import::bruno` (two-way converters that read and write scripts, variables, auth and bodies), and `html` (readable text from HTML responses). Fixtures live in `crates/nyawit-formats/tests/fixtures/`. | core, serde_json, serde_yaml |
| `nyawit-http` | The transport. `ReqwestTransport` implements `HttpTransport`; it decodes gzip, deflate, br and zstd itself, so the size cap applies to the decoded body and the response keeps its wire headers and wire size. `TlsOptions` with `TlsPin`, `build_client_with`, `make_jwt`, and `websocket` (tokio-tungstenite). | core, reqwest, async-compression, tokio |
| `nyawit-script` | `Engine`, the one `ScriptHost`, over `nyawit-engine`. The app and the CLI share it. | core, nyawit-engine |
| `nyawit-store` | SQLite persistence (rusqlite). `SqliteStore` implements the core storage ports, and `StoreThread` runs one on its own thread, jobs in order. Also free functions over a `Connection`, the interface the app still uses: collections, groups, requests, environments, history (with `history_summaries` that never read requests, and bodies over 10 MiB left out), and the session blob, generic over its type. Numbered migrations tracked in `PRAGMA user_version`; multi-statement writes run in a savepoint. `data_dir` holds the lock that lets one process write a data directory. It also owns the file-workspace subsystem: `file_workspace.rs` (a folder of `*.nyawit.yaml` files as the source of truth, a `.nyawit/index.db` FTS5 cache and the generated `.gitignore`) and `templates.rs` (the built-in workspace templates). The on-disk format is described in `docs/BRUNO-WORKSPACE-MODEL.md` and `docs/FORMAT-WORKSPACE.md`. | core, rusqlite, tokio (sync) |
| `nyawit-git` | `vcs` (the git working tree with one JSON file per collection, via git2 and your system git: history, branches, remotes, identity, and keeping local secrets on read-back) and `repos` (the `git_repos.json` registry). Writes are atomic. | core, git2 |
| `nyawit-update` | The in-app self-update: `check` and `install` against the GitHub releases, verified against the release's `SHA256SUMS`, and `restart`. The app depends on it only with the `self-update` feature. | reqwest, self-replace, sha2, flate2/tar (zip on Windows) |
| `nyawit-cli` | The `nyawit-cli` binary. `nyawit-cli run <SOURCE>` sends a collection's requests from a Nyawit API or Postman file, or from the app's saved data, with `--env`/`--var`, a table or `--json`, and exit status 1 when a request fails: no response, a status from 400, or a failed test. It runs the pre-request and test scripts (plus the app's global ones for a saved collection) unless `--no-scripts`, and what one request's scripts set, the next one reads. | core, formats, http, script, store |
| `nyawit-testkit` | Dev-only: deterministic fixture builders, JSON comparison, and self-cleaning temp dirs, shared by every crate's tests and by the app's golden tests. | core |

The app depends on core, formats, git, http, script and store, and on update behind `self-update`.

Each library crate uses a typed `thiserror` error. At the boundary the ports report `TransportError`, `ScriptError` and `StoreError`, and the older free functions `Result<_, String>`; all carry text worded for the user.

## App architecture

Inside the app, `src/` splits into six concerns.

| Module | What lives there |
|--------|------------------|
| `domain/` | Re-exports `nyawit_core::domain`, so `crate::domain::…` paths keep working. |
| `state/` | Mutable runtime state. `RequestTabState` and `TabSnapshot` (`tabs.rs`), `AppSession` (`session.rs`), sidebar and Git panel state. This is the in-memory model the UI draws and the reducers change. |
| `services/` | `curl`, `import`, `websocket`, `vcs` and `repos` re-export the crates above, and `http` re-exports `nyawit-http` plus the app's `HttpResult`. `storage` re-exports `nyawit-store` (including the file-workspace helpers and templates) and fixes the session type to `AppSession`. `update` re-exports `nyawit-update` when the `self-update` feature is on. The app's own: `format.rs` (response search and paging, plus re-exports of `nyawit_core::text::pretty_json` and `nyawit_formats::html`), `files.rs` (reading picked files without trusting their reported size, so `/dev/zero` and FIFOs are refused), and `spreadsheet.rs`. |
| `app/` | The core. `mod.rs` holds `AppState` and the `update()` entry, `boot.rs` builds the first state from the workspace files, `session.rs` persists the session (on manual save, written on the store thread), `store.rs` queues writes on the storage thread, `request_ops.rs` sends the active tab, `scripting.rs` saves what scripts change, `subscription.rs` wires events, and `update/` holds the per-message reducers. |
| `ui/` | View code only. It reads `AppState` and emits messages. It never mutates state. |
| `jobs/` | Background task bookkeeping. `JobManager` (`manager.rs`) is a per-tab generation and cancellation slot table keyed by `JobKind`. |

### The update loop

It is a normal iced Elm app. One `AppState`, one `Message` enum (`src/message.rs`), one `update(&mut AppState, Message) -> Task<Message>` reducer, and one `view(&AppState) -> Element<Message>`. The reducer fans out by message family into the handlers under `src/app/update/`.

Side effects never run inline in the reducer. They go out as `Task::perform(future, map_to_message)` and come back into `update()` as a new message when they finish. Sending a request, connecting a WebSocket, Git work and downloading an update are all tasks; store writes go to the storage thread (see Persistence).

`src/app/subscription.rs` wires the rest: the global key listener (only window close while a dialog is open, so keys can't act behind it), Tab focus cycling, modifier tracking, a WebSocket stream per connected tab, the store thread's failure feed, a 33 ms frame tick only while a request is loading, and the tree drag gesture events only while a drag is in progress. The key guard widget (`ui/widgets/key_guard.rs`) takes Ctrl/Cmd+Enter, L, K, S, `/`, Tab and PageUp/PageDown before a text field or code editor sees them, so Ctrl/Cmd+Enter sends instead of inserting a newline in the body.

Background jobs are superseded, not raced. `JobManager::start` cancels the slot's previous token, bumps the generation, and hands back a new token. When a result lands, the handler drops it unless the generation still matches. That is how a second Send on the same tab cancels the first, and how a late result of a cancelled request, parse or format is thrown away.

### Sending a request

`request_ops::send_request` does what `Runner::run` does, split where the app has to touch its state:

1. `tab.to_request()` builds a `Request`, and `prepare` runs the global and then the request's pre-request script on it. Environment changes are saved at once. A failed script stops here and shows its error as the response.
2. `model.resolve(env)` expands `{{variables}}` after the scripts, so a value `set_env` wrote is the one sent, and `Runner::execute` sends it as a task.
3. When `AppMsg::HttpResponse` arrives with a current generation, `run_tests` runs the test scripts against the request as sent, and the request goes into history as sent, under a new id.

`nyawit-cli` calls `Runner::run`, which does all three in one call.

### Persistence

Storage is file-based throughout (`nyawit-store`); there is no database.

1. **The workspace folder (`file_workspace.rs`) is the source of truth.** Collections, requests, folders and environments live as Bruno/OpenCollection YAML files (`workspace.yml`, `collections/<name>/opencollection.yml`, one `.yml` per request) under the workspace directory, with path identity and no ids in the files, read at boot and written on every change. Local-only state lives beside them under `.nyawit/` (gitignored): `secrets.json` (the credentials blanked from the YAML files), `session.json`, `history.jsonl`, `state.json` (the active environment) and `index.json` (a rebuildable cache of hashes, mtimes and entry names/URLs). A `FileStore` (`file_store.rs`) implements the `nyawit-core` store ports over those files; the workspace registry itself (`workspaces.json`) is a plain file in the app data directory (`dirs::data_dir()/nyawit`), and the CLI reads the same place unless given `--data-dir`.

   Boot reads everything in one snapshot before the first frame, then hands the store to a `StoreThread` (`app::store`). From then on every write is queued there in order, so the UI thread never waits on disk; a failure comes back as `AppMsg::StoreFailed` and shows in the status line. The session is snapshotted on the UI thread but serialized and written on the store thread when the user saves manually (Ctrl+Shift+S / palette, `AppMsg::SaveSession`); edits only set `session_dirty`, and switching tabs writes nothing. `session::save_before_exit` writes the session only if something changed and waits for it before the process ends (also used on workspace switch/reload). Only one process writes a workspace directory: a second one opens it read-only and says so.

2. **Git (`nyawit-git`) versions each collection on its own.** One collection is one repository: its folder under the workspace (`collections/<slug>-<id>/`) is content for its own `.git`, committed, pulled and pushed independently of the other collections. The panel also still lists the legacy JSON repositories (Local and registered `{collection_id}.json` working trees) for collections saved that way. Clone, fetch, pull and push run through your system git, so they reuse your SSH keys and logins. Branches, the working diff, the log and multiple repos are wired in the Source Control panel.

   - Files are written atomically with secrets blanked by `nyawit_core::secrets::strip_collection_secrets`: bearer tokens, Basic passwords, API key values, JWT secrets, cookie values and credential header rows. A value that is only `{{variable}}` placeholders is kept. Credential-named query params are blanked too, both as rows and in the URL's own query string.
   - Reading back runs `vcs::keep_local_secrets`, so a blank from git never replaces a value kept locally.
   - Collection ids are validated before they become file names. A file Nyawit API can't read as its own collection is never overwritten, deleted or treated as a removed collection.
   - Git jobs run one at a time (`app/update/git/jobs.rs`) and a stale result is dropped. System git runs with `GIT_TERMINAL_PROMPT=0` and is killed after 10 minutes, and credentials are removed from its error messages.
   - `vcs::checkout_branch` in `Checkout::Safe` mode refuses while anything is uncommitted; the panel then offers commit or discard. After a pull, branch switch or restore, clean tabs reload in place and edited tabs offer Reload or Keep mine.

3. **File workspaces (`nyawit-store`'s `file_workspace.rs`) are the normal shape.** Every workspace is a plain Bruno folder — `workspace.yml` is the manifest, each collection is a folder with `opencollection.yml`, one `.yml` per request, and folder nesting on disk *is* the folder tree. The same folder opens in Bruno directly; legacy `.bru` folders open with optional migration to YAML, and the old Nyawit-native `*.nyawit.yaml` format migrates on open (see `docs/WORKSPACE-FORMAT.md`). Local state under `.nyawit/` is all rebuildable or disposable: `index.json` is a cache of file hashes, mtimes and names/URLs (safe to delete; it rebuilds from the files, and search runs over it in memory).

   - A `.gitignore` is generated at init so local state (`.nyawit/`, lock/log files and `workspaces.json`) never gets committed.
   - Credentials are stripped on every write, with the same rules as shared exports, and merge back from `.nyawit/secrets.json` by id when the workspace opens. History, open tabs/session and the active environment stay local in their own files there.
   - `sort_order` is written into every request and folder file, so reordering stops rewriting the whole collection and two people editing different requests stop colliding. Hand edits are picked up on open/switch and the index reindexes only what changed; `poll_changes` checks for external edits without parsing anything.
   - `templates.rs` can seed a new workspace from the Blank, REST CRUD, Auth flow and GraphQL templates, all written as ordinary files with `{{variable}}` references instead of secrets.
   - The on-disk format is described in `docs/BRUNO-WORKSPACE-MODEL.md` and `docs/FORMAT-WORKSPACE.md`. The conflict resolver (`nyawit-git`'s `vcs/conflicts.rs`, surfaced in the workspace menu through `dialogs/collab.rs`) works over every collection's repository; the Source Control panel in item 2 above operates on the active collection's folder.

### Git identity

`state::git::commit_identity` picks the author. If both name and email are set in Settings → Git, they are used. Otherwise it is `user.name` and `user.email` as `git config` resolves them in that repo, conditional includes and the global config included (`vcs::resolve_identity`). With neither, the commit is blocked with a message saying where to set it. There is no hardcoded fallback, and Nyawit API never writes git config.

## Testing

Run `cargo test --workspace --all-targets`, and again with `--no-default-features`; CI runs both.

### Golden format tests

`src/golden_tests.rs` pins every format Nyawit API writes to disk or exports: the DB rows and schema, the session, native collection exports, the git working tree, the Postman export and the git repo registry. The fixtures are in `tests/fixtures/golden/`. Each one has two tests: it reads back through the real entry point and re-saves without loss, and today's serializer, fed the builders in `test_support`, produces exactly that file. `legacy/` holds hand-written copies of files older builds wrote, so files users already have keep loading. They are only read.

A golden test that fails means a saved file changed shape. Fix the code, unless the format change is intended. Only then:

1. Copy each golden it changes to `legacy/<name>_<yyyy_mm>.json`.
2. Run `NYAWIT_BLESS=1 cargo test` to rewrite the goldens. It is refused when `CI` is set.
3. Run `cargo test` again without it, and review the diff under `tests/fixtures/golden/` before committing it.

Never bless to make a refactor pass.

### Visual regression tests

`visual_regression` in `src/app/boot/bench.rs` is a screenshot comparison, ignored by default like the benchmarks beside it but run as a CI gate job on Linux: `cargo test --bin nyawit app::boot::bench::visual_regression -- --ignored --nocapture --test-threads=1`. It renders the app headlessly (tiny-skia, the same `renderer.screenshot` path as the benchmarks) at a fixed 1280×800 for the default theme and one other dark theme, and compares the RGBA pixels with the baselines in `tests/fixtures/visual/`. A pixel counts as different when any channel moves by more than 16 (anti-aliasing shimmer stays under that); a shot fails when more than 0.5% of pixels differ, and its actual PNG is written under `NYAWIT_VISUAL_ACTUAL_DIR` when set (CI uploads it as an artifact). A missing baseline fails with the bless instructions rather than a panic, and an empty or short screenshot skips that case with a `VISUAL SKIP` note — unless `NYAWIT_VISUAL_STRICT=1`, as CI sets, where every skip and a missing renderer fail so the gate can never pass without comparing.

Baselines are bound to the fonts, OS, iced version and rasterizer that produced them — pixel-identical output across machines is not promised. Bless only on the same kind of machine that will run the comparison (the CI runner OS), and review the PNG diff before committing: `NYAWIT_VISUAL_BLESS=1 cargo test --bin nyawit app::boot::bench::visual_regression -- --ignored --nocapture --test-threads=1` (refused when `CI` is set). Never bless to make a refactor pass.

### Fuzz and property tests

`crates/nyawit-formats/tests/fuzz_curl.rs`, `fuzz_import.rs` and `fuzz_html.rs`, and `crates/nyawit-core/tests/fuzz_template.rs`, drive the parsers with a seeded generator, so every run is deterministic. They check three properties: no input panics (release builds abort on panic), large inputs parse in linear time, and a request exported as cURL imports back as the same request. `NYAWIT_FUZZ_CASES` scales the case counts up for long runs; the defaults keep each test under two seconds in a debug build. The nyawit-engine crate carries its own limit/sandbox regression tests beside its interpreter.

### Wire tests

`crates/nyawit-http/tests/wire.rs` sends requests through the real transport to a one-shot server on a free local port and checks the raw bytes it received: headers, query strings, bodies, multipart, redirects and response decoding. `websocket.rs` does the same for WebSocket. In the app, `request_ops` has a test that sends with scripts to a local server and checks that `set_env` and `set_body` reach the wire.

The other integration suites are `nyawit-store/tests/` (storage, workspace, data directory), `nyawit-git/tests/vcs.rs`, and `nyawit-cli/tests/cli.rs`.

### Smoke test

`scripts/smoke-test.py --app <nyawit> --cli <nyawit-cli>` sends a real request through `nyawit-cli` to a throwaway local server, then boots the GUI itself against a throwaway profile (`NYAWIT_DATA_DIR` overrides the platform data dir) with `NYAWIT_SMOKE_EXIT_AFTER_MS` set: the app writes `ready` to `NYAWIT_SMOKE_READY_FILE` only after the window is up and the boot load has landed, then exits by itself. CI runs it on Linux (under Xvfb), macOS and Windows against the release binaries.

### CI and lints

CI/CD runs on master only: `.github/workflows/ci-iced.yml` fires for master pushes and pull requests targeting master, never for development pushes. It builds the release app on Linux x86_64 and aarch64, runs tests and lint on Linux, macOS and Windows in a matrix with `fail-fast: false` and `shell: bash` on every OS, runs the smoke test on all three OSes and the visual regression gate on Linux, and parses every workflow file so a `release.yml` syntax error is caught in the PR gate. The final `CI gate` job is the one required status check for branch protection on master. Tests run in both feature sets on all three OSes with `RUSTFLAGS=-D warnings`. The lint policy has no exceptions:

- The whole workspace, app included, must pass `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` in both feature sets, with the curated pedantic set in the root `[workspace.lints]` and `clippy.toml`. There is no `continue-on-error` anywhere in the gate.
- `unsafe_code` is forbidden and `unreachable_pub` warns. The app package opts into `[workspace.lints]` (`[lints] workspace = true` in the root `Cargo.toml`, with scoped crate-level allows in `src/main.rs`).

Releases are cut from master only (`release.yml` refuses a tag whose commit is not on master or whose `CI gate` check is not green) and are created as drafts: platform jobs upload into the draft, and the final job publishes only after verifying all 15 platform artefacts plus `SHA256SUMS` are present and non-empty, so users and the in-app updater never see a half-built release.

## Decisions worth remembering

### The editor library lives in its own repo; the engine is a workspace crate

The editor library is a separate repo, used as a Cargo dependency pinned
by version. Contributors clone only this repo; cargo fetches it on the
first build.

- **[nyawit-editor-components](https://github.com/nyawit-dev/nyawit-editor-components)** is Nyawit Dev's own editor and component library (GPL-3.0-or-later). Every editor surface — body, GraphQL, scripts, response, examples, Git diff, gRPC request JSON — runs on it through the iced adapter in `src/ui/widgets/nyawit_editor.rs`, themed from the app's tokens; the GraphQL completion menu's state is its `CompletionPopup` model and the Git Log graph is its `GitLogGraph` model. It is pinned by version in `Cargo.toml`. Its highlight registry knows a fixed set of languages and no custom registration, so script editors use the `nyawit` syntax name mapped to the closest (JavaScript) grammar for colouring only; the language that runs is nyawit-engine.
- **`crates/nyawit-engine`** is the scripting language: Nyawit Dev's own clean-room tree-walking interpreter (lexer, parser, stdlib, sandbox limits), a workspace crate under GPL-3.0-or-later with the full licence text in the crate. It is not JavaScript and not a fork of any engine; Bruno's `bru.*` and Postman's `pm.*` scripts are refused with a migration message. The app surface (`request`/`response`, `get_env`/`set_env`, `test`, `send_request`, ...) lives in `crates/nyawit-script`.

A build only moves when a pin in `Cargo.toml` moves. To bump the editor
library: publish the change to its repo, update the version here, and
build once so `Cargo.lock` records the new release.

Things to watch. The editor library evolves with the app: a new
component or editor behaviour is a release there, then a version bump
here, and the workspace tests exercise the adapter against it. Keep it a
plain Cargo dependency, with no submodules and no committed sibling path
deps, or clone-and-build breaks for contributors. The engine evolves in
this repo: a new built-in is a commit here, exercised by the engine and
script tests in the same change.

### Large files and responses

A 100 GB body must cost the same memory as a small one: every transfer
reuses one 64 KiB buffer (`nyawit_http::large::CHUNK`), hashes SHA-256
chunk by chunk, reports progress a few times a second, and honours
cancel. Nothing large is ever base64'd into the model.

- **Download.** With `SendOptions::spool_dir` set (the GUI uses
  `Downloads/Nyawit API`), a response past `body_limit` (10 MB) streams
  to `<name>.part` there and is renamed into place when complete; only
  a 256 KiB preview prefix stays in memory, and the response carries
  the file's path, size and SHA-256. Without a spool dir, reading stops
  just past the limit as before, copying only the slice up to the cap
  from each chunk. A known size that cannot fit the disk is refused up
  front with the numbers; a nearly-full disk warns in the progress UI.
  Cancelling (or a dropped connection) keeps the `.part` plus a small
  sidecar naming its URL and ETag; sending the same GET again asks
  `Range: bytes=<offset>-` with `If-Range`, and only a real `206`
  whose `Content-Range` starts at that offset appends — anything else
  restarts cleanly. The existing partial is re-hashed in chunks so the
  final checksum covers the whole file.
- **Upload.** The `File` body type streams a raw file from its path as
  `application/octet-stream` (or the typed content type); multipart
  file fields picked in the GUI likewise store only a path and stream
  as parts with a known length. Legacy inline-base64 fields still send.
  Only paths are saved in requests, autosave and history.
- **tus.** A raw-file body marked resumable tries tus 1.0 first:
  create with `Upload-Length`/`Upload-Metadata`, PATCH in 1 MiB runs
  each carrying its SHA-256 `Upload-Checksum`, the upload URL persisted
  beside the spool dir so an interrupted upload resumes from the
  server's `Upload-Offset` (HEAD). An endpoint that does not speak tus
  falls back to the plain streamed request.
- Large transfers are exempt from the whole-exchange timeout; the
  user's cancel is the bound. Redirects and auth challenges cannot
  resend a streamed body, so those responses stand as received.

### Release profile

The release profile uses `opt-level = 3`, `lto = true`, `codegen-units = 1`, `strip = true` and `panic = "abort"`. With `panic = "abort"` there is no per-task isolation: a panic kills the whole process. So a fallible path returns an error instead of calling `.unwrap()`, and the parsers are fuzzed for panics. Both binaries install a panic hook first thing in `main` (`nyawit_store::panic_log`) that appends one line — version, thread, location, masked and truncated message, never request data — to `panic.log` in app data before the abort, rotating at 256 KiB; a crash therefore leaves a local record even where there is no console.

### Not leaking the URL in errors

reqwest's top-level error message echoes the request URL, which can carry a secret, and hides the real failure. `nyawit-http`'s `SendError` prints a short category (timeout, connection failed, too many redirects, and so on) with the deepest source in the error chain. That surfaces the real cause, like an invalid certificate, and skips reqwest's URL-bearing message.

### Env var expansion preview

The URL bar shows the expanded URL under the field, so you see what `{{variable}}` resolves to before you send. The preview and the wire both go through `nyawit_core::template::resolve_url`, so they can't disagree.

### Scheme defaulting happens after substitution

A URL typed without a scheme (`api.example.com/x`) still gets one: `http://` for `localhost` and its subdomains, loopback, RFC 1918 and IPv6 unique-local addresses, `https://` otherwise. `resolve_url` does that after `{{var}}` expansion, not before.

The order is load bearing. A template like `{{API_BACKEND}}/graphql` has no literal scheme, so defaulting first prepends `https://`, and if the variable holds a full URL, substitution then adds a second one: `https://https://api.example.com/graphql`, which resolves a host named `https`. An env var may hold a bare host or a full URL, so only the expanded string can tell whether a scheme is missing. `resolve_url` is unit tested against both shapes.

## Rough edges I know about

- **`TabSnapshot` conversion is exhaustive in both directions.** `impl From<&RequestTabState> for TabSnapshot` destructures every `RequestTabState` field (persisted ones copied, runtime-only ones `_`), and `from_snapshot` destructures every `TabSnapshot` field — no `..` either way. Adding a field on either struct fails to compile until it is classified and, when persisted, mapped in both directions, so it cannot silently drop out of the session. (This is how the Digest/NTLM/AWS/OAuth1 fields, missing from snapshots until 2026-12, were caught.)
- **Timeout has a global default and a per-request override.** `default_timeout_ms` lives on `AppState`, is editable in Settings → General, and round trips through the session; a value under one second means 30 s. A request may instead carry its own `timeout_ms` (`SavedRequest`, the tab, and the timeout field beside Send): when set, `request_ops` puts it in `SendOptions` in place of the global. The field is skipped when serializing `None`, so older files stay byte-identical.
- **The Save dialog keeps a saved tab's id in its own collection.** When the dialog opens for a tab whose old place stopped resolving, confirming it in the same collection reuses the request id (the chosen folder/order apply), so the original is overwritten rather than copied; saving into a different collection — or a genuine draft — gets that collection's own path-derived id. Ctrl/Cmd+S on a saved tab updates it in place, as before.
- **Startup defers inactive tabs' editors.** A restored session builds only the active tab's code editors at boot (`from_snapshot_deferred` + `materialize_editors`); the other tabs keep their texts in `DeferredEditors` until first activation (`switch_to`, `active_tab_mut`, `get_mut`), and `to_request`/the session snapshot/`relink_tab` scoring read the deferred texts meanwhile. The first editor's font fallback search and highlighting setup still run on the UI thread for the active tab.

## Feature status

| Feature | Status | Notes |
|---|---|---|
| HTTP methods | works | Full reqwest send path through `ReqwestTransport`. |
| Environment variables (`{{var}}`) | works | Scopes merge global < collection < active environment. Dynamic values (`{{$guid}}`, `{{$uuid}}`, `{{$timestamp}}`, `{{$timestampMs}}`, `{{$randomInt}}`, `{{$randomString}}`) resolve per reference, and resolution is recursive with a depth cap (a cycle is left as written); `unresolved_tokens` can flag leftovers before a send. Applied to the URL, params, headers, auth fields, form fields, the JSON, Text or GraphQL body (query and variables), and WebSocket URLs. Whitespace inside the braces is ignored; an unknown name stays as written. A variable may hold a bare host or a full URL (see "Scheme defaulting happens after substitution"). |
| Bodies | works | JSON and GraphQL imply `application/json`, Text implies `text/plain`, unless a header row or script sets `Content-Type`. A form goes out URL-encoded, or multipart once a field holds a file. |
| File upload (multipart) | works | The file is read (devices, FIFOs and oversized files refused), stored base64 on the field, and sent as a part with a Content-Type guessed from its extension. Fully in memory, no streaming. |
| Auth (Bearer, Basic, API key, Cookie, JWT HS256) | works | Values go through `substitute()`. The Auth tab's header replaces a header row with the same name. |
| WebSocket | works | A `ws://` or `wss://` URL switches the panel to WebSocket mode; so do the tab strip's "+" kind menu, the sidebar New menu, the command palette ("New WebSocket Request"), and the protocol entries in the URL bar's method menu (likewise for SSE and gRPC). Events stream in over a subscription per connected tab; binary frames show as size and hex; the list keeps the newest 1,000 messages. The URL comes back with the session, but the connection doesn't. |
| Import cURL | works | Shell splitting for bash, Windows cmd and PowerShell, option grammar and flag handling in `nyawit-formats` (`curl/`). Pasted into the URL bar, or Ctrl/Cmd+I from the clipboard. Unsupported options are reported as notes. Unit and fuzz tested. |
| Import HTTPie | works | Detected from the URL bar like cURL. |
| Import Postman v2.0/v2.1 | works, lossy | Folders, auth including inherited auth, raw (text, XML, JSON), URL-encoded, form-data with file fields, GraphQL, and disabled rows. Pre-request and test scripts are imported verbatim (collection and folder scripts inherited by their requests as Postman runs them); JavaScript ones are refused at run time with a migration message, since scripts now run in the nyawit-engine language, and collection variables are imported as an environment named after the collection. Descriptions and saved response examples have nowhere to go and are reported as warnings. |
| Import OpenAPI | works | JSON or YAML, both offered by the file picker. Security schemes map to auth (basic/bearer/apiKey/OAuth2/OpenID Connect). |
| Open project folder | works | The import dialog and sidebar New menu open a whole project folder, detected as a Nyawit native project (`nyawit.collection.json` + `requests/*.nyawit.json` + `environments/*.yml|*.toml`) or an OpenCollection tree (`opencollection.yml`, or a `bruno.json` manifest, + nested `.yml`). Bounded walk (2,000 files, 2 MiB each, text whitelist). |
| Export Nyawit project | works | The export dialog writes a project folder in the same layout it imports: manifest, `requests/*.nyawit.json`, the OpenCollection YAML tree, `environments/` as both `.yml` and `.toml`, and a README. Secrets follow the "Include secrets" switch. |
| Export cURL | works | Method, URL, headers, cookies, body, and every auth type, shell escaped, in a copyable dialog. `{{variables}}` filled in by default, or kept. A GET with a body stays a GET; a GraphQL body is exported compiled, with the Content-Type the app sends. |
| Export Postman v2.1 | works, lossy | Folders, params (disabled ones too), headers, auth, and bodies. Cookie auth goes out as a `Cookie` header. Pre-request and test scripts are exported as `event` rows, and environments go out as the collection's `variable` list. Secrets are left out unless "Include secrets" is on. |
| Import Bruno / OpenCollection | works, lossy | `crates/nyawit-formats/src/import/bruno.rs`: OpenCollection `.yml`/`.yaml` (a bundled collection, a single request or an environment) — Bruno's current format; its former `.bru` DSL files are no longer read. Auth, params, headers, bodies, scripts and variables are imported; Bruno's post-response script and tests map to the test script. Docs, tags, non-default settings, unsupported auth schemes and file bodies are reported as warnings instead of being dropped silently. |
| Export Bruno / OpenCollection | works, lossy | One bundled OpenCollection YAML document (`<name>.yml`). Scripts and auth are carried out, and the "Include secrets" switch applies to environment variables. |
| Export Nyawit API JSON | works | Lossless; one collection or all of them. Same "Include secrets" switch. |
| Git for collections | works | Source Control panel with manual commit, log, restore with a confirmation, branches with a safe checkout, working diff, multiple repos, and clone, fetch, pull and push through system git. Secrets stripped from commits and kept locally. SQLite stays the source of truth. |
| Git identity | works | Settings → Git override, else the repo's resolved git config. No hardcoded fallback. |
| Pre-request and test scripts | works | `nyawit_core::script::prepare` and `run_tests` run the global script, then the request's own, through the `nyawit-script` `Engine`, and apply the effects (`SetHeader`, `SetBody`, `SetEnv`, `Test`, `Log`). Variables are expanded after the pre-request scripts. Results and the Console show in the Tests tab. |
| Scripting built-ins | works | `env`, `set_env`, `header`, `headers`, `set_header`, `cookie`, `body`, `set_body`, `url`, `test`, `print`, `contains`, base64, `jwt_decode`, `json_parse`, `json_stringify`, AES-256-GCM, `sha256`/`sha256_b64`, `hmac_sha256`/`hmac_sha256_b64`, `regex_match`/`regex_find`, `json_get`, and the list/string helpers (`len`, `join`, `first`, `last`, `upper`, `lower`, `trim`, `replace`, `now_ms`, `now_s`) from engine v0.2.0. Structural `==`, nesting capped at 256, strings at 16 MiB. No loops or user-defined functions, by design. |
| Command line runner | works | `nyawit-cli run`; see the crate table. Shipped in the release archives. |
| Self update | works | Checks GitHub releases, verifies the archive against `SHA256SUMS`, refuses a version that isn't newer, swaps the binary with `self_replace`, then offers a restart. |
| Content-Type suggestions | works | A header row named `Content-Type` offers a list of 29 common values. |
| Duplicate a request | works | "Duplicate" in a request's sidebar menu saves a copy into the same collection as `<name> copy` (numbered when taken), opens it, and starts a rename. `SavedRequest::duplicate_in` copies every field but the id. |

## Roadmap

Roughly in order of how much it matters to users. The user-facing version, with the bigger features, is the [roadmap section on the site](https://nyawit-dev.github.io/nyawit-api-rust/#roadmap). This list is the implementation view plus internal work.

### 1. Finish the git story

Most of this list is now covered by the file-workspace subsystem (`nyawit-store`'s `file_workspace.rs`, format in `docs/WORKSPACE-FORMAT.md`) and the in-app conflict resolver. Only the last item below is still genuinely open, and only in its inherent part.

- **Done — commit on save, as an option.** **Commit on save** in Settings → Git commits a workspace folder after autosave writes it (skipped while merge conflicts are unresolved). Commits stay manual by default in both the SQLite-backed git store and a file workspace.
- **Done (file-workspace) — a `.gitignore` written at init**, keeping the index cache, `nyawit.db` and the local lock/log files out of the commit.
- **Done (file-workspace) — one file per request** instead of one JSON file per collection, so reordering a request stops rewriting the whole file and two people editing different requests stop colliding.
- **Done — conflict handling.** A conflicting pull no longer has to be resolved in a terminal: `nyawit-git`'s `vcs/conflicts.rs` detects conflicts from git index stages and leftover `<<<<<<<` markers, and the workspace menu's dialog (`dialogs/collab.rs`) shows ours and theirs side by side, writes and stages the side you pick, and refuses autosave, commit and push until conflicts are resolved. The app still reads the result back from the working tree.
- **Done (file-workspace) — stable ordering** via `sort_order` in every request and folder file, so commits stop churning when nothing really changed.
- **Mostly done — treat secrets in query params.** Stripping now also blanks credential-named query params in rows and in the URL's own query string (`secrets.rs`). What remains is inherent: a secret under an innocent param name can't be told from a param.

### 2. More import and export — mostly done

Done: OpenAPI security schemes map to auth, HAR import and export
(secret-masked), the in-app collection runner with JUnit/HTML/JSON reports
and CSV/JSON data files, and code generation for seven language groups.
Still open: OpenAPI export, and import fidelity for Postman/Insomnia
descriptions and saved examples.

### 3. Variable scopes — done

Global (convention id `"global"`, auto-seeded at boot), collection (`variables` column, migration v6, edited in the Environments panel) and the active environment merge as global < collection < active. Dynamic values (`$guid`, `$uuid`, `$timestamp`, `$timestampMs`, `$randomInt`, `$randomString`) and recursive resolution (depth-capped; a cycle is left literal) live in `nyawit_core::template`, along with `unresolved_tokens` for flagging leftovers.

### 4. Per-request timeout — done

`timeout_ms` lives on `SavedRequest` and the tab (with a field beside Send and round-trips through the session snapshot and undo), and `request_ops` puts it in `SendOptions` in place of the global when set. See the rough-edges note above.

### 5. Grow the scripting engine — mostly done (v0.2.0)

Done in [nyawit-engine](https://github.com/nyawit-dev/nyawit-engine) v0.2.0: `*`/`/`/`%` operators, standalone `sha256`/`sha256_b64` and `hmac_sha256`/`hmac_sha256_b64` built-ins, `regex_match`/`regex_find`, `json_get`, and list/string helpers (`len`, `join`, `first`, `last`, `upper`, `lower`, `trim`, `replace`, `now_ms`, `now_s`) — all documented in `docs/scripting.html`'s table and LLM prompt. Still open by design: loops and user-defined functions (the language's deliberate limits). The fork/rebrand/tag/bump flow itself is the pattern above; a built-in missing from the prompt still doesn't exist as far as generated scripts go.

### Hygiene

The app package is on `[workspace.lints]` (with crate-level allows for `unreachable_pub` and the structural lints documented in `src/main.rs`). Still open: deferring the startup work listed under rough edges.
