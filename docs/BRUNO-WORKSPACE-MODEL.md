# Workspace & collection model — terminology (experiment)

Status: discussion notes only. Nothing in this document changes code
or on-disk formats yet; it records the agreed vocabulary so the
planned experiment can proceed without disturbing `development`.

## Bruno's model (docs.usebruno.com, Bruno 3.x/4.x)

- **Collection** — always a folder on disk (`opencollection.yml`, or
  `bruno.json` in the legacy format), holding requests, folders and
  its own `environments/`. A collection can be created inside the
  active workspace or at a custom location anywhere, and can be
  opened directly from an existing folder (Open Collection scans
  nested folders for `opencollection.yml` / `bruno.json`).
- **Workspace** — a container/grouping of collections (and API
  specs). Two kinds:
  - *Default Workspace*: created automatically, stored in Bruno's
    application-data folder, cannot be closed or deleted.
  - *Custom Workspace*: stored at a chosen location (default
    `~/Documents/bruno`). On disk it is a folder:
    `workspace.yml` (name + list of collections + specs),
    `collections/`, and `environments/`. Collection paths in
    `workspace.yml` may point inside (`collections/<name>`) or
    outside (`../../other-projects/<name>`) that folder; Bruno's
    "Move into Workspace" copies an external collection under
    `<workspace>/collections/<name>` and re-registers its path.
- **Global environments** — since Bruno 3.0 they live in the
  workspace's own `environments/` folder: workspace-scoped,
  version-controllable, selection persisted per workspace. (Bruno
  2.x kept them app-global in the application-data folder.)
- **Collection environments** — `environments/*.yml|*.bru` inside
  the collection folder; only that collection's requests use them.
  A collection may also carry a *default environment* in its
  config (`bruno.json` / `extensions.bruno.defaultEnvironment`),
  applied when no recent selection exists.

So: only the collection must be a folder. A custom workspace is
also a folder on disk, but it is a grouping whose collection
entries may live inside or outside it.

## Agreed vocabulary for Nyawit

| Term | Meaning |
|---|---|
| Workspace | Grouping of collections + the workspace's global environments; on disk currently a folder (native or Bruno `workspace.yml`) holding globals, session state, and optionally collections |
| Collection | Always a folder on disk (`opencollection.yml` / `bruno.json`, or a native subfolder of a native workspace), holding requests + its own `environments/` |
| Global (env) | Workspace-scoped environment variables — this workspace only, never shared across workspaces |
| Collection env | Environment variables owned by one collection, applied to that collection's requests |

## Where Nyawit is now (development tip `b1bca5f`)

- Native workspaces are folders under the app-data dir
  (`workspaces/<id>/`, see `docs/WORKSPACE-FORMAT.md`); Bruno
  workspace folders (`workspace.yml` + `collections/` +
  `environments/`) open as workspaces too.
- Collections can live inside a workspace folder
  (`collections/<slug-id>/` native, or manifest-listed Bruno
  folders) or as standalone registered folders opened beside the
  workspace (`CollectionFolderRegistry`, managed from the Collections
  panel's "New" menu).
- Environments resolve as: workspace global scope (id `global`,
  loads per workspace) → collection variables → the collection's
  folder environments → the explicitly active environment
  (`feat(env): scope environments per collection`, `4334227`).
  The picker only offers workspace envs + the active tab
  collection's envs.

## Open decisions for the experiment

1. Should a workspace become purely logical (registry entry +
   app-data state, no folder of its own), with every collection a
   standalone folder like Bruno's "open collection" flow — or does
   the workspace folder stay the default home, with external
   collection folders as the exception?
2. **Servertest (decided):** use the standalone folder at
   `Sampel/Servertest/collection/` registered as an opened external
   collection folder (`CollectionFolderRegistry`), rather than keeping
   a nested copy inside the `"test api"` workspace folder.
3. Should a collection's folder environment be *auto-applied*
   (current Nyawit behaviour after `4334227`) or follow Bruno's
   *default environment* fallback (only when no recent selection
   exists)?
