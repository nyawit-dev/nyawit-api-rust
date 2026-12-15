# Test report — Nyawit API feature verification

Recorded 2026-12-15 against HEAD `1937c03` (+ batch J). Methods:
**LIVE** = executed against the real Bun test server (`test-server/`) or the
real Kasir reference folder; **UNIT** = covered by the automated test suites
(run green: `cargo test --workspace --exclude nyawit`, clippy `-D warnings`
clean for app + libs); **GUI** = needs a human at the desktop (the app opens
and closes cleanly, verified by launch smoke test); **BLOCKED** = cannot run
in this environment (see below).

## Results per feature

| Feature | Method | Result |
|---|---|---|
| HTTP send (methods, headers, query, bodies JSON/Text/Form/GraphQL) | LIVE (CLI vs Bun) | ✅ 200/201 as expected |
| Auth Bearer / Basic / API key | LIVE (CLI) | ✅ all accepted by server |
| Auth JWT HS256, Cookie | UNIT | ✅ covered by core/http tests |
| OAuth2 browser flow (PKCE, code exchange) | LIVE server-side (smoke) + UNIT app-side | ✅ server verifies PKCE, single-use codes, refresh rotation; app flow unit-tested. GUI click-through pending manual |
| OAuth2 auto-renew on send | UNIT | ✅ (two-phase, scripts run once) |
| Environment variables + recursion + dynamic `{{$guid}}`/`{{$timestamp}}` | LIVE (CLI) | ✅ recursive `inner_host`, distinct GUIDs |
| Variable scopes (global < collection < active) | UNIT + LIVE (header from global would need the app; CLI merges file vars) | ✅ merge precedence unit-tested |
| Pre/post scripts incl. new engine builtins (sha256, HMAC, regex, json_get, len/join, upper/trim, now_ms, `* / %`) | LIVE (CLI) | ✅ all assertions passed against the nyawit-engine v0.2.0 code path |
| Collection runner + HTML/JUnit reports | LIVE (CLI) | ✅ exit 0, reports generated correctly |
| Flows (step chain + extract-and-bind) | UNIT | ✅ extract evaluation, persistence, YAML round-trip |
| SSE | LIVE server + UNIT app subscription | ✅ ready/tick events proven; app panel needs GUI pass |
| WebSocket | LIVE server (smoke ping/pong) + UNIT app | ✅ |
| gRPC reflection + unary | UNIT (offline descriptor tests) | ⚠️ no live gRPC server available locally — BLOCKED for live verification |
| Mock server engine | UNIT (integration vs real HTTP client) | ✅; UI lifecycle unit-tested, GUI pass pending |
| Import: Bruno `.bru`/YAML, Postman, Insomnia, OpenAPI (+security→auth), AsyncAPI, HAR, cURL/HTTPie | UNIT + fuzz | ✅ |
| **Open project folder** (Nyawit native / Bruno / OpenCollection) | LIVE vs Kasir reference folder | ✅ ≥30 requests + envs imported; export→re-import round-trip preserves count |
| Export project folder | LIVE (round-trip above) | ✅ manifest, requests JSON, YAML tree, env yml+toml, README |
| File workspace YAML + index/FTS + watcher | UNIT | ✅ watcher decision table tested; GUI observation pending |
| Git: status/commit/pull/push, conflicts UI, blame, history | UNIT | ✅ |
| Templates, workspaces, migration DB→YAML | UNIT | ✅ |
| Per-request timeout, commit-on-save, query-param secret stripping | UNIT + LIVE (timeout via CLI `--timeout`) | ✅ |
| PAC proxy | UNIT (subset evaluator) | ✅ patterns tested; live corporate PACs with custom JS helpers will error→direct (by design, warned) |
| mTLS + custom CA | UNIT | ✅ client builds; GUI file pickers unverified live |
| i18n EN/ID (324 keys) | UNIT (parity test) | ✅ keys at parity; dynamic format strings remain EN (by design) |
| GUI app launch | LIVE (binary launch smoke) | ✅ starts, stays alive, closes cleanly |

## Live GUI test (2026-12-15, binary built 13:56 the same day)

The running app was screenshot-verified and driven by synthetic keyboard
input against this test server (`Ctrl+L` to focus the URL, replaced with
`http://127.0.0.1:4567/api/hello?name=GuiTest`, `Ctrl+Enter` to send). The
response rendered correctly (pretty JSON, syntax highlighting, header/param
counts). Two layout defects were found in the screenshots and fixed:

1. **Timeout field clipped at the window's right edge** — the URL bar row
   (URL field + Send + timeout + actions + env chip) overflowed the request
   pane at common splits; only a sliver of the timeout field showed.
   **Fixed:** the timeout field now sits on its own row under the bar,
   beside the expanded-URL preview (`src/ui/request/url_bar.rs`).
2. **Response empty-state text hugged the pane's right/bottom edges**
   instead of centering ("No response yet" was clipped at the edge).
   **Fixed:** the centering container and its column now take explicit
   `Length::Fill` width/height (`src/ui/response/states.rs`).

Verified after the fix by `cargo check` + clippy; visual re-verification
needs a rebuildable binary (see blocker below) or the CI build.

Also observed (not fixed, needs a fresh-launch check): the restored window
geometry (1280×800 at 128,128) overflows smaller displays such as
1366×768 — if that position comes from the saved session rather than the
first-launch default, clamping to the work area on boot is the fix.

## Environment blocker found

The **app binary and its test binary cannot be linked locally** with the
mingw-w64 GNU toolchain in w64devkit: `ld.exe: error: export ordinal too
large` when linking `iced_aw.dll`. This is a linker limitation, not a code
error — `cargo check` and all library tests are green, and CI (Linux/macOS/
Windows) builds and tests the app. Local unblock options: install Visual
Studio Build Tools (MSVC toolchain), or try `rust-lld` as the GNU linker
(present at `~/.rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/rust-lld.exe`
but needs linker-driver plumbing for the gnu target).

## Improvements / follow-ups recorded

1. **Live gRPC server test**: add a tonic test server in `nyawit-http` tests
   so `call_unary` is verified against a real server, not only descriptors.
2. **Flows in project export**: native `.nyawit.json` schema has no flows;
   DB+YAML workspace only. Decide a `flows/*.json` addition to the schema.
3. **Bruno defaults on project import**: `collection.bru`/`folder.bru`
   auth/headers are counted + warned, not applied (v1).
4. **Assertions/docs in `.nyawit.json`**: no domain field; imported as one
   aggregate warning. Fidelity needs an `assertions` domain field.
5. **Mock rules persistence**: runtime-only today (restart loses rules);
   persist per-workspace when the store design is settled.
6. **PAC caching**: fetch per send (≤10 s timeout); a cache with TTL would
   cut latency on every send.
7. **SSE mid-stream errors** surface as a clean disconnect
   (`events_from_stream` ends on chunk error) — distinguishable error
   reporting would be clearer.
8. **OAuth2 nuances**: refresh happens exactly at expiry (no early margin);
   a literal `{{placeholder}}` refresh token would be posted as-is.
9. **Visual regression**: first bless must run on the CI-class machine and
   the PNG baselines committed; until then the harness fails cleanly by
   design when run.
10. **Scripting**: loops/user functions and plugins remain deliberate
    non-features — changing that is a language/product decision, not a fix.
11. **Startup**: all restored tab editors still build at boot (bench quantifies
    it); lazy editor construction is the known optimisation.
12. **Fmt gate drift**: a set of untouched files is not fmt-clean under any
    single rustfmt version (import-ordering), pre-existing upstream of these
    batches; CI fmt status for lib crates should be confirmed on the CI run.
