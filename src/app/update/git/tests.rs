//! The panel's handling of git work, driven through the handler with the
//! blocking halves run inline against throwaway repositories.

use std::path::Path;

use super::worker::{self, Tree};
use super::*;
use crate::message::{RepoAddPayload, RepoHealth, SidebarMsg, SyncPayload};
use crate::services::vcs::{FileProblem, LoadedCollections, UnreadableFile};
use crate::test_support::{COLLECTION_ID, TempDir, sample_collection, second_collection};

fn app(label: &str) -> (AppState, TempDir) {
    let dir = TempDir::new(label);
    (crate::app::boot::load(dir.path().join("data")), dir)
}

/// Runs whatever job the handler started, inline, and applies its result.
fn settle(state: &mut AppState, msg: GitMsg) {
    let _ = handle(state, msg);
}

/// What the user does elsewhere in the app.
fn send(state: &mut AppState, msg: Message) {
    let _ = crate::app::update::update(state, msg);
}

fn repo_at(path: &Path, id: &str) -> GitRepo {
    GitRepo {
        id: id.into(),
        name: id.into(),
        path: path.to_path_buf(),
        remote_url: None,
        collection_ids: Vec::new(),
    }
}

fn tree(path: &Path, collections: Vec<ImportedCollection>) -> Tree {
    Tree {
        path: path.to_path_buf(),
        collections,
        pre_request_script: String::new(),
        test_script: String::new(),
    }
}

fn with_collections(state: &mut AppState, collections: Vec<ImportedCollection>) {
    // Collections already in the workspace, with the ids the git
    // repository files carry: seeding them must not re-materialize
    // them as new folders under fresh path ids.
    for c in collections {
        let id = c.collection.id.clone();
        state.collections.retain(|existing| existing.id != id);
        state.collections.push(c.collection.clone());
        let old_groups = crate::app::tree::groups_under(state, &id);
        state.groups.retain(|g| !old_groups.contains(&g.id));
        state.groups.extend(
            c.all_groups()
                .into_iter()
                .map(crate::domain::group::Group::from),
        );
        let requests: Vec<_> = c.all_requests().into_iter().cloned().collect();
        state.requests.insert(id.clone(), requests.clone());
        // And its folder on disk, listed in workspace.yml, as boot
        // would have read it: a reload then sees the same collection.
        let root = state.workspace_dir.join("collections").join(&id);
        crate::services::storage::collection_folder::create(&root, &c.collection.name).unwrap();
        let groups: Vec<_> = c
            .all_groups()
            .into_iter()
            .map(crate::domain::group::Group::from)
            .collect();
        crate::services::storage::collection_folder::write(
            &root,
            &c.collection,
            &groups,
            &requests,
            Some(&[]),
            nyawit_formats::import::ExportOptions {
                include_secrets: true,
            },
        )
        .unwrap();
        state.folder_collections.insert(id, root.clone());
        let mut manifest =
            crate::services::storage::bruno_workspace::read_manifest(&state.workspace_dir).unwrap();
        manifest.collections.retain(|entry| entry.path != root);
        manifest
            .collections
            .push(crate::services::storage::WorkspaceCollectionRef {
                name: c.collection.name.clone(),
                path: root,
                remote: None,
            });
        crate::services::storage::bruno_workspace::write_manifest(&state.workspace_dir, &manifest)
            .unwrap();
    }
}

fn names(state: &AppState) -> Vec<String> {
    let mut out: Vec<String> = state.collections.iter().map(|c| c.name.clone()).collect();
    out.sort();
    out
}

/// The result of a pull on `repo` that started now and brought in `loaded`.
fn synced(state: &AppState, repo: &str, loaded: LoadedCollections) -> GitMsg {
    GitMsg::Synced(Box::new(SyncPayload {
        repo_id: repo.into(),
        base: saved_collections(state, repo),
        loaded,
        label: "Pull: done".into(),
        global_script: None,
    }))
}

// â”€â”€ Opening folders (bugs 1 and 2) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn opening_a_plain_folder_asks_before_initialising_it() {
    let (mut state, dir) = app("git-open-plain");
    let folder = dir.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("package.json"), "{}").unwrap();
    let folder_state = vcs::probe(&folder);

    settle(
        &mut state,
        GitMsg::FolderProbed {
            path: folder.clone(),
            folder: folder_state,
        },
    );
    assert!(matches!(
        state.git.prompt,
        Some(GitPrompt::Init { entries: 1, .. })
    ));
    assert!(!state.git.jobs.is_busy(), "nothing runs before the answer");
    assert!(!folder.join(".git").exists());

    settle(&mut state, GitMsg::DismissPrompt);
    assert!(state.git.prompt.is_none());
    assert!(!folder.join(".git").exists(), "cancelling creates nothing");

    settle(
        &mut state,
        GitMsg::FolderProbed {
            path: folder.clone(),
            folder: vcs::probe(&folder),
        },
    );
    settle(&mut state, GitMsg::ConfirmInit);
    assert!(
        state.git.jobs.is_busy(),
        "initialising is queued once confirmed"
    );
    let GitMsg::RepoAdded(added) = worker::add_folder(folder.clone(), true) else {
        panic!("the folder is added");
    };
    assert!(folder.join(".git").is_dir());
    assert_eq!(
        std::fs::read_to_string(folder.join("package.json")).unwrap(),
        "{}"
    );
    assert!(added.loaded.collections.is_empty());
}

