# Workspace & collection model — Bruno/OpenCollection YAML

Status: implemented on `development`. The storage model is Bruno's:
a workspace is a folder with `workspace.yml`, a collection is a folder
with `opencollection.yml`, requests and folders are YAML files in that
tree, and environments are YAML files under `environments/`. The same
folder opens in Bruno and in Nyawit API with no import/export step.

The shape below was verified against the Bruno 4.4.0 desktop app and
the official `@usebruno/cli` 4.4.0 (`bru`) running in a VM: workspace,
collection, folder, request, environment and saved-example files were
created in Bruno and read back here, and folders written here were run
by `bru`.

## Layout

```text
my-workspace/
  workspace.yml            opencollection: 1.0.0, info {name, type: workspace},
                           collections [{name, path, remote?}], specs, docs
  .gitignore               Bruno's, verbatim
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

- Identity is the file's place: workspace/collection/folder/request
  are found by path and name. No id is written to any project file.
  In memory the app derives a deterministic id from the folder path
  plus the name chain so open tabs and history can refer to a request;
  renaming or moving inside the app remaps those references.
- `info.seq` orders siblings, folders and requests interleaved, as in
  Bruno.
- Unknown keys Bruno writes (for example `specs`, `docs`, or fields a
  newer Bruno adds to `workspace.yml`) are preserved verbatim when the
  manifest is rewritten.
- Collection paths in `workspace.yml` are relative when the collection
  lives under the workspace, absolute when it lives elsewhere — the
  same as Bruno writes them. A `remote` entry records a collection's
  own Git repository ("Connect to Git").

## What is not in the project folder

Session (open tabs), history, the active-environment choice and other
machine-local state live outside the workspace folder, in the app data
directory under a per-workspace state root. Nothing Nyawit-specific is
written into the workspace or collection folders, so Bruno reads them
as its own.

Environment secrets follow Bruno: a secret variable is written as a
name with `secret: true` and no value. The value is filled in on each
machine and kept in that machine's app data (the per-workspace state
root's `.nyawit/env-secrets.json`, owner-only permissions, keyed by
workspace + owning folder + environment + variable), so it survives a
restart without ever entering the project files, exports (unless the
export dialog's explicit "Include secrets" switch is on), generated
docs, or git. The store is encrypted at rest with AES-256-GCM under
a random key in a separate owner-only file (`env-secrets.key`, same
directory), so the secrets file alone — in a backup, a sync folder,
or a stray commit — reveals nothing, and a tampered file is refused
rather than overwritten. It is not OS-keyring encryption like
Bruno's: anyone who can read both files as the same OS user can
decrypt. Plain version-1 stores from older builds still load and
are rewritten encrypted on the next save.

## Legacy formats

- Bruno `.bru` folders (with `bruno.json`) ask before opening.
  Opening one (a collection folder, a workspace holding one, switching
  to such a workspace, or starting with one active) shows a migration
  dialog first. Agreeing migrates with detailed progress — the YAML
  tree above is written, the `.bru` files it replaced are removed,
  `bruno.json` is left untouched — and then the project opens.
  Refusing migration opens the project as-is, fully working from its
  `.bru` files, untouched. Saving in that mode asks again before
  migrating — nothing migrates silently; refusing there keeps the
  edits in memory only. Cancelling does not open the project and
  leaves the folder exactly as it was.
- The former Nyawit-native workspace (`workspace.nyawit.yaml` plus
  `*.nyawit.yaml` files carrying UUIDs, the Rustman inheritance) is
  migrated once, automatically, when opened: the Bruno layout is
  written, the native files are backed up under
  `.nyawit/native-backup-<millis>/` inside the workspace, then removed.
  See `docs/WORKSPACE-FORMAT.md` for the legacy format description.
- Postman, OpenAPI, Insomnia and the other import/export formats are
  unchanged; opening a Bruno folder is not an import.

## Saved response examples

A response can be saved as a named example on its request, as in
Bruno: from the response panel's Save Response action, with a name and
description. Examples are stored in the request file under
`examples:` (`name`, `description`, `request {url, method, headers,
params, body}`, `response {status, statusText, headers, body {type,
data}}`) — Bruno's schema, readable and writable by both apps. They
appear nested under the request in the sidebar with their status code;
opening one shows the saved request and response, and it can be
renamed, deleted, or tried as a transient tab that is never written
to disk. Examples in legacy `.bru` files are read and migrate to the
YAML shape on save.

## Known limits

- Bruno's CLI runs a collection folder, not a workspace root
  ("You can run only at the root of a collection"); `nyawit-cli` runs
  either.
- Folder-level defaults in YAML `folder.yml` (headers/auth/scripts
  beyond `auth: inherit`) are not inherited yet; `.bru` folder
  defaults are.
- Bruno `docs`, tags and assertions have no full home in the app yet:
  assertions in `.bru` files become test-script comments, `docs`
  fields are reported on import.
- Digest, NTLM, AWS SigV4, OAuth1 and WSSE auth cannot be sent yet;
  importing them warns instead of silently dropping them.
- A collection's import provenance (`source`) is kept in memory and in
  the migration backup only; Bruno's files have no place for it.
