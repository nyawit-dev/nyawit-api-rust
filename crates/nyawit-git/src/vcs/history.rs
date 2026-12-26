use std::collections::HashMap;
use std::path::Path;

use git2::{
    BranchType, Commit, Delta, Diff, DiffFormat, DiffOptions, ErrorCode, IndexAddOption,
    Repository, Signature, Sort, Status, StatusOptions, build::CheckoutBuilder,
};

use super::error::GitError;
use super::{GitIdentity, open, safe_relative_path};

/// The working diff stops here; beyond it the panel shows a truncation note.
const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
const DIFF_TRUNCATED: &str = "\n… diff truncated at 2 MB\n";

/// One commit as listed in the history panel.
#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub id: String,
    pub message: String,
    /// Seconds since the Unix epoch.
    pub timestamp: i64,
    /// The author's name.
    pub author: String,
    /// The author's email.
    pub author_email: String,
    /// The parent commit ids, first parent first; empty for a root
    /// commit, two or more for a merge. What a branch graph draws its
    /// edges from.
    pub parents: Vec<String>,
    /// The branches and tags pointing at this commit, current branch
    /// first, then local branches, remote-tracking branches and tags,
    /// each by name. Empty for an ordinary commit.
    pub refs: Vec<RefLabel>,
    /// HEAD points at this commit, on a branch or detached.
    pub is_head: bool,
}

/// A branch or tag pointing at a commit, as the Log labels it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefLabel {
    /// A local branch's name, a remote-tracking branch's as
    /// `origin/main`, or a tag's name.
    pub name: String,
    pub kind: RefKind,
    /// The checked-out branch; only a local branch can be.
    pub is_current: bool,
}

/// What a [`RefLabel`] points from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    LocalBranch,
    RemoteBranch,
    Tag,
}

/// One changed path and how it changed: `new`, `deleted`, `renamed`,
/// `modified`, `conflicted` or `changed`. A path can be staged and have
/// further unstaged edits at once; both flags say so.
#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: String,
    pub state: String,
    /// The index differs from HEAD at this path.
    pub staged: bool,
    /// The working tree differs from the index at this path (untracked
    /// files included).
    pub unstaged: bool,
    /// A merge stopped on this path; it needs the conflicts panel, not
    /// staging.
    pub conflicted: bool,
}

/// A branch, local or remote-tracking.
#[derive(Debug, Clone)]
pub struct BranchInfo {
    /// A local branch's name, or a remote-tracking branch's as
    /// `origin/main`.
    pub name: String,
    pub is_head: bool,
    /// A remote-tracking branch (`origin/…`), not a local one.
    pub is_remote: bool,
}

/// The current branch, pending changes and position against `origin`.
#[derive(Debug, Clone, Default)]
pub struct RepoStatus {
    pub branch: String,
    pub changes: Vec<FileChange>,
    pub remote_url: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

/// The current branch, pending changes and position against `origin`.
pub fn status(data_dir: &Path) -> Result<RepoStatus, GitError> {
    let repo = open(data_dir)?;
    let changes = statuses(&repo)?
        .iter()
        .filter_map(|entry| {
            let s = entry.status();
            Some(FileChange {
                path: entry.path().ok()?.to_owned(),
                state: change_kind(s).to_owned(),
                staged: s.intersects(
                    Status::INDEX_NEW
                        | Status::INDEX_MODIFIED
                        | Status::INDEX_DELETED
                        | Status::INDEX_RENAMED
                        | Status::INDEX_TYPECHANGE,
                ),
                unstaged: s.intersects(
                    Status::WT_NEW
                        | Status::WT_MODIFIED
                        | Status::WT_DELETED
                        | Status::WT_RENAMED
                        | Status::WT_TYPECHANGE,
                ),
                conflicted: s.contains(Status::CONFLICTED),
            })
        })
        .collect();

    let branch = branch_name(&repo);
    let remote_url = super::remote::origin_url(&repo);
    let (ahead, behind) = ahead_behind(&repo, &branch).unwrap_or_default();
    Ok(RepoStatus {
        branch,
        changes,
        remote_url,
        ahead,
        behind,
    })
}

/// Working-tree statuses with the index's stat cache refreshed on
/// disk (`update_index`), so the next status over a large repository
/// trusts cached stats instead of re-hashing every file whose stat
/// merely looks racily clean. A read-only index falls back to a plain
/// status rather than failing the panel.
fn statuses(repo: &Repository) -> Result<git2::Statuses<'_>, GitError> {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .update_index(true);
    match repo.statuses(Some(&mut opts)) {
        Ok(statuses) => Ok(statuses),
        Err(_) => {
            let mut opts = StatusOptions::new();
            opts.include_untracked(true).recurse_untracked_dirs(true);
            Ok(repo.statuses(Some(&mut opts))?)
        }
    }
}

