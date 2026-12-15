# Nyawit workspace format (v1)

A workspace is a plain folder of nested YAML files — Nyawit's own format,
designed to be committed to git and shared with a team. One file per
request, folder, collection and environment keeps diffs and merges small.
Bruno OpenCollection `.yaml` / `.yml` import and export remain available
as interchange formats; Bruno's former `.bru` DSL files are no longer
read. This is the native storage.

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
