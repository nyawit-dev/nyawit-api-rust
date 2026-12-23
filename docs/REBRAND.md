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
- `LICENSE` (ringkasan gabungan), `LICENSE-MIT` (teks MIT upstream dengan copyright `Copyright (c) 2026 Animesh Chaudhri`, dipertahankan), `LICENSE-GPL-3.0-or-later` (kontribusi Nyawit Dev); lihat `docs/LISENSI.md`
- Visible upstream attribution (`Fork of Rustman by Animesh Chaudhri`, `https://github.com/rust-man-org/rustman`) in Settings → About (`src/ui/settings/about.rs`), Windows binary metadata (`build.rs`), `Cargo.toml` description, Linux `.desktop` comment, `readme.md`, and `docs/*.html`
- External git dependencies under `rust-man-org` (`rustman-engine` and `iced-code-editor-rustman`)

## Upstream sync
Branches: `master` plus one permanent sync branch, `sync/upstream`. No other
long-lived branches.
`.github/workflows/upstream-sync.yml` runs weekly (Mon 03:00 UTC) and on manual dispatch:
merges `master` and `upstream/master` into `sync/upstream`, then merges
`sync/upstream` into `master` automatically when the merge is clean, and resets
`sync/upstream` to `master`. If the merge conflicts, it pushes upstream to
`sync/upstream` and opens a PR to `master` for manual resolution instead.
Note: pushes made with the workflow token do not trigger CI on `master`.

## Conflict procedure
1. Merge upstream into `sync/upstream` locally: `git fetch upstream && git merge upstream/master`
2. Because workspace crates and files are fully renamed, resolve any conflicts and re-apply the `nyawit` / Nyawit API naming, strings, and links.
3. Run `cargo check` + tests, then merge the PR.

## Fork releases
`v0.4.1-nyawit.1` — first Nyawit API release from the fork, based on upstream v0.4.1.
`v0.5.0-nyawit.1` — development merged to master: file-based YAML workspace, Bruno/Postman import/export, GraphQL schema fetch + editor completion. Tagging `v*` triggers `.github/workflows/release.yml`.

## Fork-only feature: multiple workspaces
Not in upstream Rustman. The base data directory holds `workspaces.json`
(the registry: workspace list, active id, last-opened order) plus the git
repositories and log. The `Default` workspace is the base directory itself,
so pre-workspace data migrates in place with nothing moved; every other
workspace lives in `workspaces/<id>/`. Each workspace folder is file-based
and committable to git: nested `*.nyawit.yaml` files (own versioned format,
see `docs/WORKSPACE-FORMAT.md`) are the source of truth for collections,
folders, requests and environments, with a rebuildable SQLite/FTS index
cache in `.nyawit/`; `nyawit.db` keeps only history, session and secrets,
all gitignored. Code: `crates/nyawit-store/src/workspaces.rs` (registry),
`crates/nyawit-store/src/file_workspace.rs` (file format + index),
`src/app/update/workspaces.rs` (switch/create/rename/delete),
`src/ui/sidebar/workspaces.rs` (switcher).
On upstream sync, conflicts are most likely in `src/app/boot.rs`,
`src/message.rs`, `src/app/mod.rs` and `src/ui/layout/mod.rs`.
