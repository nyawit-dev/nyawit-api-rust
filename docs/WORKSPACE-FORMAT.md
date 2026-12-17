# Nyawit workspace format (v1) — legacy, migrated on open

> This format is no longer written. The storage model is now Bruno's
> OpenCollection YAML (`workspace.yml` + `collections/<name>/opencollection.yml`,
> see `docs/BRUNO-WORKSPACE-MODEL.md`). A workspace in the format below is
> migrated automatically the first time it is opened: the Bruno layout is
> written, these files are backed up under `.nyawit/native-backup-<millis>/`,
> then removed. The description is kept so the backup stays readable.
> Bruno's former `.bru` DSL folders are likewise read and migrated to YAML
> on first save.

A workspace was a plain folder of nested YAML files — Nyawit's own format,
designed to be committed to git and shared with a team. One file per
request, folder, collection and environment kept diffs and merges small.

## Layout

```text
workspace.nyawit.yaml                  manifest
collections/
  payments-api-a1b2c3d4/
    collection.nyawit.yaml
    invoices-e5f6a7b8/
      folder.nyawit.yaml
      create-invoice.nyawit.yaml
      refunds-c9d0e1f2/
        folder.nyawit.yaml
        refund-invoice.nyawit.yaml
environments/
  staging-1234abcd.nyawit.yaml
.gitignore                             local state, generated
.nyawit/index.db                       rebuildable index cache (gitignored)
nyawit.db                              history/session/secrets (gitignored)
```

Folder nesting on disk *is* the folder tree: a request file lives beside
the `folder.nyawit.yaml` of its folder, or beside `collection.nyawit.yaml`
at the collection root. Directory names are `<slug>-<short-id>` so renames
in the app move files predictably and two same-named folders never clash.

## Files

Every file starts with the format version and its kind:

```yaml
nyawit: 1
kind: request
id: 3f9c…-uuid
collection_id: …
group_id: …
sort_order: 2
name: Create invoice
method: POST
url: https://api.example/invoices
headers: []
params: []
body: '{}'
# …the remaining request fields, as in the app
```

- `workspace.nyawit.yaml` — `{nyawit, kind: workspace, name}`
- `collection.nyawit.yaml` — `{nyawit, kind: collection, id, name, created_at, source?}`
- `folder.nyawit.yaml` — `{nyawit, kind: folder, id, name, sort_order}`
- `*.nyawit.yaml` (request) — `{nyawit, kind: request, …request fields}`
- `environments/*.nyawit.yaml` — `{nyawit, kind: environment, id, name, variables}`

Unknown fields are ignored by older builds; a future `nyawit: 2` will be
migrated on open. Hand-editing files is supported — the app picks external
changes up on open/switch, and the index reindexes only what changed.

## What never enters the files

Credentials are stripped on every write, the same rules as shared exports:
bearer tokens, Basic passwords, API key values, JWT secrets, cookie values,
credential headers, URL passwords, and credential-named environment
variables are blanked. The real values stay in the local SQLite database
(`nyawit.db`, gitignored) and merge back by id when the workspace opens.
History, open tabs/session and the active environment are likewise local
SQLite state, never committed. Prefer `{{variable}}` references for shared
secrets; each teammate keeps their own values locally.

## Performance

- `.nyawit/index.db` is a rebuildable SQLite cache: per-file mtime/size/hash
  plus an FTS5 index over names and URLs. Listing and searching a large
  workspace read the index, not the files.
- Opening one request reads exactly its file (lazy loading).
- Reindexing is incremental: only new/changed files are parsed; deleted
  files drop out. `poll_changes` is the watcher check (external edits,
  `git pull`) without parsing anything.
- Writes are atomic (temp file + rename) and incremental: autosave writes
  only files whose content hash changed.
- Deleting `.nyawit/` is always safe; it rebuilds from the files.

## Collaboration

Commit the folder (the generated `.gitignore` keeps local state out).
Teammates clone it, open it as a workspace, and pull/push as usual. Because
each request is its own file, conflicts are rare and readable. Secrets
never travel with the repo, so a fresh clone has blank credential fields
until each person fills their own.

When a merge does conflict, the workspace menu's **Git: resolve merge
conflicts…** lists every conflicted file (git index stages and leftover
`<<<<<<<` markers alike), shows ours and theirs side by side, and writes
and stages the side you pick; autosave never overwrites a conflicted file,
and commit/push refuse until conflicts are resolved. A saved request's
**Git history…** menu entry lists the commits that touched its file,
previews each version, and can restore one (as an ordinary uncommitted
edit to review and commit).

A new workspace can also start from a built-in template (Blank, REST CRUD,
Auth flow, GraphQL) in the create dialog; a template is just ordinary
collections, folders, requests and environments written as these files,
with `{{variable}}` references instead of secrets.

## Bruno-style collection folders

The direction of travel is Bruno's model: one collection is one folder,
anywhere the user puts it, and the folder *is* the storage — there is no
container workspace holding every collection. `nyawit-store`'s
`collection_folder` module already implements that folder in pure
OpenCollection format:

```text
<collection folder>/
  bruno.json                  (or opencollection.yml — one marker is enough)
  opencollection.yml          written by Nyawit API on save
  <folder>/folder.yml
  <folder>/<request>.yml
  environments/<env>.yml
```

Files Nyawit API writes here open in Bruno, and folders Bruno writes
open here. The folder carries no app state at all — no session, no
history, no local secrets file — exactly as in Bruno: what is in the
YAML files is the collection. Credential values follow the caller's
export options (the app's folder save keeps them, as Bruno writes them),
so keeping a secret out of git is the user's `.gitignore`, as in Bruno.

`collection_registry` (`collection_folders.json` in the data directory)
remembers which folders were opened and which is active, by absolute
path; forgetting a folder never touches its files or its git history.

Git is managed per folder: the repository root is the collection folder
itself or a monorepo enclosing it, and commit-on-save commits exactly
the collection folders a save rewrote.

The app wiring is in place alongside the workspace format above:
boot merges every registered folder's collection beside the workspace's
own (ids are derived from the folder path, so tabs stay bound across
restarts), a manual save writes folder collections back to their
folders — never into the workspace files — the disk watcher and the
conflict resolver cover each folder, and the workspace menu's Git
actions and request history resolve to the active collection's own
folder. Folder environments merge at load beside the workspace's own
(tracked by stable id) and save back to their folder's `environments/`;
the store path drops writes for them so no shadow copy lands in the
workspace files. The Collections menu's "Convert active collection to
folder…" moves a workspace-native collection into a new folder under a
picked parent (refusing an occupied target), registers it, and removes
the workspace copy.

A Bruno workspace folder opens the same way: `bruno_workspace` reads
its `workspace.yml` (`type: workspace`, `collections: [{name, path,
remote?}]` with paths resolved relative to the workspace root), merges
every listed collection folder beside the workspace's own, and reads
the root `environments/` as the global environments shared by all of
them. Saves write those folders back in place and the global
environments back to `<workspace>/environments/` (credential variables
as `secret: true`, as Bruno writes them); the native workspace sync is
skipped for a Bruno-only workspace, so no `workspace.nyawit.yaml` is
written into Bruno's folder. `set_collection_remote` records a
collection's separate Git remote in the manifest — Bruno's "Connect to
Git" — after which the collection carries its own repository.