/// Branch and change count only, for repositories that are not the
/// panel's active one: no per-file allocation, no remote/ahead-behind
/// work. The count matches [`status`]'s `changes.len()`.
pub fn status_summary(data_dir: &Path) -> Result<(String, usize), GitError> {
    let repo = open(data_dir)?;
    let count = statuses(&repo)?
        .iter()
        .filter(|entry| entry.path().is_ok())
        .count();
    Ok((branch_name(&repo), count))
}

/// The checked-out branch, read from HEAD alone; `None` if `data_dir` is
/// not a repository.
pub fn current_branch(data_dir: &Path) -> Option<String> {
    Repository::open(data_dir)
        .ok()
        .map(|repo| branch_name(&repo))
}

/// The checked-out branch's short name; `main` before the first commit.
fn branch_name(repo: &Repository) -> String {
    repo.head()
        .ok()
        .and_then(|h| h.shorthand().ok().map(str::to_owned))
        .unwrap_or_else(|| "main".to_owned())
}

fn change_kind(s: Status) -> &'static str {
    if s.contains(Status::CONFLICTED) {
        "conflicted"
    } else if s.intersects(Status::WT_NEW | Status::INDEX_NEW) {
        "new"
    } else if s.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
        "deleted"
    } else if s.intersects(Status::WT_RENAMED | Status::INDEX_RENAMED) {
        "renamed"
    } else if s.intersects(Status::WT_MODIFIED | Status::INDEX_MODIFIED) {
        "modified"
    } else {
        "changed"
    }
}

/// Commits ahead of and behind `origin/<branch>`; `None` without upstream.
fn ahead_behind(repo: &Repository, branch: &str) -> Option<(usize, usize)> {
    let local = repo.refname_to_id(&format!("refs/heads/{branch}")).ok()?;
    let upstream = repo
        .refname_to_id(&format!("refs/remotes/origin/{branch}"))
        .ok()?;
    repo.graph_ahead_behind(local, upstream).ok()
}

/// What a commit from `data_dir` would contain: the changed files
/// an add-everything commit stages, and the secret findings that
/// would refuse it. The commit dialog lists these before the user
/// confirms, instead of staging blind.
#[derive(Debug, Clone, Default)]
pub struct CommitPreview {
    pub files: Vec<FileChange>,
    pub secret_findings: Vec<super::guard::SecretFinding>,
}

pub fn commit_preview(data_dir: &Path) -> Result<CommitPreview, GitError> {
    let repo = open(data_dir)?;
    let status = status(data_dir)?;
    // Findings are judged on the working tree as an add-everything
    // commit would stage it, without touching the real index.
    let mut findings = Vec::new();
    for change in &status.changes {
        if change.state == "deleted" {
            continue;
        }
        if super::guard::is_forbidden_commit_path(&change.path) {
            findings.push(super::guard::SecretFinding {
                path: change.path.clone(),
                what: "secret/local-state file must not be committed".to_owned(),
            });
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(data_dir.join(&change.path)) {
            findings.extend(super::guard::secret_findings_in_text(&change.path, &text));
        }
    }
    findings.extend(super::guard::scan_index(&repo)?);
    findings.sort_by(|a, b| a.path.cmp(&b.path));
    findings.dedup();
    Ok(CommitPreview {
        files: status.changes,
        secret_findings: findings,
    })
}

/// How a folder relates to git: its own repository, tracked by an
/// enclosing one (a collection inside a workspace repository), or
/// no repository at all. The label matters: a tracked collection
/// is not "not a repo", and offering to init one inside it would
/// nest a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoContext {
    Own {
        branch: String,
    },
    TrackedByParent {
        root: std::path::PathBuf,
        branch: String,
    },
    None,
    Missing,
}

