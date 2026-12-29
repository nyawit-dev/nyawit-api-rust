//! The Git panel's working state: the question it is waiting on, what the
//! last refresh had to leave out, and the queue of background jobs.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::services::repos;
use crate::services::vcs::{
    ConflictedFile, FileChange, GitIdentity, RemoteInfo, Resolution, StashInfo, TagInfo,
};

#[derive(Debug, Default)]
pub struct GitPanel {
    pub prompt: Option<GitPrompt>,
    /// What the last refresh had to leave out of the working tree.
    pub warnings: Vec<String>,
    /// Tabs with unsaved edits to a request that git changed underneath
    /// them, until the user reloads or keeps their edits.
    pub changed_upstream: Vec<String>,
    /// Collections kept out of every repository, Local included.
    pub local_only: Vec<String>,
    /// Who plain `git commit` would commit as in the active repository,
    /// read on every refresh so git config edits show up.
    pub repo_identity: Option<GitIdentity>,
    /// The global git identity, for the Settings placeholder.
    pub default_identity: Option<GitIdentity>,
    /// Bumped whenever another repository becomes active, so a result read
    /// for the one before is recognised and dropped.
    pub generation: u64,
    /// The history commit opened to show its files; `files` is `None`
    /// while they load.
    pub expanded_commit: Option<ExpandedCommit>,
    /// The branch popup above the status bar's branch widget is open.
    pub branch_popup_open: bool,
    /// The Git tool window (Log / Repositories) along the bottom is open,
    /// as `IntelliJ`'s Git window sits under the editor, apart from the
    /// Commit window in the sidebar.
    pub log_open: bool,
    /// The bottom Git tool window's height in px, once dragged;
    /// `None` is [`GIT_LOG_DEFAULT_HEIGHT`]. Persisted in the session.
    pub log_height: Option<f32>,
    /// Which tab the bottom Git tool window shows.
    pub bottom_tab: GitBottomTab,
    /// The conflicted file whose resolution dialog is open, by path.
    pub conflict_dialog: Option<String>,
    /// Change groups the user folded shut, by group name.
    pub collapsed_groups: HashSet<String>,
    /// Files both sides changed, as the last refresh read them: each
    /// waits for the user to pick a side.
    pub conflicts: Vec<ConflictedFile>,
    /// The active repository's stashes, tags and remotes, as the last
    /// refresh read them, for the Manage tab.
    pub stashes: Vec<StashInfo>,
    pub tags: Vec<TagInfo>,
    pub remotes: Vec<RemoteInfo>,
    /// Manage tab form fields.
    pub manage_stash_message: String,
    pub manage_stash_untracked: bool,
    pub manage_tag_name: String,
    pub manage_tag_message: String,
    pub manage_remote_name: String,
    pub manage_remote_url: String,
    /// The remote being renamed: the name field holds its new name.
    pub manage_rename_from: Option<String>,
    /// The collection whose "Connect to Git" is waiting for the user
    /// to confirm creating its `.git` folder; nothing is written
    /// until they do.
    pub connect_confirm: Option<String>,
    pub jobs: JobQueue,
    /// The window asked to close while jobs ran; it closes once they are
    /// done and their results are applied.
    pub close_when_idle: Option<iced::window::Id>,
    /// When the active repository was last refreshed, so switching away
    /// from Git and right back stays instant instead of re-reading disk.
    pub last_refresh: Option<std::time::Instant>,
}

/// The bottom Git tool window's height before it is ever dragged.
pub const GIT_LOG_DEFAULT_HEIGHT: f32 = 264.0;
/// Shortest the window drags to: header plus a few log rows.
pub const GIT_LOG_MIN_HEIGHT: f32 = 140.0;
/// Tallest it drags to, so the editor above always keeps room.
pub const GIT_LOG_MAX_HEIGHT: f32 = 640.0;

/// A dragged or restored Git window height, kept usable: finite and
/// inside the drag bounds, the default otherwise.
pub fn clamp_git_log_height(px: f32) -> f32 {
    if px.is_finite() {
        px.clamp(GIT_LOG_MIN_HEIGHT, GIT_LOG_MAX_HEIGHT)
    } else {
        GIT_LOG_DEFAULT_HEIGHT
    }
}

/// A tab of the bottom Git tool window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GitBottomTab {
    /// The branch graph and the selected commit's files.
    #[default]
    Log,
    /// Every repository, clone/open-folder, and the remote setup.
    Repositories,
    /// Stashes, tags and every remote of the active repository.
    Manage,
}

