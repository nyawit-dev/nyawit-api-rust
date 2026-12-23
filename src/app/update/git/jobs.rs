//! Runs queued git jobs, one at a time. A job takes its snapshot when it
//! starts, not when it was queued, so a refresh waiting behind a pull
//! writes what the pull brought in.
//!
//! The collections a job writes to git are snapshotted from state when
//! the job starts — the folders on disk already hold them — and
//! serialized on the blocking pool.

use std::path::PathBuf;
use std::pin::Pin;

use iced::Task;
use nyawit_core::store::StoreError;

use super::worker::{self, Tree};
use crate::app::AppState;
use crate::domain::group::ImportedCollection;
use crate::message::{AppMsg, GitMsg, Message};
use crate::state::git::GitJob;

type Work = Pin<Box<dyn Future<Output = GitMsg> + Send>>;

pub(super) fn enqueue(state: &mut AppState, job: GitJob) -> Task<Message> {
    state.git.jobs.push(job);
    start_next(state)
}

/// Called with every job's result message, after it is handled. A window
/// close put off for the jobs goes ahead once none is left.
pub(super) fn finished(state: &mut AppState) -> Task<Message> {
    state.git.jobs.finished();
    let next = start_next(state);
    if state.git.jobs.is_busy() {
        return next;
    }
    state.git.close_when_idle.take().map_or(next, |window| {
        Task::done(Message::App(AppMsg::WindowCloseRequested(window)))
    })
}

fn start_next(state: &mut AppState) -> Task<Message> {
    while let Some(job) = state.git.jobs.start_next() {
        if let Some(work) = prepare(state, job) {
            return Task::perform(work, |msg| Message::Git(GitMsg::JobFinished(Box::new(msg))));
        }
        state.git.jobs.finished();
    }
    Task::none()
}

