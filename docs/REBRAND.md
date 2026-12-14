# Rebrand: Rustman -> Nyawit API

Fork: https://github.com/nyawit-dev/nyawit-api-rust (GitHub fork of rust-man-org/rustman, MIT).
Upstream remote: https://github.com/rust-man-org/rustman.git — kept linked for reference/sync.

## Full rebrand scope
All application branding, workspace crates, binaries, data directory/DB, OS metadata, packaging, CI/release artifacts, UI text, and documentation have been renamed from Rustman to **Nyawit API** (`nyawit` / `nyawit-*`):

- **Crates & binaries:** `nyawit`, `nyawit-cli`, `nyawit-core`, `nyawit-formats`, `nyawit-git`, `nyawit-http`, `nyawit-script`, `nyawit-store`, `nyawit-testkit`, `nyawit-update`
- **Data directory & files:** `nyawit/`, `nyawit.db`, `nyawit.lock`, `nyawit.log`, `*.nyawit.json`
- **App ID & OS metadata:** `io.github.nyawit-dev.nyawit` (Linux `.desktop` & macOS `Info.plist`), `build.rs` Windows resource metadata (`Nyawit API` / `Nyawit Dev`)
- **Environment variables:** `NYAWIT_GITHUB_TOKEN`, `NYAWIT_BLESS`, `NYAWIT_FUZZ_CASES`, `NYAWIT_BENCH_DATA`, `NYAWIT_TEST_ISOLATED_GIT`, `NYAWIT_TEST_PROXY_CHILD`
- **HTTP User-Agent & updater:** `nyawit/<version>`, checks `https://api.github.com/repos/nyawit-dev/nyawit-api-rust/releases/latest`
- **Assets & docs:** `public/icon.ico`, `public/icon.png`, `public/nyawit-logo.png`, `public/nyawit-logo.svg`, `public/nyawit-wordmark.png`, `public/nyawit-wordmark.svg`, `public/nyawit-banner.png`, `docs/nyawit-logo.png`, `docs/nyawit-logo.svg`, `docs/nyawit-scripting.png`, `readme.md`, `docs/index.html`, `docs/scripting.html`, `docs/DEVELOPMENT.md`

Retained from upstream (with visible attribution):
- `LICENSE` (MIT license with upstream copyright `Copyright (c) 2026 Animesh Chaudhri`)
- Visible upstream attribution (`Fork of Rustman by Animesh Chaudhri`, `https://github.com/rust-man-org/rustman`) in Settings → About (`src/ui/settings/about.rs`), Windows binary metadata (`build.rs`), `Cargo.toml` description, Linux `.desktop` comment, `readme.md`, and `docs/*.html`
- External git dependencies under `rust-man-org` (`rustman-engine` and `iced-code-editor-rustman`)

## Upstream sync
`.github/workflows/upstream-sync.yml` runs weekly (Mon 03:00 UTC) and on manual dispatch:
fetches `upstream/master`, merges into branch `sync/upstream`, and opens a PR to `master`.
Because workspace crates and files are fully renamed, upstream merges will require resolving conflicts and re-applying `nyawit` naming.

## First fork release
`v0.4.1-nyawit.1` — first Nyawit API release from the fork, based on upstream v0.4.1. Tagging `v*` triggers `.github/workflows/release.yml`.