pub fn repo_context(path: &Path) -> RepoContext {
    if !path.is_dir() {
        return RepoContext::Missing;
    }
    if let Ok(repo) = Repository::open(path) {
        return RepoContext::Own {
            branch: branch_name(&repo),
        };
    }
    match Repository::discover(path) {
        Ok(repo) => match repo.workdir() {
            Some(workdir) => RepoContext::TrackedByParent {
                root: workdir.to_path_buf(),
                branch: branch_name(&repo),
            },
            None => RepoContext::None,
        },
        Err(_) => RepoContext::None,
    }
}

/// Stages everything (except forbidden secret/local-state paths,
/// which the secret scan then refuses if they were already
/// tracked) and commits it as `identity`; returns the commit id.
/// Unresolved conflicts refuse. A merge whose conflicts are all
/// resolved commits as a real merge commit (both parents) and
/// clears the merge state, as `git commit` does.
pub fn commit(data_dir: &Path, identity: &GitIdentity, message: &str) -> Result<String, GitError> {
    if message.trim().is_empty() {
        return Err(GitError::Command("a commit message is required".to_owned()));
    }
    let repo = open(data_dir)?;
    {
        let index = repo.index()?;
        if index.has_conflicts() {
            return Err(GitError::Command(
                "unresolved conflicts; resolve them in the conflicts panel first".to_owned(),
            ));
        }
    }
    let mut index = repo.index()?;
    index.add_all(
        ["*"],
        IndexAddOption::DEFAULT,
        Some(&mut |path: &Path, _matched: &[u8]| {
            // Forbidden paths are never staged by an
            // add-everything commit, gitignore or not.
            i32::from(super::guard::is_forbidden_commit_path(
                &path.to_string_lossy().replace('\\', "/"),
            ))
        }),
    )?;
    index.write()?;
    super::guard::refuse_secret_commit(&repo)?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let signature = Signature::now(&identity.name, &identity.email)?;
    let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let merge_parent = repo
        .find_reference("MERGE_HEAD")
        .ok()
        .and_then(|r| r.peel_to_commit().ok());
    let mut parents: Vec<&Commit<'_>> = parent.iter().collect();
    if let Some(merge_parent) = &merge_parent
        && parent.as_ref().is_none_or(|p| p.id() != merge_parent.id())
    {
        parents.push(merge_parent);
    }
    let oid = repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )?;
    if merge_parent.is_some() {
        repo.cleanup_state()?;
    }
    Ok(oid.to_string())
}

/// Up to `limit` commits reachable from every local branch, every
/// remote-tracking branch already fetched, every tag and HEAD itself,
/// newest first — the Log's all-branches view, so work on a branch that
/// is not checked out and not merged yet still shows. The limit is the
/// whole cost bound: the walk stops there, however large the repository.
/// Empty without commits, or when the log can't be read.
pub fn full_log(data_dir: &Path, limit: usize) -> Vec<CommitInfo> {
    log(data_dir, limit).unwrap_or_else(|e| {
        log::warn!("could not read the git log: {e}");
        Vec::new()
    })
}

fn log(data_dir: &Path, limit: usize) -> Result<Vec<CommitInfo>, GitError> {
    let repo = open(data_dir)?;
    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let labels = ref_labels(&repo);
    if head.is_none() && labels.is_empty() {
        return Ok(Vec::new());
    }
    let mut revwalk = repo.revwalk()?;
    // Every labelled tip, plus HEAD for a detached checkout no branch
    // names. Pushing a tip twice is harmless; libgit2 dedupes the walk.
    for oid in labels.keys() {
        revwalk.push(*oid)?;
    }
    if let Some(head) = &head {
        revwalk.push(head.id())?;
    }
    // Topological keeps a parent below its child in the graph even when
    // commit clocks disagree; time orders the branches against each other.
    revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
    let head_id = head.map(|c| c.id());
    let mut out = Vec::new();
    for oid in revwalk.take(limit) {
        let oid = oid?;
        let commit = repo.find_commit(oid)?;
        out.push(CommitInfo {
            id: oid.to_string(),
            message: commit.message().unwrap_or_default().to_owned(),
            timestamp: commit.time().seconds(),
            author: commit.author().name().ok().unwrap_or_default().to_owned(),
            author_email: commit.author().email().ok().unwrap_or_default().to_owned(),
            parents: commit.parent_ids().map(|id| id.to_string()).collect(),
            refs: labels.get(&oid).cloned().unwrap_or_default(),
            is_head: head_id == Some(oid),
        });
    }
    Ok(out)
}