/// The work for `job`, or `None` when its repository was removed meanwhile.
fn prepare(state: &AppState, job: GitJob) -> Option<Work> {
    match job {
        GitJob::Refresh => {
            let generation = state.git.generation;
            if is_folder_repo(state, &state.git_active_repo) {
                let repos = folder_repos(state);
                let active = state.git_active_repo.clone();
                return Some(blocking(move || {
                    worker::refresh_folder(&repos, active, generation)
                }));
            }
            let repos = state.git_repos.clone();
            let active = state.git_active_repo.clone();
            with_tree(state, &state.git_active_repo, move |tree| {
                worker::refresh(&repos, active, generation, &tree)
            })
        }
        GitJob::FileDiff { repo, path: file } => {
            let path = repo_path(state, &repo)?;
            let generation = state.git.generation;
            Some(blocking(move || {
                worker::file_diff(repo, generation, &path, file)
            }))
        }
        GitJob::SaveDiff {
            repo,
            path: file,
            expected,
            content,
            overwrite,
        } => {
            let path = repo_path(state, &repo)?;
            let generation = state.git.generation;
            Some(blocking(move || {
                worker::save_diff(repo, generation, &path, file, expected, content, overwrite)
            }))
        }
        GitJob::Stage {
            repo,
            paths,
            staged,
        } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::stage(&path, &paths, staged)))
        }
        GitJob::Discard { repo, path: file } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::discard(&path, &file)))
        }
        GitJob::CommitFiles { repo, commit } => {
            let path = repo_path(state, &repo)?;
            let generation = state.git.generation;
            Some(blocking(move || {
                worker::commit_files(repo, generation, &path, commit)
            }))
        }
        GitJob::CommitStaged {
            repo,
            message,
            identity,
            push_after,
        } => {
            let committed = super::owned_collection_ids(state, &repo);
            let note = super::unsaved_note(super::unsaved_request_tabs(state, &committed));
            let path = repo_path(state, &repo)?;
            Some(blocking(move || {
                worker::commit_staged(&path, &identity, &message, note, push_after)
            }))
        }
        GitJob::Commit {
            repo,
            message,
            identity,
            push_after,
        } => {
            let committed = super::owned_collection_ids(state, &repo);
            let note = super::unsaved_note(super::unsaved_request_tabs(state, &committed));
            if is_folder_repo(state, &repo) {
                let path = repo_path(state, &repo)?;
                return Some(blocking(move || {
                    worker::commit_workspace(&path, &identity, &message, note, push_after)
                }));
            }
            with_tree(state, &repo, move |tree| {
                worker::commit(&tree, &identity, &message, note, push_after)
            })
        }
        GitJob::WorkspaceCommit {
            repo,
            path,
            message,
            identity,
            push_after,
        } => {
            let committed = super::owned_collection_ids(state, &repo);
            let note = super::unsaved_note(super::unsaved_request_tabs(state, &committed));
            Some(blocking(move || {
                worker::commit_workspace(&path, &identity, &message, note, push_after)
            }))
        }
        GitJob::ResolveConflict {
            repo,
            path: file,
            resolution,
        } => {
            let folder = is_folder_repo(state, &repo);
            let path = repo_path(state, &repo)?;
            Some(blocking(move || {
                worker::resolve_conflict(&path, &file, &resolution, folder)
            }))
        }
        GitJob::InitRepo { repo } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::init_repo(&path)))
        }
        GitJob::SetRemote { repo, url } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::set_remote(&path, &url)))
        }
        GitJob::CreateBranch { repo, name } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::create_branch(&path, &name)))
        }
        GitJob::Fetch { repo } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::fetch(&path)))
        }
        GitJob::Push { repo } => {
            let path = repo_path(state, &repo)?;
            Some(blocking(move || worker::push(&path)))
        }
        GitJob::Pull { repo } => {
            if is_folder_repo(state, &repo) {
                let path = repo_path(state, &repo)?;
                return Some(blocking(move || worker::pull_workspace(&path)));
            }
            let id = repo.clone();
            with_tree(state, &id, move |tree| worker::pull(repo, tree))
        }
        GitJob::Switch {
            repo,
            branch,
            discard,
        } => {
            if is_folder_repo(state, &repo) {
                let path = repo_path(state, &repo)?;
                let generation = state.git.generation;
                return Some(blocking(move || {
                    worker::switch_folder(repo, generation, &path, &branch, discard)
                }));
            }
            let (id, generation) = (repo.clone(), state.git.generation);
            with_tree(state, &id, move |tree| {
                worker::switch(repo, generation, tree, branch, discard)
            })
        }
        GitJob::Restore { repo, commit } => {
            if is_folder_repo(state, &repo) {
                let path = repo_path(state, &repo)?;
                return Some(blocking(move || worker::restore_folder(&path, &commit)));
            }
            let id = repo.clone();
            with_tree(state, &id, move |tree| worker::restore(repo, tree, &commit))
        }
        GitJob::Manage { repo, action } => {
            if is_folder_repo(state, &repo) {
                let path = repo_path(state, &repo)?;
                return Some(blocking(move || worker::manage_folder(&path, action)));
            }
            let id = repo.clone();
            with_tree(state, &id, move |tree| {
                worker::manage_tree(repo, tree, action)
            })
        }
        GitJob::AddFolder { path, init } => Some(blocking(move || worker::add_folder(path, init))),
        GitJob::Clone { url } => {
            let parent = state.data_dir.join("repos");
            let taken: Vec<PathBuf> = state.git_repos.iter().map(|r| r.path.clone()).collect();
            Some(blocking(move || worker::clone(url, &parent, &taken)))
        }
    }
}

fn blocking(work: impl FnOnce() -> GitMsg + Send + 'static) -> Work {
    Box::pin(async move {
        tokio::task::spawn_blocking(work)
            .await
            .unwrap_or_else(|e| GitMsg::Error(e.to_string()))
    })
}

/// `work` with the working tree `repo` should hold. A collection the
/// state no longer holds stops the write: a tree missing collections
/// would delete their files.
fn with_tree(
    state: &AppState,
    repo: &str,
    work: impl FnOnce(Tree) -> GitMsg + Send + 'static,
) -> Option<Work> {
    let path = repo_path(state, repo)?;
    let ids = super::owned_collection_ids(state, repo);
    let pre_request_script = state.global_pre_request_editor.text();
    let test_script = state.global_test_editor.text();
    let collections = read_collections(state, &ids);
    Some(Box::pin(async move {
        match collections {
            Ok(collections) => {
                let tree = Tree {
                    path,
                    collections,
                    pre_request_script,
                    test_script,
                };
                blocking(move || work(tree)).await
            }
            Err(e) => GitMsg::Error(e.to_string()),
        }
    }))
}

