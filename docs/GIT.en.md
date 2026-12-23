# Git

Collections and workspaces are plain folders of YAML files, so Git is
the version control for them — the same arrangement Bruno uses. Nyawit
API follows Bruno's three shapes, and splits the Git UI the Android
Studio way: a slim Commit panel in the sidebar, the Log in its own
bottom panel, the branch in the status bar, push/pull and conflict
resolution as their own dialogs, and file diffs as a full-width editor
tab. Nothing is stacked into one menu.

Local work runs on git2 (vendored libgit2); clone, fetch, pull and
push go through your system git, so they use the SSH keys and logins
you already have.

## The three shapes (Bruno's)

| Shape | Where `.git` lives | What it tracks |
| --- | --- | --- |
| Workspace-level | The workspace root, beside `workspace.yml` | The whole workspace: every collection under it, plus workspace environments |
| Collection-level | The collection folder itself, beside `opencollection.yml` | That one collection, opened on its own with no workspace around it |
| Hybrid — Connect to Git | A collection folder inside a workspace carries its own `.git` | That collection in its own repository, excluded from the workspace's repository |

### Workspace-level

One repository at the workspace root tracks everything under it. This
is the shape to pick when a team shares a whole workspace. Opening a
folder that is not a repo asks before running `git init` — the app
never initialises a repository behind your back.

### Collection-level

A collection folder opened on its own is its own repository. There is
no workspace around it; the Source Control panel works on that folder.

### Hybrid: Connect to Git

Inside a workspace, one collection can be connected to its own
repository — Bruno's **Connect to Git**, on the collection's own menu.
The collection folder then carries its own `.git`, and the workspace
manifest (`workspace.yml`) records the collection's remote in its
`remote` entry. From then on the collection drops out of the
workspace's repository and is committed, pulled and pushed separately;
a Git icon sits beside connected collections in the sidebar so the
split is visible. The other collections in the workspace stay in the
workspace repository as before.

Several repositories can be handled at once: the panel lists the
workspace repository and each connected collection's repository, and
you pick which one you are working in.

## The panels

### Commit panel (sidebar)

The slim Source Control panel in the sidebar lists the changed files
grouped, each with a checkbox, a commit message field, and **Commit**
/ **Commit and Push**. It commits the workspace and collection YAML
files as they are on disk. A changed file's diff opens as a full-width
editor tab — never squeezed into the sidebar — and the diff's right
side is editable with an explicit save; invalid YAML is refused
without damaging the file.

Commits are manual by default. The optional **Commit on save** in
Settings → Git commits a workspace folder after autosave; it is off
unless you turn it on.

Commits use the name and email `git commit` would use in that repo,
unless you set both in Settings → Git. Nyawit API never changes your
git config.

### Log (bottom panel)

The Log has its own bottom panel, with a branch graph: colourful
per-branch lanes with rounded branch/merge elbows, ringed commit
dots, and message | date | author | hash columns, drawn by the
`GitLogGraph` component from nyawit-editor-components. It shows local
and fetched remote branches, and any commit can be restored from
there. The panel can be dragged taller and remembers its height.

### Branch (status bar)

The current branch sits in the status bar with a popup to switch or
create branches. Switching branches with uncommitted changes asks you
to commit or discard them first.

### Push and pull (their own dialogs)

Push and pull are separate dialogs, showing ahead/behind state against
the remote before anything moves. After a pull, branch switch or
restore, tabs without edits update in place, and edited tabs offer
**Reload** or **Keep mine** — your unsaved work is never silently
overwritten.

### Conflicts

Merge conflicts are resolved in the app's conflict dialog, per file:
**Keep mine**, **Use theirs**, or **Keep both** (both versions, one
after the other). Nothing is auto-resolved behind your back.

### Manage tab

The Git window's **Manage** tab stashes uncommitted work (optionally
with untracked files; apply, pop or drop each entry), creates
lightweight or annotated tags on HEAD, and manages every remote —
add, rename, repoint, remove, fetch or push to a chosen one.

## Secrets never enter a commit

Tokens, passwords, API keys and cookies are stripped from the files
Nyawit API commits and kept in local app data. Auth fields, cookies,
credential headers and query parameters whose name looks like a
credential are blanked in the committed file — a secret under an
innocent parameter name stays in the file, so name credential
parameters like credentials. A pull, branch switch or restore keeps
your local values. Environment secret values likewise live outside
the project folder (see [FORMAT-WORKSPACE.en.md](FORMAT-WORKSPACE.en.md))
and never reach git.

## Command line: `nyawit-cli git`

The same work from a terminal, on a workspace or collection folder
that is a git repository. `PATH` is that folder and defaults to the
current folder; `--path <PATH>` says it outright.

```sh
nyawit-cli git status [PATH] [--json]     # branch, ahead/behind, changed files
nyawit-cli git diff [PATH] [-- <file>]    # uncommitted changes, or one file's
nyawit-cli git stage [PATH] <file...>     # unstage and discard work the same
                                          # way; discard also needs --yes
nyawit-cli git commit [PATH] -m <MSG> [--all]
                                          # staged files, or everything with
                                          # --all; identity is git's own
                                          # user.name/user.email for the folder
nyawit-cli git log [PATH] [-n N] [--json] # recent commits [default: 20]
nyawit-cli git branch [PATH] [<name>]     # list branches (* is current), or create
nyawit-cli git switch [PATH] <name>       # switch branch; refuses while dirty
nyawit-cli git fetch|pull|push [PATH]     # talk to the origin remote
nyawit-cli git init [PATH]                # make the folder a git repository
```

For `stage`, `unstage`, `discard` and `branch`, a first argument that
is an existing folder is read as `PATH`, so `git stage a.yml b.yml`
stages in the current folder and `git stage ../api a.yml` stages in
`../api`; use `--path` when a file or branch name could be mistaken
for a folder. Exit status is 0 when the action worked and 2 when it
failed.

The CLI git actions are for humans at a terminal. AI agents over MCP
have no Git access at all: Git mutations stay yours (see
[MCP.md](MCP.md)).