/// Every branch and tag by the commit it points at. The symbolic
/// `origin/HEAD` is left out: it only repeats another entry. A ref that
/// does not peel to a commit (a tag of a blob, a broken ref) is skipped
/// rather than failing the whole log.
fn ref_labels(repo: &Repository) -> HashMap<git2::Oid, Vec<RefLabel>> {
    let mut out: HashMap<git2::Oid, Vec<RefLabel>> = HashMap::new();
    let mut add = |oid: git2::Oid, label: RefLabel| out.entry(oid).or_default().push(label);
    if let Ok(branches) = repo.branches(None) {
        for (branch, kind) in branches.flatten() {
            if branch.get().symbolic_target().is_ok_and(|t| t.is_some()) {
                continue;
            }
            let (Ok(Some(name)), Ok(commit)) = (branch.name(), branch.get().peel_to_commit())
            else {
                continue;
            };
            add(
                commit.id(),
                RefLabel {
                    name: name.to_owned(),
                    kind: if kind == BranchType::Remote {
                        RefKind::RemoteBranch
                    } else {
                        RefKind::LocalBranch
                    },
                    is_current: branch.is_head(),
                },
            );
        }
    }
    if let Ok(tags) = repo.tag_names(None) {
        for name in tags.iter().filter_map(|name| name.ok().flatten()) {
            let Ok(object) = repo.revparse_single(&format!("refs/tags/{name}")) else {
                continue;
            };
            if let Ok(commit) = object.peel_to_commit() {
                add(
                    commit.id(),
                    RefLabel {
                        name: name.to_owned(),
                        kind: RefKind::Tag,
                        is_current: false,
                    },
                );
            }
        }
    }
    for labels in out.values_mut() {
        labels.sort_by(|a, b| {
            let rank = |l: &RefLabel| match (l.is_current, l.kind) {
                (true, _) => 0,
                (_, RefKind::LocalBranch) => 1,
                (_, RefKind::RemoteBranch) => 2,
                (_, RefKind::Tag) => 3,
            };
            (rank(a), &a.name).cmp(&(rank(b), &b.name))
        });
    }
    out
}

/// Uncommitted changes as a patch, untracked files included with their
/// content, so a never-committed collection shows up as well. Capped at
/// [`MAX_DIFF_BYTES`].
pub fn working_diff(data_dir: &Path) -> Result<String, GitError> {
    let repo = open(data_dir)?;
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    let diff = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))?;
    render_patch(&diff)
}

/// One file's uncommitted changes as a patch against HEAD: staged and
/// unstaged edits together, and an untracked file with its whole content
/// as added lines. Empty when the file matches HEAD. Capped like
/// [`working_diff`].
pub fn file_diff(data_dir: &Path, path: &str) -> Result<String, GitError> {
    let relative = safe_relative_path(path)?;
    let repo = open(data_dir)?;
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        // The path is a file name, not a pattern: a `[` in it matches
        // itself, never a set of other files.
        .disable_pathspec_match(true)
        .pathspec(&relative);
    let diff = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))?;
    render_patch(&diff)
}

/// The files `commit_id` changed against its first parent, by path; a
/// root commit lists everything it holds as `new`. Empty when the commit
/// can't be read.
pub fn commit_files(data_dir: &Path, commit_id: &str) -> Vec<FileChange> {
    commit_files_inner(data_dir, commit_id).unwrap_or_else(|e| {
        log::warn!("could not list the files of commit {commit_id}: {e}");
        Vec::new()
    })
}

