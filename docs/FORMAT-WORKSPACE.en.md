# Workspace and collection format

Nyawit API's storage model is Bruno's model: a workspace is a folder
with `workspace.yml`, a collection is a folder with
`opencollection.yml`, requests and folders are OpenCollection YAML
files in that tree, and environments are YAML files under
`environments/`. The same folder opens in Bruno and in Nyawit API with
no import/export step. The technical explanation is in
[BRUNO-WORKSPACE-MODEL.md](BRUNO-WORKSPACE-MODEL.md); this document is
the user-facing version (the Indonesian original is
[FORMAT-WORKSPACE.md](FORMAT-WORKSPACE.md)).

## Layout

```text
my-workspace/
  workspace.yml            opencollection: 1.0.0, info {name, type: workspace},
                           collections [{name, path, remote?}], specs, docs
  .gitignore               Bruno's, as-is
  collections/
    auth-service/
      opencollection.yml   info {name}, bundled: false,
                           extensions.bruno.ignore [node_modules, .git],
                           request.variables = collection variables
      .gitignore
      environments/
        dev.yml            name + variables [{name, value|secret, description,
                           enabled, type}], optional extends
      users/
        folder.yml         info {name, type: folder, seq}, request {auth: inherit}
        list-users.yml     info {name, type: http, seq}, http {method, url,
                           headers, params, body, auth}, settings, runtime
                           scripts, examples (saved responses)
  environments/            workspace (global) environments, same file shape
    dev.yml
```

- Identity is where the file lives: workspace/collection/folder/
  request are found from path and name. No ID/UUID is written into
  project files. In memory the app derives a deterministic ID from the
  folder path and the name chain so open tabs and history can refer to
  a request; a rename/move inside the app remaps those references.
- `info.seq` orders siblings, folders and requests interleaved, as in
  Bruno.
- Unknown keys written by Bruno (for example `specs`, `docs`, or newer
  Bruno fields) are preserved as-is when a manifest is rewritten.
- A collection path in `workspace.yml` is relative when the collection
  sits under the workspace and absolute when it is elsewhere — the
  same as Bruno writes. A `remote` entry records that collection's own
  Git repository ("Connect to Git").

## What is not in the project folder

The session (open tabs), history, the active-environment choice, and
other machine-local state live outside the workspace folder, in the
app data directory under a per-workspace state root. No Nyawit-specific
file is written into the workspace or collection folder, so Bruno
reads it as its own.

Environment secrets follow Bruno: a secret variable is written as a
name with `secret: true` and no value. Its value is filled in on each
machine and stored in that machine's app data
(`.nyawit/env-secrets.json` in the per-workspace state root,
owner-only permissions, keyed by workspace + owning folder +
environment + variable), so it survives restarts without ever entering
a project file, an export (except through the explicit "Include
secrets" switch in the export dialog), generated docs, or git. Unlike
Bruno's storage, this file is not encrypted — plain JSON protected by
file permissions only.

## Legacy formats

- A Bruno `.bru` folder (with `bruno.json`) must migrate to YAML
  before it opens, on every path in: opening a collection folder or a
  workspace containing it, switching to that workspace, starting with
  that workspace active, cloning or pulling it with Git, importing it
  in place, reloading after an external change, and saving into it.
  The migration dialog/banner offers a backup choice (on by default):
  the `.bru` files and `bruno.json` are first copied to
  `.nyawit/bru-backup-<timestamp>/` inside the folder, secrets
  included as they are. Agreeing migrates with detailed progress —
  the YAML tree above is written, the `.bru` files it replaces are
  deleted, `bruno.json` is left alone — then the project opens and a
  result report dialog shows the counts per folder, any files that
  could not be imported, and where the backup was kept. Cancel does
  not open the project and leaves the folder exactly as it was; there is no
  opening without migrating, and no silent migration. The CLI and
  MCP refuse legacy `.bru` folders the same way. Importing a `.bru`
  file or folder as a copy is separate: the source is never touched.
- A legacy native Nyawit workspace (`workspace.nyawit.yaml` plus
  UUID-bearing `*.nyawit.yaml` files, a Rustman inheritance) is
  migrated once, automatically, when opened: the Bruno layout is
  written, the native files are backed up to
  `.nyawit/native-backup-<millis>/` inside the workspace, then
  deleted. The legacy format is described in
  [WORKSPACE-FORMAT.md](WORKSPACE-FORMAT.md).
- Other import/export formats (Postman, OpenAPI, Insomnia, cURL) are
  unchanged; opening a Bruno folder is not an import.

## Saved response examples

A response can be saved as a named example on its request, as in
Bruno: from the Save Response action on the response panel, with a
name and description. The example is stored in the request file under
`examples:` (`name`, `description`, `request {url, method, headers,
params, body}`, `response {status, statusText, headers, body {type,
data}}`) — Bruno's schema, readable and writable by both apps.
Examples appear nested under the request in the sidebar with their
status code; opening one shows the saved request and response, and it
can be renamed, deleted, or tried as a temporary tab that is never
written to disk.

## Acknowledged limits

- Bruno's CLI runs a collection folder, not a workspace root;
  `nyawit-cli` runs both.
- Folder-level defaults in YAML `folder.yml` (headers/auth/scripts
  other than `auth: inherit`) are not inherited yet; `folder.bru`
  defaults are.
- Bruno `docs`, tags, and assertions do not have a full home in the
  app yet: assertions in a `.bru` file become a test-script comment,
  and a `docs` field is reported on import.
- Digest, NTLM, AWS SigV4, OAuth1, and WSSE auth cannot be sent yet;
  importing them warns rather than silently dropping them.
- Collection import provenance (`source`) is kept in memory and in the
  migration backup only; Bruno files have nowhere to put it.