/// The collections `ids` names, from state. Every one must be found: a
/// collection missing here must not read as one to delete from git.
pub(super) fn read_collections(
    state: &AppState,
    ids: &[String],
) -> Result<Vec<ImportedCollection>, StoreError> {
    let mut out = Vec::with_capacity(ids.len());
    for collection in state.collections.iter().filter(|c| ids.contains(&c.id)) {
        let requests = state
            .requests
            .get(&collection.id)
            .cloned()
            .unwrap_or_default();
        out.push(ImportedCollection::from_parts(
            collection.clone(),
            &state.groups,
            &requests,
        ));
    }
    if out.len() == ids.len() {
        Ok(out)
    } else {
        Err(StoreError::new("a collection isn't saved yet; try again"))
    }
}

pub(super) fn collection_repo_id(collection_id: &str) -> String {
    format!("collection:{collection_id}")
}

pub(super) fn collection_of(repo: &str) -> Option<&str> {
    repo.strip_prefix("collection:")
}

pub(super) fn collection_dir_for(state: &AppState, name: &str, id: &str) -> PathBuf {
    state
        .folder_collections
        .get(id)
        .cloned()
        .unwrap_or_else(|| {
            state
                .workspace_dir
                .join("collections")
                .join(nyawit_formats::import::bruno::slug(name))
        })
}

pub(super) fn is_folder_repo(state: &AppState, repo: &str) -> bool {
    repo == crate::services::repos::WORKSPACE_ID
        || collection_of(repo).is_some_and(|id| state.collections.iter().any(|c| c.id == id))
}

pub(super) fn repo_path(state: &AppState, repo: &str) -> Option<PathBuf> {
    if repo == crate::services::repos::WORKSPACE_ID {
        return Some(state.workspace_dir.clone());
    }
    if let Some(id) = collection_of(repo) {
        return state
            .collections
            .iter()
            .find(|c| c.id == id)
            .map(|c| collection_dir_for(state, &c.name, &c.id));
    }
    state
        .git_repos
        .iter()
        .find(|r| r.id == repo)
        .map(|r| r.path.clone())
}

/// Every folder repository the panel lists: one per collection (its
/// folder under the workspace), the workspace root when it is active,
/// then the legacy registered JSON repositories.
fn folder_repos(state: &AppState) -> Vec<crate::services::repos::GitRepo> {
    let mut repos = Vec::new();
    if state.git_active_repo == crate::services::repos::WORKSPACE_ID
        || state.workspace_dir.join(".git").exists()
    {
        repos.push(crate::services::repos::GitRepo {
            id: crate::services::repos::WORKSPACE_ID.to_owned(),
            name: "Workspace".to_owned(),
            path: state.workspace_dir.clone(),
            remote_url: None,
            collection_ids: Vec::new(),
        });
    }
    for collection in &state.collections {
        repos.push(crate::services::repos::GitRepo {
            id: collection_repo_id(&collection.id),
            name: collection.name.clone(),
            path: collection_dir_for(state, &collection.name, &collection.id),
            remote_url: None,
            collection_ids: Vec::new(),
        });
    }
    repos.extend(
        state
            .git_repos
            .iter()
            .filter(|r| r.id != crate::services::repos::WORKSPACE_ID)
            .cloned(),
    );
    repos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_missing_from_state_stops_the_write() {
        let dir = crate::test_support::TempDir::new("git-jobs-unsaved");
        let state = crate::app::boot::load(dir.path().to_path_buf());
        let read = read_collections(&state, &["unsaved".to_owned()]);
        assert!(
            read.is_err(),
            "a short list would delete the collection's file"
        );
    }

    #[test]
    fn a_job_for_a_removed_repository_is_skipped() {
        let dir = crate::test_support::TempDir::new("git-jobs");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let gone = GitJob::Fetch {
            repo: "removed".into(),
        };
        let _ = enqueue(&mut state, gone);
        assert!(!state.git.jobs.is_busy(), "nothing left to run");
        let _ = enqueue(
            &mut state,
            GitJob::Fetch {
                repo: crate::services::repos::LOCAL_ID.into(),
            },
        );
        assert!(state.git.jobs.is_busy());
    }
}