#[test]
fn a_refresh_of_an_opened_project_keeps_its_own_json_files() {
    let dir = TempDir::new("git-open-project");
    let project = dir.path().join("web");
    vcs::init(&project).unwrap();
    std::fs::write(project.join("package.json"), r#"{"name": "web"}"#).unwrap();
    std::fs::write(project.join("tsconfig.json"), "{ // jsonc\n}").unwrap();
    let repos = [repo_at(&project, "web")];

    for _ in 0..2 {
        worker::refresh(
            &repos,
            "web".into(),
            0,
            &tree(&project, vec![second_collection()]),
        );
    }
    assert_eq!(
        std::fs::read_to_string(project.join("package.json")).unwrap(),
        r#"{"name": "web"}"#,
        "the project's own JSON is left as it was"
    );
    assert!(project.join("tsconfig.json").exists());
    assert!(
        project.join("col-auth.yml").exists(),
        "the collection lands in the current .yml spelling"
    );
    assert!(!project.join("col-auth.json").exists());
}

#[test]
fn a_missing_repository_is_reported_and_never_recreated() {
    let dir = TempDir::new("git-missing");
    let gone = dir.path().join("unmounted");
    let repos = [repo_at(&gone, "team")];

    let GitMsg::Loaded(view) = worker::refresh(
        &repos,
        "team".into(),
        0,
        &tree(&gone, vec![second_collection()]),
    ) else {
        panic!("a refresh always answers with a view");
    };
    assert_eq!(view.summaries[0].health, RepoHealth::Missing);
    assert!(
        view.warnings[0].contains("does not exist"),
        "{:?}",
        view.warnings
    );
    assert!(!gone.exists(), "nothing was recreated");
}

#[test]
fn the_local_repository_is_created_on_first_refresh() {
    let (state, _dir) = app("git-local");
    let local = state.git_repos[0].clone();
    worker::refresh(
        &state.git_repos,
        local.id.clone(),
        0,
        &tree(&local.path, Vec::new()),
    );
    assert!(local.path.join(".git").is_dir());
}

#[test]
fn the_same_folder_or_remote_is_not_added_twice() {
    let (mut state, dir) = app("git-dup");
    let path = dir.path().join("api");
    let payload = |remote: Option<&str>| {
        GitMsg::RepoAdded(Box::new(RepoAddPayload {
            name: "api".into(),
            path: path.clone(),
            remote_url: remote.map(str::to_owned),
            loaded: LoadedCollections::default(),
            global_script: None,
        }))
    };
    settle(
        &mut state,
        payload(Some("https://example.invalid/team/api.git")),
    );
    assert_eq!(state.git_repos.len(), 2);
    settle(&mut state, payload(None));
    assert_eq!(state.git_repos.len(), 2, "same folder");
    assert!(
        state
            .status_message
            .as_deref()
            .unwrap()
            .contains("already added")
    );

    state.git_clone_url = "https://example.invalid/team/api/".into();
    settle(&mut state, GitMsg::CloneRepo);
    assert!(
        state
            .status_message
            .as_deref()
            .unwrap()
            .contains("already syncs")
    );
    assert!(
        !state.git_clone_url.is_empty(),
        "same remote: nothing is cloned"
    );
}

#[test]
fn an_added_repository_that_isnt_saved_says_so() {
    let (mut state, dir) = app("git-registry-unwritable");
    std::fs::create_dir(state.data_dir.join("git_repos.yml")).unwrap();
    settle(
        &mut state,
        GitMsg::RepoAdded(Box::new(RepoAddPayload {
            name: "api".into(),
            path: dir.path().join("api"),
            remote_url: None,
            loaded: LoadedCollections::default(),
            global_script: None,
        })),
    );
    let status = state.status_message.clone().unwrap();
    assert!(
        status.starts_with("Added api") && status.contains("lost on restart"),
        "{status}"
    );
}

// â”€â”€ Syncing (bug 5 and secrets) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn an_unreadable_file_keeps_its_collection_while_a_deleted_one_goes() {
    let (mut state, _dir) = app("git-unreadable");
    with_collections(&mut state, vec![sample_collection(), second_collection()]);
    let loaded = LoadedCollections {
        collections: Vec::new(),
        unreadable: vec![UnreadableFile {
            file: format!("{COLLECTION_ID}.json"),
            problem: FileProblem::Malformed("EOF while parsing".into()),
        }],
    };

    let pull = synced(&state, repos::LOCAL_ID, loaded);
    settle(&mut state, pull);

    assert_eq!(
        names(&state),
        ["Storefront API"],
        "col-auth's file is gone, so it goes too"
    );
    assert!(state.requests.contains_key(COLLECTION_ID));
    let status = state.status_message.clone().unwrap();
    assert!(
        status.contains("col-storefront.json") && status.contains("left as it was"),
        "{status}"
    );
}

#[test]
fn a_collection_git_cant_hold_survives_a_pull() {
    let (mut state, _dir) = app("git-untracked-id");
    let mut odd = second_collection();
    odd.collection.id = "team.auth".into();
    for r in &mut odd.requests {
        r.collection_id = "team.auth".into();
    }
    with_collections(&mut state, vec![odd]);

    let pull = synced(&state, repos::LOCAL_ID, LoadedCollections::default());
    settle(&mut state, pull);

    assert_eq!(names(&state), ["Auth service"]);
}

#[test]
fn pulled_files_without_secrets_keep_the_local_ones() {
    let (mut state, _dir) = app("git-secrets-pull");
    with_collections(&mut state, vec![sample_collection()]);
    let repo = TempDir::new("git-secrets-repo");
    vcs::init(repo.path()).unwrap();
    vcs::write_working_tree(repo.path(), &[sample_collection()], "", "").unwrap();
    let loaded = vcs::load_collections_from(repo.path()).unwrap();

    let pull = synced(&state, repos::LOCAL_ID, loaded);
    settle(&mut state, pull);

    let full = state.requests[COLLECTION_ID]
        .iter()
        .find(|r| r.id == "req-full")
        .unwrap();
    assert_eq!(full.bearer_token, "bearer-token-123");
    assert_eq!(full.jwt_secret, "jwt-signing-secret");
    assert_eq!(full.cookie_string, "session=abc; theme=dark");
    let cookies: Vec<&str> = full.cookies.iter().map(|c| c.value.as_str()).collect();
    assert_eq!(
        cookies,
        ["abc", "dark"],
        "cookie rows came back blank from git"
    );
}

#[test]
fn a_legacy_repository_with_secrets_fills_an_empty_workspace() {
    let (mut state, dir) = app("git-secrets-legacy");
    let repo = dir.path().join("legacy");
    vcs::init(&repo).unwrap();
    std::fs::write(
        repo.join(format!("{COLLECTION_ID}.json")),
        crate::test_support::read_golden("legacy/git_collection_with_secrets.json"),
    )
    .unwrap();
    let GitMsg::RepoAdded(added) = worker::add_folder(repo, false) else {
        panic!("the repository is added");
    };

    settle(&mut state, GitMsg::RepoAdded(added));

    // Materialized as a Bruno folder: ids are path-derived now, so
    // find the request by its content, not the legacy file's id.
    let full = state
        .requests
        .values()
        .flatten()
        .find(|r| r.jwt_secret == "jwt-signing-secret")
        .expect("the legacy request with its secrets");
    assert_eq!(full.jwt_subject, "user-42");
}

// â”€â”€ Branch switches (bug 4) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn a_saved_but_uncommitted_edit_blocks_a_switch_until_discarded() {
    let dir = TempDir::new("git-switch");
    let path = dir.path();
    vcs::init(path).unwrap();
    let identity = vcs::GitIdentity {
        name: "T".into(),
        email: "t@example.invalid".into(),
    };
    vcs::write_working_tree(path, &[second_collection()], "", "").unwrap();
    vcs::commit(path, &identity, "first").unwrap();
    vcs::create_branch(path, "feature").unwrap();
    let mut edited = second_collection();
    edited.collection.name = "Saved, never written to git".into();

    let (mut state, _app_dir) = app("git-switch-prompt");
    let blocked = worker::switch(
        repos::LOCAL_ID.into(),
        state.git.generation,
        tree(path, vec![edited]),
        "feature".into(),
        false,
    );
    let GitMsg::SwitchBlocked {
        branch, changes, ..
    } = &blocked
    else {
        panic!("the switch must be refused, got {blocked:?}");
    };
    assert_eq!(
        (branch.as_str(), changes.as_slice()),
        ("feature", ["col-auth.yml".to_owned()].as_slice())
    );

    state.git_active_repo = repos::LOCAL_ID.to_owned();
    settle(&mut state, blocked);
    assert!(matches!(state.git.prompt, Some(GitPrompt::Switch { .. })));
    settle(&mut state, GitMsg::DiscardAndSwitch("feature".into()));
    assert!(state.git.prompt.is_none());
    assert!(state.git.jobs.is_busy(), "the discarding switch is queued");
}

