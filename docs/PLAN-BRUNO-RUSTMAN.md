# Plan: Bruno philosophy × Rustman philosophy

Nyawit API combines two proven ideas:

- **From Bruno:** collections as plain files in a folder, nested, diffable,
  committable to Git, collaboration by clone/pull/push, no account, no cloud,
  secrets never in the repo.
- **From Rustman:** a fast native Rust app (iced, no webview), SQLite for
  local state, zero telemetry, a built-in code editor, Git integration,
  scripting without a JS runtime.

The result is a hybrid: **the workspace folder is the source of truth**
(own versioned YAML format), and **SQLite is local-only state** — a
rebuildable index/search cache plus history, session and secrets.

## Phase 1 — Multiple workspaces ✅

Registry (`workspaces.json`) of workspaces under the base data directory;
create / open / switch / rename / delete / recent; each workspace isolated;
the pre-existing data becomes `Default` in place. Switcher UI in the
sidebar with dialogs; read-only windows cannot manage workspaces; a
workspace open in another window cannot be switched into or deleted.

## Phase 2 — File workspace, own YAML format ✅

Nested `*.nyawit.yaml` files, format version 1 (`nyawit: 1`, `kind:` per
file): manifest, collection, folder, request, environment — see
`docs/WORKSPACE-FORMAT.md` for the schema. One file per item, folder nesting
on disk is the tree, `<slug>-<short-id>` directories. Credentials stripped
on every write; a generated `.gitignore` keeps local state out of git.
Atomic writes (temp + rename), incremental sync (only changed hashes are
written, deleted items' files are removed).

## Phase 3 — Index, FTS, lazy loading, watcher ✅

`.nyawit/index.db` (gitignored, rebuildable): per-file mtime/size/hash,
incremental reindex (only new/changed files parsed), FTS5 search over names
and URLs, lazy single-request loading, `poll_changes` watcher check for
external edits / `git pull`. Listing and searching large workspaces read
the index, not the files.

## Phase 4 — Bruno / Postman bridge ✅

Import and export Bruno `.bru` and OpenCollection `.yaml`/`.yml` (nested
folders, environments, auth/headers/body/scripts), Postman collections, and
the other upstream formats. Bruno stays an interchange format; the native
storage is Phase 2's YAML. Round-trip fixture tests cover the bridge.

## Phase 5 — In-app Git for the workspace

The workspace folder is a git repository the app can work with directly:
status of workspace files, commit, pull and push from the existing Git
panel, with secrets structurally unable to enter a commit (Phase 2
stripping + `.gitignore`). External changes from a pull are picked up by
the Phase 3 watcher/reindex on open and switch.

## Phase 6 — Migration from SQLite collections ✅

First open of a workspace without files materializes the database snapshot
into YAML files; afterwards files win over the database cache, with secrets
and the active environment merged back by id. Autosave, switch and exit
keep files in step incrementally. History/session/secrets remain SQLite.

## Verification criteria

- `cargo fmt` clean for touched files; `cargo clippy` no new warnings;
  `cargo test` green (store, formats, app workspace tests).
- Round-trip tests: nested YAML write → read, secrets absent from files,
  external edit poll/reindex, index rebuild from files alone, deletion sync.
- Migration test: existing database data becomes files; reopening loads
  from files with secrets merged back.
- Visual verification is the owner's, on their machine: switcher menu,
  create/rename/delete dialogs, workspace folder contents after autosave.
- CI/CD is fixed separately by the owner; development branch only, no
  release from this work.