impl GitPanel {
    pub fn load(data_dir: &Path) -> Self {
        Self {
            local_only: repos::load_local_only(data_dir),
            ..Self::default()
        }
    }
}

/// One file's diff in the editor tab, Android Studio style: the
/// committed version read-only on the left, the working copy as a
/// real editor on the right. Edits live only in that editor until an
/// explicit save (Ctrl+S or the tab's Save button) writes the file;
/// `loaded_after` is the working copy as it was read, so a save can
/// tell whether the file changed on disk underneath the edit.
pub struct GitFileDiff {
    pub path: String,
    /// The unified patch, for the changed-fields summary and as the
    /// fallback view when a side is not text.
    pub text: String,
    /// HEAD's version, read-only; `None` while loading, for a file
    /// Git has never seen, or when it is not text.
    pub before: Option<crate::ui::widgets::nyawit_editor::NyawitEditor>,
    /// The working copy, editable when `editable`; `None` while
    /// loading, when deleted, or when it is not text.
    pub after: Option<crate::ui::widgets::nyawit_editor::NyawitEditor>,
    /// HEAD's version as read, to tell a reload that only moved the
    /// left side (a commit landed) from one that must rebuild both.
    pub loaded_before: Option<String>,
    /// The working copy as read — the save's expected disk content.
    pub loaded_after: Option<String>,
    /// The right side may be edited and saved.
    pub editable: bool,
    /// Why the right side is read-only, when it is.
    pub note: Option<String>,
    /// The last save's refusal, shown in the tab until the next edit
    /// or save: invalid YAML, a write error, …
    pub error: Option<String>,
    /// A save found the file changed on disk; the tab offers reload,
    /// overwrite, or cancel until the user picks.
    pub disk_changed: bool,
    /// A save job is running; further saves wait for its answer.
    pub saving: bool,
    /// Close the diff tab once the running save lands (the close
    /// prompt's Save).
    pub close_after_save: bool,
}

impl GitFileDiff {
    /// The placeholder while the sides load.
    pub fn loading(path: String) -> Self {
        Self {
            path,
            text: "Loading diff…".to_owned(),
            before: None,
            after: None,
            loaded_before: None,
            loaded_after: None,
            editable: false,
            note: None,
            error: None,
            disk_changed: false,
            saving: false,
            close_after_save: false,
        }
    }

    /// Whether the right side holds edits not yet saved to the file.
    pub fn is_dirty(&self) -> bool {
        match (&self.after, &self.loaded_after) {
            (Some(editor), Some(loaded)) => editor.content() != *loaded,
            _ => false,
        }
    }
}

/// The editor syntax for a diffed file, by extension.
pub fn diff_syntax(path: &str) -> &'static str {
    let lower = path.to_lowercase();
    if lower.ends_with(".yml") || lower.ends_with(".yaml") {
        "yaml"
    } else if lower.ends_with(".json") {
        "json"
    } else if lower.ends_with(".md") {
        "md"
    } else if lower.ends_with(".toml") {
        "toml"
    } else {
        "txt"
    }
}

/// A history commit opened to show the files it changed.
#[derive(Debug, Clone)]
pub struct ExpandedCommit {
    pub id: String,
    /// `None` while the files load.
    pub files: Option<Vec<FileChange>>,
}

/// How many of `changes` are staged. A commit with anything staged
/// commits only the staged files; with nothing staged it commits
/// everything, as it always has.
pub fn staged_count(changes: &[FileChange]) -> usize {
    changes.iter().filter(|c| c.staged).count()
}

/// The commit button's label: it names the staged count when the commit
/// will take only the staged files.
pub fn commit_label(staged: usize) -> String {
    match staged {
        0 => "Commit".to_owned(),
        1 => "Commit (1 staged)".to_owned(),
        n => format!("Commit ({n} staged)"),
    }
}

/// Who a commit is made as, and who the panel says it will be made as: the
/// name and email in Settings → Git when both are set, an override for
/// every repository; otherwise `from_git`, what plain `git commit` would use
/// in the repository.
pub fn commit_identity(
    name: &str,
    email: &str,
    from_git: Option<&GitIdentity>,
) -> Option<GitIdentity> {
    let (name, email) = (name.trim(), email.trim());
    if name.is_empty() || email.is_empty() {
        return from_git.cloned();
    }
    Some(GitIdentity {
        name: name.to_owned(),
        email: email.to_owned(),
    })
}