#[test]
fn a_blocked_switch_in_another_repository_neither_asks_nor_discards() {
    let (mut state, dir) = app("git-switch-stale");
    state.git_repos.push(repo_at(&dir.path().join("b"), "b"));
    let generation = state.git.generation;
    settle(&mut state, GitMsg::SelectRepo("b".into()));

    settle(
        &mut state,
        GitMsg::SwitchBlocked {
            repo: repos::LOCAL_ID.into(),
            generation,
            branch: "main".into(),
            changes: vec!["col-auth.json".into()],
        },
    );
    assert!(state.git.prompt.is_none(), "b never asked");

    state.git.prompt = Some(GitPrompt::Switch {
        repo: repos::LOCAL_ID.into(),
        generation,
        branch: "main".into(),
        changes: Vec::new(),
    });
    settle(&mut state, GitMsg::DiscardAndSwitch("main".into()));
    state.git.jobs.finished();
    assert_eq!(state.git.jobs.start_next(), None, "nothing discarded in b");
}

// â”€â”€ Stale results (bug 7) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn results_for_another_repository_or_an_earlier_switch_are_dropped() {
    let (mut state, dir) = app("git-stale");
    state.git_repos.push(repo_at(&dir.path().join("b"), "b"));
    let view = |repo: &str, generation| {
        GitMsg::Loaded(Box::new(GitView {
            repo: repo.into(),
            generation,
            summaries: Vec::new(),
            status: None,
            branches: Vec::new(),
            log: Vec::new(),
            removed_names: std::collections::HashMap::new(),
            warnings: vec![format!("from {repo}")],
            identity: None,
            conflicts: Vec::new(),
            stashes: Vec::new(),
            tags: Vec::new(),
            remotes: Vec::new(),
        }))
    };
    let before = state.git.generation;
    settle(&mut state, GitMsg::SelectRepo("b".into()));
    let now = state.git.generation;

    settle(&mut state, view(repos::LOCAL_ID, now));
    settle(&mut state, view("b", before));
    settle(
        &mut state,
        GitMsg::DiffLoaded {
            repo: "b".into(),
            generation: before,
            path: "x.yml".into(),
            sides: Box::new(vcs::DiffSides {
                diff: "old".into(),
                before: None,
                after: None,
                editable: false,
                note: None,
            }),
        },
    );
    assert!(state.git.warnings.is_empty() && state.git_diff.is_none());

    settle(&mut state, view("b", now));
    assert_eq!(state.git.warnings, ["from b"]);
}

// â”€â”€ Open tabs after a pull (bug 6) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Local holds `second_collection()`, open in the active tab; the pull brings
/// in the same request renamed.
fn pulled_rename(state: &mut AppState) -> (String, GitMsg) {
    with_collections(state, vec![second_collection()]);
    let request = state.requests["col-auth"][0].clone();
    state.tabs.open_request(&request);
    let tab = state.tabs.active_tab().id.clone();
    let mut pulled = second_collection();
    pulled.requests[0].name = "Renamed upstream".into();
    let loaded = LoadedCollections {
        collections: vec![pulled],
        unreadable: Vec::new(),
    };
    (tab, synced(state, repos::LOCAL_ID, loaded))
}

#[test]
fn a_clean_tab_shows_the_pulled_version_and_stays_the_same_tab() {
    let (mut state, _dir) = app("git-tab-clean");
    let (tab, pull) = pulled_rename(&mut state);
    state.tabs.active_tab_mut().active_request_tab = crate::message::RequestTab::Scripts;

    settle(&mut state, pull);

    let shown = state.tabs.active_tab();
    assert_eq!(shown.id, tab, "in-flight responses still find it");
    assert_eq!(shown.title, "Renamed upstream");
    assert_eq!(
        shown.active_request_tab,
        crate::message::RequestTab::Scripts
    );
    assert!(!shown.modified && state.git.changed_upstream.is_empty());
}

#[test]
fn a_pull_never_loses_the_pulled_version_or_the_unsaved_edits() {
    let (mut state, _dir) = app("git-tab-dirty");
    let (tab, pull) = pulled_rename(&mut state);
    state
        .tabs
        .active_tab_mut()
        .set_url("https://my.unsaved.edit".into());
    state.tabs.active_tab_mut().modified = true;

    settle(&mut state, pull);

    assert_eq!(
        state.requests["col-auth"][0].name, "Renamed upstream",
        "the pull is saved"
    );
    let open = state.tabs.active_tab();
    assert_eq!(
        (open.id.as_str(), open.url.as_str()),
        (tab.as_str(), "https://my.unsaved.edit")
    );
    assert!(open.modified);
    assert_eq!(state.git.changed_upstream, std::slice::from_ref(&tab));

    settle(&mut state, GitMsg::KeepMine(tab.clone()));
    assert!(state.git.changed_upstream.is_empty());
    assert!(state.tabs.active_tab().modified, "kept edits stay unsaved");
    assert_eq!(
        state.requests["col-auth"][0].name, "Renamed upstream",
        "nothing saved over it"
    );

    state.git.changed_upstream.push(tab.clone());
    settle(&mut state, GitMsg::ReloadTab(tab));
    let reloaded = state.tabs.active_tab();
    assert_eq!(reloaded.title, "Renamed upstream");
    assert!(!reloaded.modified && state.git.changed_upstream.is_empty());
}

// â”€â”€ Removing a repository (bug 11) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

fn with_team_repo(state: &mut AppState, dir: &Path) {
    with_collections(state, vec![second_collection()]);
    let mut team = repo_at(&dir.join("team"), "team");
    team.collection_ids = vec!["col-auth".into()];
    state.git_repos.push(team);
}

#[test]
fn removing_a_repository_asks_what_becomes_of_its_collections() {
    let (mut state, dir) = app("git-remove-ask");
    with_team_repo(&mut state, dir.path());
    settle(&mut state, GitMsg::RemoveRepo("team".into()));
    assert!(matches!(
        state.git.prompt,
        Some(GitPrompt::RemoveRepo { collections: 1, .. })
    ));
    assert_eq!(
        state.git_repos.len(),
        2,
        "nothing removed before the answer"
    );
}