fn commit_files_inner(data_dir: &Path, commit_id: &str) -> Result<Vec<FileChange>, GitError> {
    let repo = open(data_dir)?;
    let commit = repo.find_commit(git2::Oid::from_str(commit_id)?)?;
    let tree = commit.tree()?;
    let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
    let mut diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
    // A renamed request file reads as one rename, not a deletion plus a
    // new file.
    diff.find_similar(None)?;
    let mut out: Vec<FileChange> = diff
        .deltas()
        .filter_map(|delta| {
            let state = match delta.status() {
                Delta::Added | Delta::Copied | Delta::Untracked => "new",
                Delta::Deleted => "deleted",
                Delta::Renamed => "renamed",
                Delta::Modified | Delta::Typechange => "modified",
                Delta::Conflicted => "conflicted",
                Delta::Unmodified | Delta::Ignored | Delta::Unreadable => return None,
            };
            let file = if delta.status() == Delta::Deleted {
                delta.old_file()
            } else {
                delta.new_file()
            };
            Some(FileChange {
                path: file.path()?.to_string_lossy().replace('\\', "/"),
                state: state.to_owned(),
                staged: false,
                unstaged: false,
                conflicted: false,
            })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// `diff` as patch text, capped at [`MAX_DIFF_BYTES`] with a truncation
/// note where it was cut.
fn render_patch(diff: &Diff<'_>) -> Result<String, GitError> {
    let mut out = String::new();
    let printed = diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
        let text = String::from_utf8_lossy(line.content());
        if out.len() + 1 + text.len() > MAX_DIFF_BYTES {
            out.push_str(DIFF_TRUNCATED);
            return false;
        }
        if matches!(line.origin(), '+' | '-' | ' ') {
            out.push(line.origin());
        }
        out.push_str(&text);
        true
    });
    match printed {
        Err(e) if e.code() == ErrorCode::User && out.ends_with(DIFF_TRUNCATED) => Ok(out),
        other => other.map(|()| out).map_err(GitError::from),
    }
}

/// Every branch, local first, then remote-tracking (`origin/…`), so a
/// branch popup can show both. The symbolic `origin/HEAD` is left out:
/// it only points at another entry in the same list.
pub fn branches(data_dir: &Path) -> Result<Vec<BranchInfo>, GitError> {
    let repo = open(data_dir)?;
    let mut out = Vec::new();
    for item in repo.branches(None)? {
        let (branch, kind) = item?;
        if branch.get().symbolic_target().is_ok_and(|t| t.is_some()) {
            continue;
        }
        if let Ok(Some(name)) = branch.name() {
            out.push(BranchInfo {
                name: name.to_owned(),
                is_head: branch.is_head(),
                is_remote: kind == BranchType::Remote,
            });
        }
    }
    // libgit2 walks refs in name order, which already puts heads before
    // remotes; sorting keeps that promise explicit.
    out.sort_by(|a, b| (a.is_remote, &a.name).cmp(&(b.is_remote, &b.name)));
    Ok(out)
}

/// Branches off HEAD; an existing branch of that name is an error.
pub fn create_branch(data_dir: &Path, name: &str) -> Result<(), GitError> {
    let repo = open(data_dir)?;
    let head = repo.head()?.peel_to_commit()?;
    repo.branch(name, &head, false)?;
    Ok(())
}

/// What a branch switch may do to uncommitted changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkout {
    /// Refuse with [`GitError::Dirty`] while anything is uncommitted.
    Safe,
    /// Overwrite uncommitted edits to tracked files. Files never committed
    /// stay.
    DiscardChanges,
}

/// Switches to the local branch `name`.
pub fn checkout_branch(data_dir: &Path, name: &str, mode: Checkout) -> Result<(), GitError> {
    let repo = open(data_dir)?;
    let refname = format!("refs/heads/{name}");
    let target = repo.revparse_single(&refname)?;
    let mut opts = CheckoutBuilder::new();
    match mode {
        Checkout::Safe => {
            let dirty = uncommitted(&repo)?;
            if !dirty.is_empty() {
                return Err(GitError::Dirty(dirty));
            }
            opts.safe();
        }
        Checkout::DiscardChanges => {
            opts.force();
        }
    }
    repo.checkout_tree(&target, Some(&mut opts))?;
    repo.set_head(&refname)?;
    Ok(())
}

/// Every path with uncommitted changes, untracked files included.
fn uncommitted(repo: &Repository) -> Result<Vec<String>, GitError> {
    Ok(statuses(repo)?
        .iter()
        .filter_map(|entry| entry.path().ok().map(str::to_owned))
        .collect())
}

/// One commit that touched one file, as listed in a request's history.
#[derive(Debug, Clone)]
pub struct FileCommit {
    pub id: String,
    pub message: String,
    /// Seconds since the Unix epoch.
    pub timestamp: i64,
    pub author: String,
}

/// Up to `limit` commits that changed `path` (relative to `data_dir`),
/// newest first: a commit counts when the file's blob differs from its
/// first parent's. Empty without a repository or commits.
pub fn file_log(data_dir: &Path, path: &str, limit: usize) -> Vec<FileCommit> {
    file_log_inner(data_dir, path, limit).unwrap_or_else(|e| {
        log::warn!("could not read the history of {path}: {e}");
        Vec::new()
    })
}