/// A question the panel asks before doing anything it can't undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitPrompt {
    /// "Open folder" picked a folder that is not a repository.
    Init {
        path: PathBuf,
        entries: usize,
        /// The repository the folder sits inside, which could be opened
        /// instead.
        enclosing: Option<PathBuf>,
    },
    /// A branch switch in `repo` was refused: these uncommitted files would
    /// be lost.
    Switch {
        repo: String,
        generation: u64,
        branch: String,
        changes: Vec<String>,
    },
    /// Removing a repository: what becomes of its collections.
    RemoveRepo {
        id: String,
        name: String,
        collections: usize,
    },
    /// Discarding one file's uncommitted changes in `repo`.
    Discard {
        repo: String,
        generation: u64,
        path: String,
    },
    /// Before pushing: how far ahead and behind the remote this branch
    /// is, as the panel last read it.
    Push {
        repo: String,
        generation: u64,
        branch: String,
        ahead: usize,
        behind: usize,
    },
    /// Before pulling: the same counts, and the uncommitted files a pull
    /// could collide with.
    Pull {
        repo: String,
        generation: u64,
        branch: String,
        ahead: usize,
        behind: usize,
        uncommitted: Vec<String>,
    },
}

/// Git work for the blocking pool, run one job at a time in order: two at
/// once would race on the same files and on git's `index.lock`.
#[derive(Debug, Default)]
pub struct JobQueue {
    running: bool,
    waiting: VecDeque<GitJob>,
}

impl JobQueue {
    pub fn is_busy(&self) -> bool {
        self.running || !self.waiting.is_empty()
    }

    /// Queues `job`. A refresh already waiting covers another one: it reads
    /// the state of when it starts, not of when it was asked for.
    pub fn push(&mut self, job: GitJob) {
        if job == GitJob::Refresh && self.waiting.contains(&job) {
            return;
        }
        self.waiting.push_back(job);
    }

    /// The next job, marked running; `None` while one still runs.
    pub fn start_next(&mut self) -> Option<GitJob> {
        if self.running {
            return None;
        }
        let job = self.waiting.pop_front()?;
        self.running = true;
        Some(job)
    }

    pub fn finished(&mut self) {
        self.running = false;
    }
}

/// One unit of background git work. Jobs name their repository when queued,
/// so switching repositories meanwhile can't redirect them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitJob {
    /// Write the active repository's working tree, then read every
    /// repository's state for the panel.
    Refresh,
    /// One file's diff, shown under its row.
    FileDiff {
        repo: String,
        path: String,
    },
    /// Save an edit made on the diff's right side. `expected` is the
    /// working copy as the diff loaded it; unless `overwrite`, a file
    /// that no longer matches it is refused, never silently replaced.
    SaveDiff {
        repo: String,
        path: String,
        expected: Option<String>,
        content: String,
        overwrite: bool,
    },
    /// Stage (`staged`) or unstage these paths.
    Stage {
        repo: String,
        paths: Vec<String>,
        staged: bool,
    },
    /// Throw away one file's uncommitted changes.
    Discard {
        repo: String,
        path: String,
    },
    /// The files one history commit changed.
    CommitFiles {
        repo: String,
        commit: String,
    },
    Commit {
        repo: String,
        message: String,
        identity: GitIdentity,
        /// Push right after a successful commit (Commit and Push).
        push_after: bool,
    },
    /// Commit only what is staged; the working tree is not written first,
    /// so the index alone decides what lands.
    CommitStaged {
        repo: String,
        message: String,
        identity: GitIdentity,
        push_after: bool,
    },
    /// Commit the folder at `path` as-is (its YAML files); no working tree
    /// is written first.
    WorkspaceCommit {
        repo: String,
        path: PathBuf,
        message: String,
        identity: GitIdentity,
        push_after: bool,
    },
    /// Settle one conflicted file: keep ours, theirs, or both. A folder
    /// repository reloads from its files afterwards.
    ResolveConflict {
        repo: String,
        path: String,
        resolution: Resolution,
    },
    /// Make `repo`'s folder a git repository.
    InitRepo {
        repo: String,
    },
    SetRemote {
        repo: String,
        url: String,
    },
    CreateBranch {
        repo: String,
        name: String,
    },
    Fetch {
        repo: String,
    },
    Push {
        repo: String,
    },
    Pull {
        repo: String,
    },
    Switch {
        repo: String,
        branch: String,
        discard: bool,
    },
    Restore {
        repo: String,
        commit: String,
    },
    /// One Manage-tab action (stash, tag or remote) on `repo`.
    Manage {
        repo: String,
        action: ManageAction,
    },
    /// Add the folder at `path`, making it a repository first if `init`.
    AddFolder {
        path: PathBuf,
        init: bool,
    },
    Clone {
        url: String,
    },
}