#[test]
fn kept_collections_stay_out_of_local() {
    let (mut state, dir) = app("git-remove-keep");
    with_team_repo(&mut state, dir.path());
    settle(
        &mut state,
        GitMsg::ConfirmRemoveRepo {
            id: "team".into(),
            keep_collections: true,
        },
    );

    assert_eq!(state.git_repos.len(), 1);
    assert_eq!(names(&state), ["Auth service"], "still in the workspace");
    assert!(
        owned_collection_ids(&state, repos::LOCAL_ID).is_empty(),
        "Local doesn't adopt it"
    );
    assert_eq!(repos::load_local_only(&state.data_dir), ["col-auth"]);
}

#[test]
fn removed_collections_leave_the_workspace() {
    let (mut state, dir) = app("git-remove-delete");
    with_team_repo(&mut state, dir.path());
    settle(
        &mut state,
        GitMsg::ConfirmRemoveRepo {
            id: "team".into(),
            keep_collections: false,
        },
    );
    assert_eq!(state.git_repos.len(), 1);
    assert!(names(&state).is_empty());
}

#[test]
fn deleting_a_repositorys_collection_leaves_its_jobs_working() {
    let (mut state, dir) = app("git-delete-owned");
    with_team_repo(&mut state, dir.path());
    let delete = crate::state::sidebar::DeleteTarget::Collection("col-auth".into());
    send(
        &mut state,
        Message::Sidebar(SidebarMsg::DeleteAsked(delete)),
    );
    send(&mut state, Message::Sidebar(SidebarMsg::DeleteConfirmed));
    assert!(state.collections.is_empty());

    let ids = owned_collection_ids(&state, "team");
    let read = jobs::read_collections(&state, &ids);
    assert!(read.is_ok(), "{:?}", read.err());
    let saved = repos::load(&state.data_dir);
    assert!(
        saved.iter().all(|r| r.collection_ids.is_empty()),
        "{saved:?}"
    );
}

// â”€â”€ Commit identity (bug 12) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

fn identity(name: &str, email: &str) -> vcs::GitIdentity {
    vcs::GitIdentity {
        name: name.into(),
        email: email.into(),
    }
}

#[test]
fn without_any_identity_a_commit_keeps_the_typed_message() {
    let (mut state, _dir) = app("git-identity-missing");
    state.git_user_name.clear();
    state.git_user_email.clear();
    state.git.repo_identity = None;
    state.git_commit_message = "my message".into();
    settle(&mut state, GitMsg::Commit);
    assert_eq!(state.git_commit_message, "my message");
    assert!(
        state
            .status_message
            .as_deref()
            .unwrap()
            .contains("Settings → Git")
    );
}

#[test]
fn the_shown_author_is_the_commit_author() {
    let (mut state, dir) = app("git-identity-shown");
    let repo = dir.path().join("work");
    vcs::init(&repo).unwrap();
    state.git_user_name.clear();
    state.git_user_email.clear();
    state.git.repo_identity = Some(identity("Work Ada", "ada@work.invalid"));
    let shown = crate::state::git::commit_identity(
        &state.git_user_name,
        &state.git_user_email,
        state.git.repo_identity.as_ref(),
    )
    .unwrap();

    worker::commit(
        &tree(&repo, vec![second_collection()]),
        &shown,
        "first",
        None,
        false,
    );

    // Run from a git hook, these would point the CLI at the outer repository.
    let author = std::process::Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .arg("-C")
        .arg(&repo)
        .args(["log", "-1", "--format=%an <%ae>"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&author.stdout).trim(),
        format!("{} <{}>", shown.name, shown.email)
    );
}

#[test]
fn a_loaded_view_brings_the_repositorys_identity_without_touching_settings() {
    let (mut state, _dir) = app("git-identity-loaded");
    state.git_user_name = "Override".into();
    state.git_user_email = String::new();
    let view = GitView {
        repo: state.git_active_repo.clone(),
        generation: state.git.generation,
        summaries: Vec::new(),
        status: None,
        branches: Vec::new(),
        log: Vec::new(),
        removed_names: std::collections::HashMap::new(),
        warnings: Vec::new(),
        identity: Some(identity("Work Ada", "ada@work.invalid")),
        conflicts: Vec::new(),
        stashes: Vec::new(),
        tags: Vec::new(),
        remotes: Vec::new(),
    };
    settle(&mut state, GitMsg::Loaded(Box::new(view)));
    assert_eq!(
        (state.git_user_name.as_str(), state.git_user_email.as_str()),
        ("Override", "")
    );
    assert_eq!(
        state.git.repo_identity,
        Some(identity("Work Ada", "ada@work.invalid"))
    );
}

// â”€â”€ Work saved while a job runs â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

fn unchanged_upstream() -> LoadedCollections {
    LoadedCollections {
        collections: vec![second_collection()],
        unreadable: Vec::new(),
    }
}

#[test]
fn a_request_saved_during_a_pull_keeps_its_saved_version() {
    let (mut state, _dir) = app("git-save-during-pull");
    with_collections(&mut state, vec![second_collection()]);
    let request = state.requests["col-auth"][0].clone();
    state.tabs.open_request(&request);
    let pull = synced(&state, repos::LOCAL_ID, unchanged_upstream());

    let tab = state.tabs.active_tab_mut();
    tab.set_url("https://saved.during.pull".into());
    tab.modified = true;
    send(
        &mut state,
        Message::Request(crate::message::RequestMsg::SaveRequest),
    );
    assert!(!state.tabs.active_tab().modified);
    settle(&mut state, pull);

    assert_eq!(
        state.requests["col-auth"][0].url,
        "https://saved.during.pull"
    );
    assert_eq!(state.tabs.active_tab().url, "https://saved.during.pull");
    let root = state.folder_collections["col-auth"].clone();
    let in_folder = crate::services::storage::collection_folder::read(&root).unwrap();
    assert_eq!(
        in_folder.collections[0].all_requests()[0].url,
        "https://saved.during.pull"
    );
    let status = state.status_message.clone().unwrap();
    assert!(
        status.contains("Auth service changed while git ran"),
        "{status}"
    );
}

#[test]
fn a_collection_deleted_during_a_pull_stays_deleted() {
    let (mut state, _dir) = app("git-delete-during-pull");
    with_collections(&mut state, vec![second_collection()]);
    let pull = synced(&state, repos::LOCAL_ID, unchanged_upstream());

    let delete = crate::state::sidebar::DeleteTarget::Collection("col-auth".into());
    send(
        &mut state,
        Message::Sidebar(SidebarMsg::DeleteAsked(delete)),
    );
    send(&mut state, Message::Sidebar(SidebarMsg::DeleteConfirmed));
    settle(&mut state, pull);

    assert!(names(&state).is_empty());
}

