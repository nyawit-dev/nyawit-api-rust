# Rebrand: Rustman -> Nyawit API

Fork: https://github.com/nyawit-dev/nyawit-api-rust (GitHub fork of rust-man-org/rustman, MIT).
Upstream remote: https://github.com/rust-man-org/rustman.git — kept linked so updates keep flowing.

## Changed files (complete rebrand surface, kept minimal on purpose)
- `src/app/mod.rs` — window title "Nyawit API"
- `src/ui/layout/title_bar.rs` — title bar name
- `src/ui/settings/about.rs` — about name, repository/issues links point to the fork, update text
- `crates/rustman-update/src/release.rs` — update checker reads fork releases, not upstream
- `Cargo.toml` — package description only (crate/binary names unchanged: `rustman`, `rustman-*`)
- `readme.md` — Nyawit API header with upstream attribution prepended
- `docs/REBRAND.md` — this file
- `.github/workflows/upstream-sync.yml` — scheduled upstream sync
- `.github/workflows/release.yml` — release name/body only (artifact/binary names unchanged)

Unchanged on purpose: crate names, binary name, data directory, LICENSE (MIT, upstream copyright retained), logo asset. Renaming those would create merge conflicts on every upstream sync for no user benefit.

## Upstream sync
Branches: `master` plus one permanent sync branch, `sync/upstream`. No other
long-lived branches.
`.github/workflows/upstream-sync.yml` runs weekly (Mon 03:00 UTC) and on manual dispatch:
merges master and upstream/master into `sync/upstream`, then merges
`sync/upstream` into master automatically when the merge is clean, and resets
`sync/upstream` to master. If the merge conflicts, it pushes upstream to
`sync/upstream` and opens a PR to master for manual resolution instead.
Note: pushes made with the workflow token do not trigger CI on master.

## Conflict procedure
1. Merge upstream into `sync/upstream` locally: `git fetch upstream && git merge upstream/master`
2. Conflicts should only touch the files listed above; re-apply the Nyawit API strings/links.
3. `cargo check` + tests, then merge the PR.

## First fork release
`v0.4.1-nyawit.1` — first Nyawit API release from the fork, based on upstream v0.4.1 plus the rebrand above. Tagging `v*` triggers `.github/workflows/release.yml`.