fn blob_id(commit: &Commit<'_>, path: &Path) -> Option<git2::Oid> {
    commit
        .tree()
        .ok()?
        .get_path(path)
        .ok()
        .map(|entry| entry.id())
}

fn file_log_inner(data_dir: &Path, path: &str, limit: usize) -> Result<Vec<FileCommit>, GitError> {
    let repo = open(data_dir)?;
    if repo
        .head()
        .is_err_and(|e| e.code() == ErrorCode::UnbornBranch)
    {
        return Ok(Vec::new());
    }
    let relative = Path::new(path);
    let mut revwalk = repo.revwalk()?;
    revwalk.push_head()?;
    revwalk.set_sorting(Sort::TIME)?;
    let mut out = Vec::new();
    for oid in revwalk {
        if out.len() >= limit {
            break;
        }
        let commit = repo.find_commit(oid?)?;
        let mine = blob_id(&commit, relative);
        let parent = commit.parent(0).ok().and_then(|p| blob_id(&p, relative));
        if mine == parent {
            continue;
        }
        out.push(FileCommit {
            id: commit.id().to_string(),
            message: commit.message().unwrap_or_default().to_owned(),
            timestamp: commit.time().seconds(),
            author: commit.author().name().ok().unwrap_or_default().to_owned(),
        });
    }
    Ok(out)
}

/// The text of `path` as commit `commit_id` held it; `None` when the file
/// did not exist in that commit.
pub fn file_at_commit(
    data_dir: &Path,
    commit_id: &str,
    path: &str,
) -> Result<Option<String>, GitError> {
    let relative = safe_relative_path(path)?;
    let repo = open(data_dir)?;
    let oid = git2::Oid::from_str(commit_id)?;
    let commit = repo.find_commit(oid)?;
    let Some(entry) = commit.tree()?.get_path(&relative).ok() else {
        return Ok(None);
    };
    let blob = repo.find_blob(entry.id())?;
    Ok(Some(String::from_utf8_lossy(blob.content()).into_owned()))
}

/// Checks `commit_id`'s whole tree out over the working tree, without
/// moving HEAD: the restored content shows up as uncommitted changes the
/// user reviews and commits. Files the commit did not have are left alone.
pub fn checkout_commit(data_dir: &Path, commit_id: &str) -> Result<(), GitError> {
    let repo = open(data_dir)?;
    let oid = git2::Oid::from_str(commit_id)?;
    let commit = repo.find_commit(oid)?;
    let mut opts = CheckoutBuilder::new();
    opts.force();
    repo.checkout_tree(commit.as_object(), Some(&mut opts))?;
    Ok(())
}

/// Writes `path` back to the version commit `commit_id` held (removing it
/// when that commit had no such file), without committing: the change
/// shows up as an ordinary edit the user reviews and commits. Returns
/// whether the file exists afterwards.
pub fn restore_file(data_dir: &Path, commit_id: &str, path: &str) -> Result<bool, GitError> {
    // The same gate every other write-by-path uses: no absolute
    // path, no `..`, and nothing under `.git` — restoring
    // `.git/hooks/pre-commit` or `.git/config` from a crafted
    // commit path would plant a hook or rewrite the remote.
    let relative = safe_relative_path(path)?;
    let content = file_at_commit(data_dir, commit_id, path)?;
    let full = data_dir.join(&relative);
    // A symlink parent must not redirect the write (or the
    // delete) outside the working tree or into `.git`.
    let check_parent = |parent: &Path| -> Result<(), GitError> {
        let canonical_root = std::fs::canonicalize(data_dir)?;
        let canonical_parent = std::fs::canonicalize(parent)?;
        let inside = canonical_parent
            .strip_prefix(&canonical_root)
            .is_ok_and(|inside| {
                !inside
                    .components()
                    .any(|c| matches!(c, std::path::Component::Normal(part) if part == ".git"))
            });
        if inside {
            Ok(())
        } else {
            Err(GitError::Command(format!(
                "{path} points outside the workspace"
            )))
        }
    };
    match content {
        Some(text) => {
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
                check_parent(parent)?;
            }
            let tmp = full.with_extension(format!("tmp-{}", std::process::id()));
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &full)?;
            Ok(true)
        }
        None => {
            if full.exists() {
                if let Some(parent) = full.parent() {
                    check_parent(parent)?;
                }
                std::fs::remove_file(&full)?;
            }
            Ok(false)
        }
    }
}