#[test]
fn a_collection_created_during_a_restore_survives_it() {
    let (mut state, _dir) = app("git-new-during-restore");
    with_collections(&mut state, vec![second_collection()]);
    let local = state.git_repos[0].path.clone();
    vcs::init(&local).unwrap();
    vcs::write_working_tree(&local, &[second_collection()], "", "").unwrap();
    vcs::commit(&local, &identity("T", "t@example.invalid"), "first").unwrap();
    let commit = vcs::full_log(&local, 1)[0].id.clone();
    let saved = tree(&local, saved_collections(&state, repos::LOCAL_ID));
    let restored = worker::restore(repos::LOCAL_ID.into(), saved, &commit);

    send(&mut state, Message::Sidebar(SidebarMsg::NewCollection));
    assert_eq!(state.collections.len(), 2);
    settle(&mut state, restored);

    assert_eq!(state.collections.len(), 2, "{:?}", names(&state));
}

#[test]
fn closing_the_window_mid_pull_waits_for_the_pull_to_land() {
    let (mut state, _dir) = app("git-close-mid-pull");
    with_collections(&mut state, vec![second_collection()]);
    let _ = jobs::enqueue(
        &mut state,
        GitJob::Pull {
            repo: repos::LOCAL_ID.into(),
        },
    );
    let window = iced::window::Id::unique();
    send(
        &mut state,
        Message::App(crate::message::AppMsg::WindowCloseRequested(window)),
    );
    assert_eq!(state.git.close_when_idle, Some(window));

    let mut pulled = second_collection();
    pulled.collection.name = "Pulled".into();
    let pull = synced(
        &state,
        repos::LOCAL_ID,
        LoadedCollections {
            collections: vec![pulled],
            unreadable: Vec::new(),
        },
    );
    settle(&mut state, GitMsg::JobFinished(Box::new(pull)));
    assert_eq!(names(&state), ["Pulled"]);
    assert!(
        state.git.close_when_idle.is_some(),
        "the refresh after it runs first"
    );

    let refreshed = GitMsg::Error("refreshed".into());
    settle(&mut state, GitMsg::JobFinished(Box::new(refreshed)));
    assert!(!state.git.jobs.is_busy());
    assert_eq!(state.git.close_when_idle, None, "the close goes ahead");
}

// â”€â”€ Folders moved between collections â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// `sample_collection()`'s Catalog folder, moved upstream into
/// `second_collection()`, listed in `order`.
fn moved_folder(order: [usize; 2]) -> LoadedCollections {
    fn rehome(group: &mut crate::domain::group::ImportedGroup, collection: &str) {
        for r in &mut group.requests {
            r.collection_id = collection.into();
        }
        for child in &mut group.groups {
            rehome(child, collection);
        }
    }
    let mut storefront = sample_collection();
    let mut catalog = storefront.groups.remove(0);
    catalog.parent_id = "col-auth".into();
    rehome(&mut catalog, "col-auth");
    let mut auth = second_collection();
    auth.groups.push(catalog);
    let both = [storefront, auth];
    LoadedCollections {
        collections: order.map(|i| both[i].clone()).to_vec(),
        unreadable: Vec::new(),
    }
}

#[test]
fn a_folder_moved_between_collections_keeps_its_requests_in_either_order() {
    for order in [[0, 1], [1, 0]] {
        let (mut state, dir) = app("git-moved-folder");
        with_collections(&mut state, vec![sample_collection(), second_collection()]);

        let pull = synced(&state, repos::LOCAL_ID, moved_folder(order));
        settle(&mut state, pull);
        eprintln!(
            "DEBUG collections={:?} groups={:?} requests={:?} status={:?} repos={:?}",
            state.collections.iter().map(|c| &c.id).collect::<Vec<_>>(),
            state
                .groups
                .iter()
                .map(|g| (&g.id, &g.parent_id))
                .collect::<Vec<_>>(),
            state
                .requests
                .iter()
                .map(|(k, v)| (k, v.iter().map(|r| &r.id).collect::<Vec<_>>()))
                .collect::<Vec<_>>(),
            state.status_message,
            state
                .git_repos
                .iter()
                .map(|r| (&r.id, &r.collection_ids))
                .collect::<Vec<_>>()
        );

        let failed = state.store.as_ref().unwrap().failed_so_far();
        assert!(failed.is_empty(), "{order:?}: {failed:?}");
        for (id, parent) in [("grp-catalog", "col-auth"), ("grp-products", "grp-catalog")] {
            let found: Vec<_> = state.groups.iter().filter(|g| g.id == id).collect();
            assert!(
                found.len() == 1 && found[0].parent_id == parent,
                "{order:?}: {found:?}"
            );
        }
        let moved = ["req-post", "req-full", "req-patch"];
        let holds_moved = |requests: &[crate::domain::collection::SavedRequest]| {
            moved.iter().all(|id| requests.iter().any(|r| r.id == *id))
        };
        assert!(holds_moved(&state.requests["col-auth"]), "{order:?}");
        assert!(
            !state.requests[COLLECTION_ID]
                .iter()
                .any(|r| moved.contains(&r.id.as_str())),
            "{order:?}"
        );
        drop(state);

        let back = crate::app::boot::load(dir.path().join("data"));
        // Reloaded from folders: ids are path-derived, names are identity.
        let auth = back
            .collections
            .iter()
            .find(|c| c.name == "Auth service")
            .expect("auth collection reloads");
        assert!(
            back.groups
                .iter()
                .any(|g| g.name == "Catalog" && g.parent_id == auth.id),
            "{order:?}: {:?}",
            back.groups
        );
        // Requests in the moved folder load lazily; hydrate to count.
        let auth_id = auth.id.clone();
        let mut back = back;
        crate::app::lazy::ensure_collection(&mut back, &auth_id);
        assert_eq!(back.requests[&auth_id].len(), 4, "{order:?}");
    }
}

fn status_with(ahead: usize, behind: usize) -> vcs::RepoStatus {
    vcs::RepoStatus {
        branch: "main".into(),
        changes: Vec::new(),
        remote_url: Some("https://example.invalid/repo.git".into()),
        ahead,
        behind,
    }
}

#[test]
fn push_and_pull_ask_first_with_the_counts() {
    let (mut state, _dir) = app("git-ask-sync");
    state.git_status = Some(status_with(2, 1));
    settle(&mut state, GitMsg::AskPush);
    assert!(matches!(
        state.git.prompt,
        Some(GitPrompt::Push {
            ahead: 2,
            behind: 1,
            ..
        })
    ));
    settle(&mut state, GitMsg::ConfirmPush);
    assert!(state.git.prompt.is_none());
    assert!(state.git.jobs.is_busy(), "the push job is queued");

    let (mut state, _dir) = app("git-ask-pull");
    state.git_status = Some(status_with(0, 3));
    settle(&mut state, GitMsg::AskPull);
    assert!(matches!(
        state.git.prompt,
        Some(GitPrompt::Pull { behind: 3, .. })
    ));
    settle(&mut state, GitMsg::DismissPrompt);
    assert!(state.git.prompt.is_none());
    assert!(!state.git.jobs.is_busy(), "dismissing pulls nothing");

    let (mut state, _dir) = app("git-ask-nothing");
    state.git_status = Some(status_with(0, 0));
    settle(&mut state, GitMsg::AskPush);
    assert!(state.git.prompt.is_none());
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("Nothing to push")),
        "{:?}",
        state.status_message
    );
}