/// One stash, tag or remote operation from the Manage tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManageAction {
    StashPush {
        message: String,
        include_untracked: bool,
        identity: GitIdentity,
    },
    StashApply(usize),
    StashPop(usize),
    StashDrop(usize),
    CreateTag {
        name: String,
        message: Option<String>,
        identity: GitIdentity,
    },
    DeleteTag(String),
    AddRemote {
        name: String,
        url: String,
    },
    SetRemoteUrl {
        name: String,
        url: String,
    },
    RenameRemote {
        old: String,
        new: String,
    },
    RemoveRemote(String),
    FetchRemote(String),
    PushRemote(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_log_height_stays_inside_the_drag_bounds() {
        assert_eq!(clamp_git_log_height(420.0), 420.0);
        assert_eq!(clamp_git_log_height(10.0), GIT_LOG_MIN_HEIGHT);
        assert_eq!(clamp_git_log_height(5000.0), GIT_LOG_MAX_HEIGHT);
        assert_eq!(clamp_git_log_height(f32::NAN), GIT_LOG_DEFAULT_HEIGHT);
        assert_eq!(clamp_git_log_height(f32::INFINITY), GIT_LOG_DEFAULT_HEIGHT);
    }

    fn identity(name: &str, email: &str) -> GitIdentity {
        GitIdentity {
            name: name.into(),
            email: email.into(),
        }
    }

    #[test]
    fn a_complete_override_wins_in_every_repository() {
        let work = identity("Ada", "ada@work.invalid");
        assert_eq!(
            commit_identity(" Ada L ", "ada@example.invalid", Some(&work)),
            Some(identity("Ada L", "ada@example.invalid"))
        );
        assert_eq!(
            commit_identity("Ada L", "ada@example.invalid", None),
            Some(identity("Ada L", "ada@example.invalid"))
        );
    }

    #[test]
    fn without_a_complete_override_git_decides() {
        let work = identity("Ada", "ada@work.invalid");
        assert_eq!(commit_identity("", "", Some(&work)), Some(work.clone()));
        assert_eq!(
            commit_identity("Ada L", "  ", Some(&work)),
            Some(work),
            "half an override is none"
        );
        assert_eq!(commit_identity("", "", None), None);
    }

    fn change(path: &str, staged: bool) -> FileChange {
        FileChange {
            path: path.into(),
            state: "modified".into(),
            staged,
            unstaged: !staged,
            conflicted: false,
        }
    }

    #[test]
    fn the_commit_label_names_the_staged_count() {
        assert_eq!(staged_count(&[]), 0);
        assert_eq!(commit_label(0), "Commit");
        let changes = vec![change("a.yml", true), change("b.yml", false)];
        assert_eq!(staged_count(&changes), 1);
        assert_eq!(commit_label(staged_count(&changes)), "Commit (1 staged)");
        assert_eq!(commit_label(3), "Commit (3 staged)");
    }

    fn fetch(repo: &str) -> GitJob {
        GitJob::Fetch { repo: repo.into() }
    }

    #[test]
    fn jobs_run_one_at_a_time_in_order() {
        let mut queue = JobQueue::default();
        assert!(!queue.is_busy());
        queue.push(fetch("a"));
        queue.push(fetch("b"));
        assert_eq!(queue.start_next(), Some(fetch("a")));
        assert_eq!(queue.start_next(), None, "a is still running");
        assert!(queue.is_busy());
        queue.finished();
        assert_eq!(queue.start_next(), Some(fetch("b")));
        queue.finished();
        assert_eq!(queue.start_next(), None);
        assert!(!queue.is_busy());
    }

    #[test]
    fn a_waiting_refresh_absorbs_another() {
        let mut queue = JobQueue::default();
        queue.push(GitJob::Refresh);
        assert_eq!(queue.start_next(), Some(GitJob::Refresh));
        queue.push(GitJob::Refresh);
        queue.push(fetch("a"));
        queue.push(GitJob::Refresh);
        queue.finished();
        assert_eq!(
            queue.start_next(),
            Some(GitJob::Refresh),
            "one waits behind the running one"
        );
        queue.finished();
        assert_eq!(queue.start_next(), Some(fetch("a")));
        queue.finished();
        assert_eq!(queue.start_next(), None);
    }
}