#[test]
fn a_commit_waits_until_conflicts_are_settled() {
    let (mut state, _dir) = app("git-commit-conflict");
    state.git_user_name = "Ada".into();
    state.git_user_email = "ada@example.invalid".into();
    state.git_commit_message = "combine".into();
    state.git.conflicts.push(vcs::ConflictedFile {
        path: "collections/Acme/login.yml".into(),
        ours: Some("url: mine".into()),
        theirs: Some("url: theirs".into()),
        base: None,
        working: None,
        hunks: 1,
    });
    settle(&mut state, GitMsg::Commit);
    assert!(!state.git.jobs.is_busy(), "no commit job while conflicted");
    assert_eq!(state.git_commit_message, "combine", "the message is kept");
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("Conflicts group")),
        "{:?}",
        state.status_message
    );
}

#[test]
fn picking_a_changed_file_opens_the_one_diff_editor_tab() {
    let (mut state, _dir) = app("git-diff-tab");
    settle(
        &mut state,
        GitMsg::OpenFileDiff("collections/Acme/auth/login.yml".into()),
    );
    let tab = state.tabs.active_tab();
    assert!(tab.is_git_diff(), "the diff opens as an editor tab");
    assert_eq!(tab.title, "Acme / auth / login", "titled by friendly name");
    assert_eq!(
        state.git_diff.as_ref().map(|d| d.path.as_str()),
        Some("collections/Acme/auth/login.yml")
    );
    let tabs = state.tabs.tabs.len();

    // Another file retitles the same tab, IntelliJ-style.
    settle(
        &mut state,
        GitMsg::OpenFileDiff("collections/Acme/logout.yml".into()),
    );
    assert_eq!(state.tabs.tabs.len(), tabs, "no second diff tab");
    assert_eq!(state.tabs.active_tab().title, "Acme / logout");

    // Closing the tab closes the diff with it.
    let id = state.tabs.active_tab().id.clone();
    send(
        &mut state,
        Message::Request(crate::message::RequestMsg::CloseTab(id)),
    );
    assert!(state.git_diff.is_none());
    assert!(
        !state
            .tabs
            .tabs
            .iter()
            .any(crate::state::tabs::RequestTabState::is_git_diff)
    );
}

#[test]
fn the_git_window_toggles_apart_from_the_commit_panel() {
    let (mut state, _dir) = app("git-window-toggle");
    assert!(!state.git.log_open, "closed until asked for");
    settle(&mut state, GitMsg::ToggleGitLog);
    assert!(state.git.log_open);
    assert_eq!(
        state.git.bottom_tab,
        crate::state::git::GitBottomTab::Log,
        "the Log is its first tab"
    );
    settle(
        &mut state,
        GitMsg::SelectGitBottomTab(crate::state::git::GitBottomTab::Repositories),
    );
    assert!(state.git.log_open);
    assert_eq!(
        state.git.bottom_tab,
        crate::state::git::GitBottomTab::Repositories
    );
    settle(&mut state, GitMsg::ToggleGitLog);
    assert!(!state.git.log_open, "the status bar toggle closes it");
    settle(&mut state, GitMsg::ToggleGitLog);
    assert!(state.git.log_open);
    settle(
        &mut state,
        GitMsg::ToggleGitBottomTab(crate::state::git::GitBottomTab::Repositories),
    );
    assert!(!state.git.log_open, "clicking the open tab closes it");
}

#[test]
fn clicking_a_conflicted_file_opens_its_resolution_dialog_not_a_diff() {
    let (mut state, _dir) = app("git-conflict-dialog");
    state.git.conflicts.push(vcs::ConflictedFile {
        path: "collections/Acme/login.yml".into(),
        ours: Some("url: mine".into()),
        theirs: Some("url: theirs".into()),
        base: None,
        working: None,
        hunks: 1,
    });
    settle(
        &mut state,
        GitMsg::OpenFileDiff("collections/Acme/login.yml".into()),
    );
    assert_eq!(
        state.git.conflict_dialog.as_deref(),
        Some("collections/Acme/login.yml"),
        "the Conflicts group opens the resolution dialog"
    );
    assert!(
        !state.tabs.active_tab().is_git_diff(),
        "no diff tab for a conflict"
    );
    assert!(state.modal_open(), "the dialog holds the keyboard");
    settle(&mut state, GitMsg::CloseConflict);
    assert!(state.git.conflict_dialog.is_none());
    // A file that is not conflicted opens nothing.
    settle(
        &mut state,
        GitMsg::OpenConflict("collections/Acme/other.yml".into()),
    );
    assert!(state.git.conflict_dialog.is_none());
}

#[test]
fn asking_to_push_without_a_remote_opens_the_repositories_tab() {
    let (mut state, _dir) = app("git-push-no-remote");
    state.git_status = Some(vcs::RepoStatus {
        branch: "main".into(),
        changes: Vec::new(),
        remote_url: None,
        ahead: 1,
        behind: 0,
    });
    settle(&mut state, GitMsg::AskPush);
    assert!(
        state.git.prompt.is_none(),
        "no push dialog without a remote"
    );
    assert!(state.git.log_open, "the Git window opens instead");
    assert_eq!(
        state.git.bottom_tab,
        crate::state::git::GitBottomTab::Repositories,
        "on the tab where the remote is set"
    );
}

// ── The editable diff (Android Studio's right side) ─────────────────

/// Opens `login.yml`'s diff in the workspace repository with
/// `before` committed and `after` in the working tree, the file on
/// disk holding `after` exactly as the diff loaded it.
fn open_diff(state: &mut AppState, before: &str, after: &str) {
    let root = state.workspace_dir.clone();
    vcs::init(&root).unwrap();
    std::fs::write(root.join("login.yml"), after).unwrap();
    state.git_active_repo = repos::WORKSPACE_ID.to_owned();
    settle(state, GitMsg::OpenFileDiff("login.yml".into()));
    let generation = state.git.generation;
    settle(
        state,
        GitMsg::DiffLoaded {
            repo: repos::WORKSPACE_ID.into(),
            generation,
            path: "login.yml".into(),
            sides: Box::new(vcs::DiffSides {
                diff: format!("-url: {before}\n+url: {after}\n"),
                before: Some(before.to_owned()),
                after: Some(after.to_owned()),
                editable: true,
                note: None,
            }),
        },
    );
}

/// Types `text` over the diff's whole After side, as a paste would.
fn edit_diff(state: &mut AppState, text: &str) {
    use crate::ui::widgets::nyawit_editor::Msg;
    settle(
        state,
        GitMsg::DiffAfterEdited(Msg::Action(nyawit_editor::Action::SelectAll)),
    );
    settle(state, GitMsg::DiffAfterEdited(Msg::Paste(text.to_owned())));
}

/// Runs the queued save's blocking half inline against the workspace
/// repository and applies its answer, as the job queue would.
fn run_save(state: &mut AppState, overwrite: bool) {
    let diff = state.git_diff.as_ref().expect("diff open");
    let expected = diff.loaded_after.clone();
    let content = diff.after.as_ref().unwrap().content();
    let answer = worker::save_diff(
        repos::WORKSPACE_ID.into(),
        state.git.generation,
        &state.workspace_dir.clone(),
        "login.yml".into(),
        expected,
        content,
        overwrite,
    );
    let task = handle(state, GitMsg::JobFinished(Box::new(answer)));
    crate::app::settle(state, task);
}

#[test]
fn editing_the_diff_touches_nothing_until_the_explicit_save() {
    let (mut state, _dir) = app("git-diff-edit-save");
    open_diff(
        &mut state,
        "url: https://old.example\n",
        "url: https://new.example\n",
    );
    edit_diff(&mut state, "url: https://edited.example\n");

    let on_disk = std::fs::read_to_string(state.workspace_dir.join("login.yml")).unwrap();
    assert_eq!(
        on_disk, "url: https://new.example\n",
        "edit alone writes nothing"
    );
    assert!(state.git_diff.as_ref().unwrap().is_dirty());
    assert!(
        state.tabs.active_tab().modified,
        "the tab carries the unsaved dot"
    );

    settle(&mut state, GitMsg::SaveDiff);
    run_save(&mut state, false);

    let on_disk = std::fs::read_to_string(state.workspace_dir.join("login.yml")).unwrap();
    assert_eq!(on_disk, "url: https://edited.example\n");
    assert!(!state.git_diff.as_ref().unwrap().is_dirty());
    assert!(!state.tabs.active_tab().modified);
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.starts_with("Saved login.yml")),
        "{:?}",
        state.status_message
    );
    assert!(
        !state.git.jobs.is_busy(),
        "the panel refresh after the save ran to completion"
    );
}

#[test]
fn invalid_yaml_is_refused_and_the_edits_stay() {
    let (mut state, _dir) = app("git-diff-invalid-yaml");
    open_diff(
        &mut state,
        "url: https://old.example\n",
        "url: https://new.example\n",
    );
    edit_diff(&mut state, "url: [unclosed\n");
    settle(&mut state, GitMsg::SaveDiff);
    run_save(&mut state, false);

    let on_disk = std::fs::read_to_string(state.workspace_dir.join("login.yml")).unwrap();
    assert_eq!(
        on_disk, "url: https://new.example\n",
        "the file is untouched"
    );
    let diff = state.git_diff.as_ref().unwrap();
    assert!(diff.is_dirty(), "the edits are still there to fix");
    assert_eq!(diff.after.as_ref().unwrap().content(), "url: [unclosed\n");
    let error = diff.error.as_deref().expect("the tab shows the refusal");
    assert!(
        error.contains("login.yml") && error.contains("invalid YAML"),
        "{error}"
    );
    assert!(state.tabs.active_tab().modified);
}

#[test]
fn a_file_changed_on_disk_asks_instead_of_being_overwritten() {
    let (mut state, _dir) = app("git-diff-disk-changed");
    open_diff(
        &mut state,
        "url: https://old.example\n",
        "url: https://new.example\n",
    );
    edit_diff(&mut state, "url: https://edited.example\n");
    // Someone else edits the file while the diff is open.
    std::fs::write(
        state.workspace_dir.join("login.yml"),
        "url: https://outside.example\n",
    )
    .unwrap();
    settle(&mut state, GitMsg::SaveDiff);
    run_save(&mut state, false);

    let on_disk = std::fs::read_to_string(state.workspace_dir.join("login.yml")).unwrap();
    assert_eq!(on_disk, "url: https://outside.example\n", "not overwritten");
    let diff = state.git_diff.as_ref().unwrap();
    assert!(
        diff.disk_changed,
        "the tab offers reload / overwrite / cancel"
    );
    assert!(diff.is_dirty(), "the edits survive the refusal");

    // Cancel keeps editing; the next save checks again, and the
    // explicit overwrite then writes.
    settle(&mut state, GitMsg::DismissDiffDiskChanged);
    assert!(!state.git_diff.as_ref().unwrap().disk_changed);
    settle(&mut state, GitMsg::SaveDiffOverwrite);
    run_save(&mut state, true);
    let on_disk = std::fs::read_to_string(state.workspace_dir.join("login.yml")).unwrap();
    assert_eq!(on_disk, "url: https://edited.example\n");
    assert!(!state.git_diff.as_ref().unwrap().is_dirty());
}

#[test]
fn closing_a_diff_with_unsaved_edits_asks_first() {
    let (mut state, _dir) = app("git-diff-close-asks");
    open_diff(
        &mut state,
        "url: https://old.example\n",
        "url: https://new.example\n",
    );
    edit_diff(&mut state, "url: https://edited.example\n");
    let id = state.tabs.active_tab().id.clone();

    send(
        &mut state,
        Message::Request(crate::message::RequestMsg::CloseTab(id.clone())),
    );
    assert_eq!(
        state.close_confirm_tab.as_deref(),
        Some(id.as_str()),
        "the close prompt asks"
    );
    assert!(state.git_diff.is_some(), "nothing closed yet");

    // Cancel keeps the tab and its edits.
    send(
        &mut state,
        Message::Request(crate::message::RequestMsg::CancelCloseTab),
    );
    assert!(state.close_confirm_tab.is_none());
    assert!(state.git_diff.as_ref().unwrap().is_dirty());

    // Discard closes the tab and the diff with it.
    send(
        &mut state,
        Message::Request(crate::message::RequestMsg::CloseTab(id)),
    );
    send(
        &mut state,
        Message::Request(crate::message::RequestMsg::ConfirmCloseTab),
    );
    assert!(state.git_diff.is_none());
    assert!(
        !state
            .tabs
            .tabs
            .iter()
            .any(crate::state::tabs::RequestTabState::is_git_diff)
    );
    let on_disk = std::fs::read_to_string(state.workspace_dir.join("login.yml")).unwrap();
    assert_eq!(
        on_disk, "url: https://new.example\n",
        "discarded edits never landed"
    );
}

#[test]
fn a_refresh_never_rebuilds_a_diff_with_unsaved_edits() {
    let (mut state, _dir) = app("git-diff-refresh-keeps");
    open_diff(
        &mut state,
        "url: https://old.example\n",
        "url: https://new.example\n",
    );
    edit_diff(&mut state, "url: https://edited.example\n");

    // A refresh whose changes no longer list the file, and a fresh
    // diff read, both leave the dirty editor alone.
    let generation = state.git.generation;
    settle(
        &mut state,
        GitMsg::Loaded(Box::new(GitView {
            repo: repos::WORKSPACE_ID.into(),
            generation,
            summaries: Vec::new(),
            status: Some(vcs::RepoStatus::default()),
            branches: Vec::new(),
            log: Vec::new(),
            removed_names: std::collections::HashMap::new(),
            warnings: Vec::new(),
            identity: None,
            conflicts: Vec::new(),
            stashes: Vec::new(),
            tags: Vec::new(),
            remotes: Vec::new(),
        })),
    );
    settle(
        &mut state,
        GitMsg::DiffLoaded {
            repo: repos::WORKSPACE_ID.into(),
            generation,
            path: "login.yml".into(),
            sides: Box::new(vcs::DiffSides {
                diff: String::new(),
                before: Some("url: https://old.example\n".into()),
                after: Some("url: https://outside.example\n".into()),
                editable: true,
                note: None,
            }),
        },
    );
    let diff = state.git_diff.as_ref().expect("diff stays open");
    assert_eq!(
        diff.after.as_ref().unwrap().content(),
        "url: https://edited.example\n"
    );

    // Picking another file, committing, or staging would drop or
    // skip the edits: all refuse with the reason.
    settle(&mut state, GitMsg::OpenFileDiff("other.yml".into()));
    assert_eq!(state.git_diff.as_ref().unwrap().path, "login.yml");
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("unsaved edits")),
        "{:?}",
        state.status_message
    );
    state.git_commit_message = "msg".into();
    settle(&mut state, GitMsg::Commit);
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("unsaved edits")),
        "{:?}",
        state.status_message
    );
}

fn write_bru_collection(root: &Path) {
    std::fs::create_dir_all(root.join("environments")).unwrap();
    std::fs::write(
        root.join("bruno.json"),
        r#"{"version":"1","name":"Legacy API","type":"collection"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("ping.bru"),
        "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
    )
    .unwrap();
}

#[test]
fn opening_a_bru_collection_from_the_git_panel_asks_about_migration() {
    let (mut state, dir) = app("git-open-bru");
    let legacy = dir.path().join("legacy");
    write_bru_collection(&legacy);
    vcs::init(&legacy).unwrap();
    let repos_before = state.git_repos.len();

    // Git panel "Open folder…" on a .bru collection repository: the
    // migration dialog asks, instead of the folder being added as an
    // empty native repository ("no Nyawit API collections in it").
    let task = crate::app::update::update(
        &mut state,
        Message::Git(GitMsg::FolderProbed {
            path: legacy.clone(),
            folder: vcs::probe(&legacy),
        }),
    );
    crate::app::settle(&mut state, task);
    assert!(matches!(
        &state.bru_migration_dialog,
        Some(crate::state::workspaces::BruMigrationDialog::Ask { .. })
    ));
    assert_eq!(state.git_repos.len(), repos_before);
    assert!(state.collections.iter().all(|c| c.name != "Legacy API"));

    let task = crate::app::update::update(
        &mut state,
        Message::Workspace(crate::message::WorkspaceMsg::BruMigrationAgreed),
    );
    crate::app::settle(&mut state, task);
    assert!(matches!(
        state.bru_migration_dialog,
        Some(crate::state::workspaces::BruMigrationDialog::Report { .. })
    ));
    assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
    assert!(legacy.join("ping.yml").is_file());
    assert!(!legacy.join("ping.bru").exists());
}

#[test]
fn a_cloned_bru_workspace_asks_about_migration_instead_of_an_empty_repo() {
    let (mut state, dir) = app("git-clone-bru-workspace");
    let workspace = dir.path().join("cloned");
    let legacy = workspace.join("collections/legacy");
    write_bru_collection(&legacy);
    nyawit_store::bruno_workspace::write_manifest(
        &workspace,
        &nyawit_store::WorkspaceManifest {
            name: "Team".to_owned(),
            collections: vec![nyawit_store::WorkspaceCollectionRef {
                name: "Legacy API".to_owned(),
                path: legacy.clone(),
                remote: None,
            }],
            extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
            info_extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
        },
    )
    .unwrap();
    let repos_before = state.git_repos.len();
    let active_before = state.workspaces.active_id().to_owned();

    // What a finished clone hands the panel.
    let task = crate::app::update::update(
        &mut state,
        Message::Git(GitMsg::RepoAdded(Box::new(RepoAddPayload {
            name: "cloned".into(),
            path: workspace.clone(),
            remote_url: Some("https://example.invalid/team/cloned.git".into()),
            loaded: LoadedCollections::default(),
            global_script: None,
        }))),
    );
    crate::app::settle(&mut state, task);
    assert!(matches!(
        &state.bru_migration_dialog,
        Some(crate::state::workspaces::BruMigrationDialog::Ask { .. })
    ));
    assert_eq!(state.git_repos.len(), repos_before);
    assert_eq!(state.workspaces.active_id(), active_before);

    let task = crate::app::update::update(
        &mut state,
        Message::Workspace(crate::message::WorkspaceMsg::BruMigrationAgreed),
    );
    crate::app::settle(&mut state, task);
    assert!(matches!(
        state.bru_migration_dialog,
        Some(crate::state::workspaces::BruMigrationDialog::Report { .. })
    ));
    assert_eq!(state.workspaces.active().name, "Team");
    assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
    assert!(legacy.join("ping.yml").is_file());
    assert!(!legacy.join("ping.bru").exists());
}

#[test]
fn connect_to_git_from_collection_menu_opens_its_repository() {
    let (mut state, _dir) = app("git-connect-menu");
    with_collections(&mut state, vec![sample_collection()]);
    settle(&mut state, GitMsg::ConnectToGitOpened(COLLECTION_ID.into()));
    assert_eq!(state.git_active_repo, format!("collection:{COLLECTION_ID}"));
    assert!(state.git.log_open);
    assert_eq!(
        state.git.bottom_tab,
        crate::state::git::GitBottomTab::Repositories
    );
    assert_eq!(state.sidebar.panel, crate::message::SidebarPanel::Git);
    // Bruno's tree icon: the collection folder holding its own .git
    // marks the row git-connected.
    let root = state.folder_collections[COLLECTION_ID].clone();
    std::fs::create_dir(root.join(".git")).unwrap();
    let rows = crate::ui::sidebar::collections::model::rows(&state);
    assert!(matches!(
        rows.iter().find(|r| r.id == COLLECTION_ID).unwrap().kind,
        crate::ui::sidebar::collections::model::RowKind::Collection {
            git_connected: true,
            ..
        }
    ));
}
