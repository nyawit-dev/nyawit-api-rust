//! The git service against throwaway local repositories. No network: the
//! only "remote" state is a ref written by hand or a URL never contacted.

use std::path::Path;

use git2::Repository;
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::group::ImportedCollection;
use nyawit_git::vcs::*;
use nyawit_testkit::{
    COLLECTION_ID, GLOBAL_PRE_REQUEST_SCRIPT, GLOBAL_TEST_SCRIPT, TempDir, as_written,
    full_saved_request, kv, sample_collection, second_collection,
};

fn me() -> GitIdentity {
    GitIdentity {
        name: "Nyawit Test".into(),
        email: "test@example.invalid".into(),
    }
}

/// A fresh, empty repository.
fn repo(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    init(dir.path()).unwrap();
    dir
}

fn renamed(name: &str) -> Vec<ImportedCollection> {
    let mut c = sample_collection();
    c.collection.name = name.into();
    vec![c]
}

fn names(loaded: &LoadedCollections) -> Vec<String> {
    let mut out: Vec<String> = loaded
        .collections
        .iter()
        .map(|c| c.collection.name.clone())
        .collect();
    out.sort();
    out
}

fn file_names(loaded: &LoadedCollections) -> Vec<&str> {
    let mut out: Vec<&str> = loaded.unreadable.iter().map(|u| u.file.as_str()).collect();
    out.sort_unstable();
    out
}

/// A repo holding `sample_collection()` named `name`, committed once.
fn committed_repo(name: &str) -> (TempDir, String) {
    let dir = repo("vcs");
    write_working_tree(dir.path(), &renamed(name), "", "").unwrap();
    let id = commit(dir.path(), &me(), "first").unwrap();
    (dir, id)
}

fn secrets(r: &SavedRequest) -> [&str; 5] {
    [
        &r.bearer_token,
        &r.basic_pass,
        &r.api_key_value,
        &r.jwt_secret,
        &r.cookie_string,
    ]
}

/// `collection` as git should hold it, by the one rule for what's secret.
fn without_secrets(collection: &ImportedCollection) -> ImportedCollection {
    let mut out = collection.clone();
    nyawit_core::secrets::strip_collection_secrets(&mut out);
    out
}

fn sorted(mut collections: Vec<ImportedCollection>) -> Vec<ImportedCollection> {
    collections.sort_by(|a, b| a.collection.id.cmp(&b.collection.id));
    collections
}

// ── Opening and initialising ──────────────────────────────────────────────────

#[test]
fn init_creates_a_repository_and_leaves_an_existing_one_alone() {
    let parent = TempDir::new("vcs-init");
    let path = parent.path().join("collections");
    init(&path).unwrap();
    assert!(path.join(".git").is_dir(), "the directory is created too");
    let st = status(&path).unwrap();
    assert!(st.changes.is_empty());
    assert_eq!((st.ahead, st.behind), (0, 0));
    assert_eq!(st.remote_url, None);
    assert!(full_log(&path, 10).is_empty(), "no commits yet");

    write_working_tree(&path, &[second_collection()], "", "").unwrap();
    let first = commit(&path, &me(), "first").unwrap();
    init(&path).unwrap();
    assert_eq!(full_log(&path, 10)[0].id, first, "re-init keeps history");
}

#[test]
fn operations_never_turn_a_plain_folder_into_a_repository() {
    let dir = TempDir::new("vcs-plain");
    std::fs::write(dir.path().join("package.json"), r#"{"name": "x"}"#).unwrap();

    assert!(matches!(
        status(dir.path()),
        Err(GitError::NotARepository(_))
    ));
    assert!(matches!(
        write_working_tree(dir.path(), &[second_collection()], "pre", ""),
        Err(GitError::NotARepository(_))
    ));
    assert!(commit(dir.path(), &me(), "x").is_err());
    assert!(branches(dir.path()).is_err());
    assert!(set_remote(dir.path(), "https://example.invalid/x.git").is_err());
    assert!(fetch(dir.path()).is_err());
    assert_eq!(remote_url(dir.path()), None);

    assert!(!dir.path().join(".git").exists());
    assert!(!dir.path().join("col-auth.yml").exists());
}

#[test]
fn a_missing_repository_is_reported_and_not_recreated() {
    let parent = TempDir::new("vcs-missing");
    let gone = parent.path().join("moved-away");

    assert!(matches!(status(&gone), Err(GitError::Missing(_))));
    assert!(matches!(
        write_working_tree(&gone, &[second_collection()], "", ""),
        Err(GitError::Missing(_))
    ));
    assert!(working_diff(&gone).is_err());
    assert!(!gone.exists(), "nothing was recreated");
}

#[test]
fn probing_tells_repositories_plain_folders_and_missing_ones_apart() {
    let dir = repo("vcs-probe");
    assert_eq!(probe(dir.path()), Folder::Repository);

    let sub = dir.path().join("src");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("main.rs"), "").unwrap();
    let Folder::Plain { entries, enclosing } = probe(&sub) else {
        panic!("a subfolder is not a repository root");
    };
    assert_eq!(entries, 1);
    assert_eq!(
        enclosing.map(|p| p.canonicalize().unwrap()),
        Some(dir.path().canonicalize().unwrap())
    );

    assert_eq!(probe(&dir.path().join("nope")), Folder::Missing);
    assert!(!sub.join(".git").exists(), "probing changes nothing");
}

// ── Working tree ──────────────────────────────────────────────────────────────

#[test]
fn working_tree_round_trips_collections_and_global_scripts() {
    let dir = repo("vcs-tree");
    let collections = vec![sample_collection(), second_collection()];
    let skipped = write_working_tree(
        dir.path(),
        &collections,
        GLOBAL_PRE_REQUEST_SCRIPT,
        GLOBAL_TEST_SCRIPT,
    )
    .unwrap();
    assert!(skipped.invalid_ids.is_empty() && skipped.unreadable.is_empty());

    let loaded = load_collections_from(dir.path()).unwrap();
    assert!(loaded.unreadable.is_empty());
    let expected: Vec<_> = collections.iter().map(without_secrets).collect();
    assert_eq!(
        as_written(&sorted(loaded.collections)),
        as_written(&sorted(expected))
    );
    assert_eq!(
        read_global_script(dir.path()),
        Some((GLOBAL_PRE_REQUEST_SCRIPT.into(), GLOBAL_TEST_SCRIPT.into()))
    );

    let mut changes: Vec<(String, String)> = status(dir.path())
        .unwrap()
        .changes
        .into_iter()
        .map(|c| (c.path, c.state))
        .collect();
    changes.sort();
    let new = |p: &str| (p.to_owned(), "new".to_owned());
    assert_eq!(
        changes,
        [
            new("col-auth.yml"),
            new("col-storefront.yml"),
            new("global.yml")
        ]
    );
}

#[test]
fn rewriting_the_tree_drops_removed_collections_and_empty_globals() {
    let dir = repo("vcs-prune");
    write_working_tree(
        dir.path(),
        &[sample_collection(), second_collection()],
        GLOBAL_PRE_REQUEST_SCRIPT,
        "",
    )
    .unwrap();
    std::fs::write(dir.path().join("README.md"), "notes").unwrap();

    write_working_tree(dir.path(), &[second_collection()], "", "").unwrap();

    assert!(!dir.path().join(format!("{COLLECTION_ID}.yml")).exists());
    assert!(dir.path().join("col-auth.yml").exists());
    assert!(
        !dir.path().join("global.yml").exists(),
        "no scripts, no file"
    );
    assert!(
        dir.path().join("README.md").exists(),
        "non-JSON files are left alone"
    );
    assert_eq!(read_global_script(dir.path()), None);
}

#[test]
fn refreshing_never_deletes_files_nyawit_did_not_write() {
    let dir = repo("vcs-foreign");
    let package = r#"{"name": "web", "version": "1.0.0"}"#;
    let tsconfig = "{\n  // comments make this JSONC\n  \"compilerOptions\": {}\n}\n";
    let mut exported = second_collection();
    exported.collection.id = "col-exported".into();
    let export = serde_json::to_string(&exported).unwrap();
    std::fs::write(dir.path().join("package.json"), package).unwrap();
    std::fs::write(dir.path().join("tsconfig.json"), tsconfig).unwrap();
    std::fs::write(dir.path().join("api-export.json"), &export).unwrap();

    for _ in 0..2 {
        write_working_tree(dir.path(), &[sample_collection()], "", "").unwrap();
    }
    write_working_tree(dir.path(), &[], "", "").unwrap();

    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("package.json"), package);
    assert_eq!(read("tsconfig.json"), tsconfig);
    assert_eq!(read("api-export.json"), export, "named after another id");
    assert!(
        !dir.path().join(format!("{COLLECTION_ID}.yml")).exists(),
        "Nyawit API's own file is still removed with its collection"
    );
}

#[test]
fn files_nyawit_cannot_read_are_reported_and_never_overwritten_or_deleted() {
    let dir = repo("vcs-unreadable");
    let both = [sample_collection(), second_collection()];
    write_working_tree(dir.path(), &both, "pre", "").unwrap();
    let truncated = std::fs::read(dir.path().join("col-auth.yml")).unwrap()[..40].to_vec();
    std::fs::write(dir.path().join("col-auth.yml"), &truncated).unwrap();
    let newer = r#"{"collection": {"id": "col-storefront", "schema": 9}, "items": []}"#;
    std::fs::write(dir.path().join("col-storefront.yml"), newer).unwrap();
    std::fs::write(dir.path().join("global.yml"), "<<<<<<< HEAD").unwrap();

    let skipped = write_working_tree(dir.path(), &both, "changed", "").unwrap();
    let mut untouched: Vec<&str> = skipped.unreadable.iter().map(|u| u.file.as_str()).collect();
    untouched.sort_unstable();
    assert_eq!(
        untouched,
        ["col-auth.yml", "col-storefront.yml", "global.yml"]
    );
    write_working_tree(dir.path(), &[], "", "").unwrap();

    let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
    assert_eq!(read("col-auth.yml"), truncated);
    assert_eq!(read("col-storefront.yml"), newer.as_bytes());
    assert_eq!(read("global.yml"), b"<<<<<<< HEAD");
}

#[test]
fn loading_reports_every_collection_file_it_cannot_read() {
    let dir = repo("vcs-load");
    write_working_tree(dir.path(), &[second_collection()], "pre", "").unwrap();
    std::fs::write(dir.path().join("package.json"), r#"{"name": "x"}"#).unwrap();
    std::fs::write(dir.path().join("broken.json"), "{not json").unwrap();
    std::fs::write(
        dir.path().join("newer.json"),
        r#"{"collection": {"id": "newer"}, "requests": 3}"#,
    )
    .unwrap();

    let loaded = load_collections_from(dir.path()).unwrap();
    assert_eq!(names(&loaded), ["Auth service"]);
    assert_eq!(
        file_names(&loaded),
        ["broken.json", "newer.json", "package.json"]
    );
    let problem = |file: &str| {
        let u = loaded.unreadable.iter().find(|u| u.file == file).unwrap();
        (u.collection_id(), u.problem.clone())
    };
    assert!(matches!(
        problem("broken.json"),
        (Some("broken"), FileProblem::Malformed(_))
    ));
    assert!(matches!(
        problem("newer.json"),
        (Some("newer"), FileProblem::Unsupported(_))
    ));
    assert_eq!(
        problem("package.json"),
        (Some("package"), FileProblem::Foreign)
    );
}

#[test]
fn collection_ids_cannot_point_outside_the_working_tree() {
    let parent = TempDir::new("vcs-traversal");
    let dir = parent.path().join("repo");
    init(&dir).unwrap();
    let outside = parent.path().join("escaped");
    let evil: Vec<ImportedCollection> = [
        "../escaped".to_owned(),
        outside.display().to_string(),
        "global".to_owned(),
        "nul".to_owned(),
    ]
    .into_iter()
    .map(|id| {
        let mut c = second_collection();
        c.collection.id = id;
        c
    })
    .collect();

    let skipped = write_working_tree(&dir, &evil, "", "").unwrap();
    assert_eq!(skipped.invalid_ids.len(), 4);
    assert!(!parent.path().join("escaped.yml").exists());
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [".git"]);
}

#[test]
fn a_collection_file_must_hold_the_collection_it_is_named_after() {
    let dir = repo("vcs-wrong-id");
    let mut evil = second_collection();
    evil.collection.id = "../../outside".into();
    std::fs::write(
        dir.path().join("innocent.json"),
        serde_json::to_string(&evil).unwrap(),
    )
    .unwrap();
    commit(dir.path(), &me(), "planted").unwrap();
    let head = full_log(dir.path(), 1).remove(0).id;

    for loaded in [
        load_collections_from(dir.path()).unwrap(),
        read_commit_collections(dir.path(), &head).unwrap(),
    ] {
        assert!(loaded.collections.is_empty());
        assert_eq!(
            loaded.unreadable[0].problem,
            FileProblem::OtherCollection("../../outside".into())
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_collection_file_is_never_followed() {
    let dir = repo("vcs-symlink");
    let target = TempDir::new("vcs-symlink-target");
    let elsewhere = target.path().join("col-auth.yml");
    let original = serde_json::to_string(&second_collection()).unwrap();
    std::fs::write(&elsewhere, &original).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.path().join("col-auth.yml")).unwrap();

    assert!(
        load_collections_from(dir.path())
            .unwrap()
            .collections
            .is_empty()
    );
    write_working_tree(dir.path(), &[], "", "").unwrap();
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), original);
}

// ── Secrets ───────────────────────────────────────────────────────────────────

#[test]
fn committed_files_hold_no_secrets() {
    let (dir, head) = committed_repo("Storefront API");
    let full = full_saved_request();
    let file = std::fs::read_to_string(dir.path().join(format!("{COLLECTION_ID}.yml"))).unwrap();
    for secret in secrets(&full) {
        assert!(!file.contains(secret), "{secret} reached git");
    }
    assert!(
        file.contains("basic_user: alice"),
        "user names are not secrets"
    );
    assert!(file.contains("{{token}}"), "references are kept");

    let committed = read_commit_collections(dir.path(), &head).unwrap();
    let all = committed.collections[0].all_requests();
    let request = all.iter().find(|r| r.id == full.id).unwrap();
    assert_eq!(secrets(request), ["", "", "", "", ""]);
}

#[test]
fn blank_incoming_secrets_keep_the_local_ones() {
    let (dir, _) = committed_repo("Storefront API");
    let local = sample_collection();
    let local_requests: Vec<SavedRequest> = local.all_requests().into_iter().cloned().collect();
    let mut pulled = load_collections_from(dir.path())
        .unwrap()
        .collections
        .remove(0);

    keep_local_secrets(&mut pulled, &local_requests);

    assert_eq!(as_written(&pulled), as_written(&local));
}

#[test]
fn a_legacy_commit_with_secrets_fills_only_empty_local_fields() {
    let mut legacy = second_collection();
    legacy.requests[0].bearer_token = "old-token".into();
    legacy.requests[0].cookie_string = "old=cookie".into();
    let mut local = legacy.requests[0].clone();
    local.bearer_token = String::new();
    local.cookie_string = "newer=cookie".into();

    let mut into_empty_db = legacy.clone();
    keep_local_secrets(&mut into_empty_db, &[]);
    assert_eq!(into_empty_db.requests[0].bearer_token, "old-token");

    let mut incoming = legacy;
    keep_local_secrets(&mut incoming, std::slice::from_ref(&local));
    assert_eq!(
        incoming.requests[0].bearer_token, "old-token",
        "fills a blank field"
    );
    assert_eq!(
        incoming.requests[0].cookie_string, "newer=cookie",
        "never replaces a local value"
    );
}

#[test]
fn credential_rows_keep_local_values_while_other_row_edits_come_from_git() {
    let mut local = second_collection();
    local.requests[0].headers = vec![
        kv("h-auth", "authorization", "Bearer s3cret", true),
        kv("h-trace", "X-Trace", "on", true),
    ];
    local.requests[0].cookies = vec![kv("c-sid", "sid", "abc", true)];
    let mut pulled = local.clone();
    nyawit_core::secrets::strip_collection_secrets(&mut pulled);
    assert_eq!(pulled.requests[0].headers[0].value, "", "git never sees it");
    pulled.requests[0].headers[1].value = "off".into();

    keep_local_secrets(&mut pulled, &local.requests);

    let request = &pulled.requests[0];
    assert_eq!(request.headers[0].value, "Bearer s3cret");
    assert_eq!(request.headers[1].value, "off", "a teammate's edit");
    assert_eq!(request.cookies[0].value, "abc");
}

#[test]
fn a_url_password_stays_local_unless_git_changed_the_url() {
    let mut local = second_collection();
    "https://me:s3cret@x.io/a".clone_into(&mut local.requests[0].url);
    let mut pulled = without_secrets(&local);
    assert_eq!(
        pulled.requests[0].url, "https://me@x.io/a",
        "git never sees it"
    );

    keep_local_secrets(&mut pulled, &local.requests);
    assert_eq!(pulled.requests[0].url, "https://me:s3cret@x.io/a");

    let mut moved = without_secrets(&local);
    "https://me@y.io/b".clone_into(&mut moved.requests[0].url);
    keep_local_secrets(&mut moved, &local.requests);
    assert_eq!(
        moved.requests[0].url, "https://me@y.io/b",
        "a teammate's edit"
    );
}

#[test]
fn a_changed_variable_reference_follows_git() {
    let mut incoming = second_collection();
    incoming.requests[0].bearer_token = "{{staging_token}}".into();
    let mut local = incoming.requests[0].clone();
    local.bearer_token = "{{token}}".into();
    keep_local_secrets(&mut incoming, std::slice::from_ref(&local));
    assert_eq!(incoming.requests[0].bearer_token, "{{staging_token}}");

    local.bearer_token = "real-local-token".into();
    keep_local_secrets(&mut incoming, std::slice::from_ref(&local));
    assert_eq!(incoming.requests[0].bearer_token, "real-local-token");
}

// ── History and branches ──────────────────────────────────────────────────────

#[test]
fn commits_show_up_in_the_log_newest_first() {
    let (dir, first) = committed_repo("v1");
    write_working_tree(dir.path(), &renamed("v2"), "", "").unwrap();
    let second = commit(dir.path(), &me(), "second\n\nwith a body").unwrap();

    let log = full_log(dir.path(), 10);
    let ids: Vec<&str> = log.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, [second.as_str(), first.as_str()]);
    assert_eq!(log[0].message, "second\n\nwith a body");
    assert_eq!(log[1].message, "first");
    assert!(
        log[0].timestamp > 1_700_000_000,
        "commit time is a unix timestamp"
    );
    assert_eq!(full_log(dir.path(), 1).len(), 1, "limit is honoured");

    let repo = Repository::open(dir.path()).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let author = head.author();
    assert_eq!(author.name().ok(), Some("Nyawit Test"));
    assert_eq!(author.email().ok(), Some("test@example.invalid"));
    assert_eq!(head.parent_id(0).unwrap().to_string(), first);
    assert!(
        status(dir.path()).unwrap().changes.is_empty(),
        "commit stages everything"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn the_log_spans_every_branch_with_labels() {
    let dir = repo("vcs-log-all-branches");
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write("base.txt", "base\n");
    let base = commit(dir.path(), &me(), "base").unwrap();
    let main = status(dir.path()).unwrap().branch;

    // A branch that gets merged back.
    create_branch(dir.path(), "feature").unwrap();
    checkout_branch(dir.path(), "feature", Checkout::Safe).unwrap();
    write("feature.txt", "feature\n");
    let feature = commit(dir.path(), &me(), "feature work").unwrap();
    checkout_branch(dir.path(), &main, Checkout::Safe).unwrap();
    write("main.txt", "main\n");
    let main_work = commit(dir.path(), &me(), "main work").unwrap();
    let merge = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "merge",
            "--no-edit",
            "feature",
        ])
        .output()
        .unwrap();
    assert!(
        merge.status.success(),
        "{}",
        String::from_utf8_lossy(&merge.stderr)
    );
    let merged = full_log(dir.path(), 1).remove(0).id;

    // A branch that is never merged, and one only a remote-tracking
    // ref still names.
    create_branch(dir.path(), "unmerged").unwrap();
    checkout_branch(dir.path(), "unmerged", Checkout::Safe).unwrap();
    write("unmerged.txt", "unmerged\n");
    let unmerged = commit(dir.path(), &me(), "unmerged work").unwrap();
    checkout_branch(dir.path(), &main, Checkout::Safe).unwrap();
    create_branch(dir.path(), "remote-only").unwrap();
    checkout_branch(dir.path(), "remote-only", Checkout::Safe).unwrap();
    write("remote.txt", "remote\n");
    let remote = commit(dir.path(), &me(), "remote work").unwrap();
    checkout_branch(dir.path(), &main, Checkout::Safe).unwrap();
    write("later.txt", "later\n");
    let head = commit(dir.path(), &me(), "later main work").unwrap();

    let repo = Repository::open(dir.path()).unwrap();
    let oid = |id: &str| git2::Oid::from_str(id).unwrap();
    repo.reference(
        "refs/remotes/origin/remote-only",
        oid(&remote),
        true,
        "test",
    )
    .unwrap();
    repo.reference("refs/remotes/origin/main", oid(&merged), true, "test")
        .unwrap();
    repo.reference_symbolic(
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        true,
        "test",
    )
    .unwrap();
    repo.find_branch("remote-only", git2::BranchType::Local)
        .unwrap()
        .delete()
        .unwrap();
    // A lightweight tag on the base, an annotated one on the merge.
    repo.tag_lightweight(
        "v1",
        &repo.find_commit(oid(&base)).unwrap().into_object(),
        false,
    )
    .unwrap();
    let signature = git2::Signature::now("Nyawit Test", "test@example.invalid").unwrap();
    repo.tag(
        "v2",
        &repo.find_commit(oid(&merged)).unwrap().into_object(),
        &signature,
        "release two",
        false,
    )
    .unwrap();

    let log = full_log(dir.path(), 50);
    let ids: Vec<&str> = log.iter().map(|c| c.id.as_str()).collect();
    for expected in [
        &base, &feature, &main_work, &merged, &unmerged, &remote, &head,
    ] {
        assert!(
            ids.contains(&expected.as_str()),
            "{expected} missing from {ids:?}"
        );
    }
    assert_eq!(log.len(), 7, "no commit twice: {ids:?}");
    assert_eq!(ids.last(), Some(&base.as_str()), "the root closes the log");
    let position = |id: &str| ids.iter().position(|c| *c == id).unwrap();
    assert!(position(&head) < position(&merged));
    assert!(position(&merged) < position(&feature));
    assert!(position(&merged) < position(&main_work));
    assert_eq!(
        full_log(dir.path(), 3).len(),
        3,
        "the limit bounds the walk"
    );

    let labelled = |id: &str| {
        log.iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("{id} in the log"))
    };
    let head_commit = labelled(&head);
    assert!(head_commit.is_head);
    assert_eq!(
        head_commit.refs,
        [RefLabel {
            name: main.clone(),
            kind: RefKind::LocalBranch,
            is_current: true,
        }]
    );
    assert_eq!(
        labelled(&unmerged).refs,
        [RefLabel {
            name: "unmerged".into(),
            kind: RefKind::LocalBranch,
            is_current: false,
        }]
    );
    assert!(!labelled(&unmerged).is_head);
    assert_eq!(
        labelled(&remote).refs,
        [RefLabel {
            name: "origin/remote-only".into(),
            kind: RefKind::RemoteBranch,
            is_current: false,
        }]
    );
    // The merged branch keeps its label on its tip; the merge commit
    // carries the remote-tracking branch and the annotated tag, and
    // origin/HEAD adds nothing.
    assert_eq!(
        labelled(&feature).refs,
        [RefLabel {
            name: "feature".into(),
            kind: RefKind::LocalBranch,
            is_current: false,
        }]
    );
    let merge_refs = &labelled(&merged).refs;
    assert_eq!(labelled(&merged).parents.len(), 2, "a merge commit");
    assert_eq!(merge_refs.len(), 2, "{merge_refs:?}");
    assert!(merge_refs.contains(&RefLabel {
        name: "origin/main".into(),
        kind: RefKind::RemoteBranch,
        is_current: false,
    }));
    assert!(merge_refs.contains(&RefLabel {
        name: "v2".into(),
        kind: RefKind::Tag,
        is_current: false,
    }));
    assert_eq!(
        labelled(&base).refs,
        [RefLabel {
            name: "v1".into(),
            kind: RefKind::Tag,
            is_current: false,
        }]
    );
    assert!(
        log.iter()
            .flat_map(|c| &c.refs)
            .all(|r| !r.name.ends_with("/HEAD")),
        "the symbolic origin/HEAD is not a label"
    );

    // Selecting the unmerged commit lists its files, as the Log's
    // right pane does.
    let files = commit_files(dir.path(), &unmerged);
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].path, "unmerged.txt");

    // A detached HEAD is marked, with no branch claiming to be current.
    repo.set_head_detached(oid(&unmerged)).unwrap();
    let log = full_log(dir.path(), 50);
    let detached = log.iter().find(|c| c.id == unmerged).unwrap();
    assert!(detached.is_head);
    assert!(log.iter().flat_map(|c| &c.refs).all(|r| !r.is_current));
}

#[test]
fn restoring_a_commit_reads_it_without_touching_the_working_tree() {
    let (dir, first) = committed_repo("v1");
    write_working_tree(dir.path(), &renamed("v2"), "pre v2", "test v2").unwrap();
    commit(dir.path(), &me(), "second").unwrap();

    let old = read_commit_collections(dir.path(), &first).unwrap();
    assert_eq!(names(&old), ["v1"]);
    assert_eq!(
        old.collections[0].all_requests().len(),
        sample_collection().all_requests().len()
    );
    assert_eq!(
        read_commit_global_script(dir.path(), &first),
        None,
        "v1 had no global.yml"
    );

    let head = full_log(dir.path(), 1).remove(0).id;
    assert_eq!(
        read_commit_global_script(dir.path(), &head),
        Some(("pre v2".into(), "test v2".into()))
    );
    assert_eq!(names(&load_collections_from(dir.path()).unwrap()), ["v2"]);
    assert!(read_commit_collections(dir.path(), "not-a-commit-id").is_err());
}

#[test]
fn branches_can_be_created_and_switched() {
    let (dir, _) = committed_repo("on main");
    let main = status(dir.path()).unwrap().branch;

    create_branch(dir.path(), "feature").unwrap();
    let mut listed: Vec<(String, bool)> = branches(dir.path())
        .unwrap()
        .into_iter()
        .map(|b| (b.name, b.is_head))
        .collect();
    listed.sort();
    let mut expected = vec![("feature".to_owned(), false), (main.clone(), true)];
    expected.sort();
    assert_eq!(listed, expected);
    assert!(
        create_branch(dir.path(), "feature").is_err(),
        "no silent overwrite"
    );

    checkout_branch(dir.path(), "feature", Checkout::Safe).unwrap();
    assert_eq!(status(dir.path()).unwrap().branch, "feature");
    write_working_tree(dir.path(), &renamed("on feature"), "", "").unwrap();
    commit(dir.path(), &me(), "feature work").unwrap();

    checkout_branch(dir.path(), &main, Checkout::Safe).unwrap();
    assert_eq!(status(dir.path()).unwrap().branch, main);
    assert_eq!(
        names(&load_collections_from(dir.path()).unwrap()),
        ["on main"]
    );

    checkout_branch(dir.path(), "feature", Checkout::Safe).unwrap();
    assert_eq!(
        names(&load_collections_from(dir.path()).unwrap()),
        ["on feature"]
    );
    assert!(checkout_branch(dir.path(), "no-such-branch", Checkout::Safe).is_err());
}

#[test]
fn switching_branches_refuses_to_overwrite_uncommitted_changes() {
    let (dir, _) = committed_repo("on main");
    let main = status(dir.path()).unwrap().branch;
    create_branch(dir.path(), "feature").unwrap();
    write_working_tree(dir.path(), &renamed("saved, not committed"), "", "").unwrap();

    let Err(GitError::Dirty(paths)) = checkout_branch(dir.path(), "feature", Checkout::Safe) else {
        panic!("a dirty checkout must be refused");
    };
    assert_eq!(paths, [format!("{COLLECTION_ID}.yml")]);
    assert_eq!(status(dir.path()).unwrap().branch, main);
    assert_eq!(
        names(&load_collections_from(dir.path()).unwrap()),
        ["saved, not committed"],
        "the edit is still on disk"
    );
}

#[test]
fn discarding_changes_switches_and_keeps_files_never_committed() {
    let (dir, _) = committed_repo("on main");
    create_branch(dir.path(), "feature").unwrap();
    let mut collections = renamed("discarded edit");
    collections.push(second_collection());
    write_working_tree(dir.path(), &collections, "", "").unwrap();

    checkout_branch(dir.path(), "feature", Checkout::DiscardChanges).unwrap();
    assert_eq!(status(dir.path()).unwrap().branch, "feature");
    assert_eq!(
        names(&load_collections_from(dir.path()).unwrap()),
        ["Auth service", "on main"]
    );
}

#[test]
fn current_branch_follows_head_and_never_creates_a_repository() {
    let empty = TempDir::new("vcs-head");
    assert_eq!(current_branch(empty.path()), None);
    assert!(!empty.path().join(".git").exists());

    let (dir, _) = committed_repo("on main");
    let main = status(dir.path()).unwrap().branch;
    assert_eq!(current_branch(dir.path()), Some(main));
    create_branch(dir.path(), "feature").unwrap();
    checkout_branch(dir.path(), "feature", Checkout::Safe).unwrap();
    assert_eq!(current_branch(dir.path()).as_deref(), Some("feature"));
}

#[test]
fn working_diff_shows_edits_to_committed_collections() {
    let (dir, _) = committed_repo("Before");
    assert_eq!(
        working_diff(dir.path()).unwrap(),
        "",
        "clean right after a commit"
    );

    write_working_tree(dir.path(), &renamed("After"), "", "").unwrap();
    let diff = working_diff(dir.path()).unwrap();
    assert!(diff.contains("col-storefront.yml"), "{diff}");
    assert!(diff.contains("-  name: Before"), "{diff}");
    assert!(diff.contains("+  name: After"), "{diff}");
}

#[test]
fn working_diff_shows_a_collection_that_was_never_committed() {
    let (dir, _) = committed_repo("Existing");
    let mut collections = renamed("Existing");
    collections.push(second_collection());
    write_working_tree(dir.path(), &collections, "", "").unwrap();
    // Status reports the new file...
    assert!(
        status(dir.path())
            .unwrap()
            .changes
            .iter()
            .any(|c| c.path == "col-auth.yml" && c.state == "new")
    );
    // ...so the diff shows it as well, with its content as added lines.
    let diff = working_diff(dir.path()).unwrap();
    assert!(diff.contains("col-auth.yml"), "diff was: {diff:?}");
    assert!(diff.contains("+  name: Auth service"), "diff was: {diff:?}");
}

#[test]
fn ahead_and_behind_count_against_the_origin_ref() {
    let (dir, first) = committed_repo("v1");
    let branch = status(dir.path()).unwrap().branch;
    {
        let repo = Repository::open(dir.path()).unwrap();
        let oid = git2::Oid::from_str(&first).unwrap();
        repo.reference(&format!("refs/remotes/origin/{branch}"), oid, true, "test")
            .unwrap();
    }
    write_working_tree(dir.path(), &renamed("v2"), "", "").unwrap();
    commit(dir.path(), &me(), "local only").unwrap();

    let st = status(dir.path()).unwrap();
    assert_eq!((st.ahead, st.behind), (1, 0));
}

#[test]
fn remote_url_is_stored_and_updated_without_contacting_it() {
    let dir = repo("vcs-remote");
    assert_eq!(remote_url(dir.path()), None);
    set_remote(dir.path(), "https://example.invalid/team/api.git").unwrap();
    assert_eq!(
        remote_url(dir.path()).as_deref(),
        Some("https://example.invalid/team/api.git")
    );
    set_remote(dir.path(), "git@example.invalid:team/api.git").unwrap();
    assert_eq!(
        status(dir.path()).unwrap().remote_url.as_deref(),
        Some("git@example.invalid:team/api.git")
    );
}

/// Runs the test `name` again in a child process whose git reads `global`
/// as the user's config and `system` as the machine's, and nothing else, so
/// the identity of whoever runs the tests can't leak into it. Returns
/// whether this is that child, which then runs the test body.
fn git_path(path: &std::path::Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/")
}

fn with_only_these_git_configs(name: &str, global: &str, system: &str) -> bool {
    const CHILD: &str = "NYAWIT_TEST_ISOLATED_GIT";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let configs = TempDir::new("vcs-identity-configs");
    let (global_path, system_path) = (configs.path().join("global"), configs.path().join("system"));
    std::fs::write(
        &global_path,
        global.replace("{dir}", &git_path(configs.path())),
    )
    .unwrap();
    std::fs::write(&system_path, system).unwrap();
    std::fs::write(
        configs.path().join("included.gitconfig"),
        "[user]\n\tname = Included Ada\n",
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env("GIT_CONFIG_GLOBAL", &global_path)
        .env("GIT_CONFIG_SYSTEM", &system_path)
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{report}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        report.contains("1 passed"),
        "the child ran no test: {report}"
    );
    false
}

#[test]
fn the_identity_is_the_one_git_itself_would_commit_with() {
    if !with_only_these_git_configs(
        "the_identity_is_the_one_git_itself_would_commit_with",
        "[include]\n\tpath = {dir}/included.gitconfig\n",
        "[user]\n\temail = ada@machine.invalid\n",
    ) {
        return;
    }
    assert_eq!(
        default_identity(),
        Some(GitIdentity {
            name: "Included Ada".into(),
            email: "ada@machine.invalid".into()
        }),
        "a name the user's config includes, an email from the machine's"
    );

    let work = repo("vcs-identity-work");
    let elsewhere = TempDir::new("vcs-identity-include");
    let included = elsewhere.path().join("work.gitconfig");
    std::fs::write(&included, "[user]\n\temail = ada@work.invalid\n").unwrap();
    let workdir = work.path().canonicalize().unwrap();
    let local = work.path().join(".git/config");
    let mut config = std::fs::read_to_string(&local).unwrap();
    config.push_str("[user]\n\tname = Work Ada\n");
    std::fs::write(&local, config).unwrap();
    // A `gitdir` conditional include lives in the user's global config
    // — that is where git (and every guide) puts it; the repository's
    // own config only carries the name above.
    let global = std::env::var_os("GIT_CONFIG_GLOBAL").expect("the isolated global config");
    let mut global_config = std::fs::read_to_string(&global).unwrap();
    global_config.push_str(&format!(
        "[includeIf \"gitdir:{}/\"]\n\tpath = {}\n",
        git_path(&workdir),
        git_path(&included)
    ));
    std::fs::write(&global, global_config).unwrap();
    assert_eq!(
        resolve_identity(work.path()),
        Some(GitIdentity {
            name: "Work Ada".into(),
            email: "ada@work.invalid".into()
        }),
        "the repository's own name and its conditionally included email"
    );

    let plain = repo("vcs-identity-plain");
    assert_eq!(
        resolve_identity(plain.path()),
        default_identity(),
        "nothing of its own: the global identity"
    );
}

#[test]
fn working_diff_is_capped() {
    let (dir, _) = committed_repo("Existing");
    std::fs::write(dir.path().join("huge.txt"), "x\n".repeat(1_300_000)).unwrap();
    let diff = working_diff(dir.path()).unwrap();
    assert!(diff.len() <= 2 * 1024 * 1024 + 64, "{} bytes", diff.len());
    assert!(diff.ends_with("… diff truncated at 2 MB\n"));
}

// ── Conflicts and per-file history ────────────────────────────────────────────

#[test]
fn marker_conflicts_are_detected_and_resolved() {
    let dir = repo("vcs-conflict-markers");
    let file = dir.path().join("collections/api/get.nyawit.yaml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "name: Get\n<<<<<<< HEAD\nurl: https://ours.example\n=======\nurl: https://theirs.example\n>>>>>>> feature\nmethod: GET\n",
    )
    .unwrap();
    let found = conflicts(dir.path()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "collections/api/get.nyawit.yaml");
    assert_eq!(found[0].hunks, 1);
    assert!(found[0].ours.as_deref().unwrap().contains("ours.example"));
    assert!(
        found[0]
            .theirs
            .as_deref()
            .unwrap()
            .contains("theirs.example")
    );
    assert!(has_conflicts(dir.path()));

    let remaining = resolve_conflict(dir.path(), &found[0].path, &Resolution::Theirs).unwrap();
    assert!(remaining.is_empty());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("theirs.example") && !text.contains("<<<<<<<"),
        "{text}"
    );
    // The resolution is staged, ready to commit.
    let st = status(dir.path()).unwrap();
    assert!(st.changes.iter().any(|c| c.path == found[0].path));
}

#[test]
fn index_conflicts_from_a_real_merge_resolve_and_stage() {
    let dir = repo("vcs-conflict-merge");
    let file = dir.path().join("req.nyawit.yaml");
    std::fs::write(&file, "name: Base\nurl: https://base.example\n").unwrap();
    commit(dir.path(), &me(), "base").unwrap();
    create_branch(dir.path(), "feature").unwrap();
    std::fs::write(&file, "name: Ours\nurl: https://ours.example\n").unwrap();
    commit(dir.path(), &me(), "ours").unwrap();
    checkout_branch(dir.path(), "feature", Checkout::Safe).unwrap();
    std::fs::write(&file, "name: Theirs\nurl: https://theirs.example\n").unwrap();
    commit(dir.path(), &me(), "theirs").unwrap();
    // Merge feature into the first branch with system git: it conflicts.
    let main = branches(dir.path())
        .unwrap()
        .into_iter()
        .find(|b| b.name != "feature")
        .unwrap()
        .name;
    checkout_branch(dir.path(), &main, Checkout::Safe).unwrap();
    let merge = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "merge",
            "feature",
        ])
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge must conflict");

    let found = conflicts(dir.path()).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ours.as_deref().unwrap().contains("Ours"));
    assert!(found[0].theirs.as_deref().unwrap().contains("Theirs"));
    assert!(found[0].base.as_deref().unwrap().contains("Base"));

    let remaining = resolve_conflict(dir.path(), &found[0].path, &Resolution::Ours).unwrap();
    assert!(remaining.is_empty());
    assert!(std::fs::read_to_string(&file).unwrap().contains("Ours"));
    // The merge can now be committed.
    commit(dir.path(), &me(), "merge feature").unwrap();
}

#[test]
fn file_history_lists_only_commits_that_touched_the_file() {
    let dir = repo("vcs-file-history");
    let file = dir.path().join("collections/api/get.nyawit.yaml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "name: V1\n").unwrap();
    std::fs::write(dir.path().join("other.txt"), "x").unwrap();
    let first = commit(dir.path(), &me(), "add request").unwrap();
    std::fs::write(dir.path().join("other.txt"), "y").unwrap();
    commit(dir.path(), &me(), "unrelated").unwrap();
    std::fs::write(&file, "name: V2\n").unwrap();
    let third = commit(dir.path(), &me(), "rename request").unwrap();

    let log = file_log(dir.path(), "collections/api/get.nyawit.yaml", 50);
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0].id, third);
    assert_eq!(log[1].id, first);
    assert_eq!(log[0].author, "Nyawit Test");
    assert_eq!(
        file_at_commit(dir.path(), &first, "collections/api/get.nyawit.yaml")
            .unwrap()
            .as_deref(),
        Some("name: V1\n")
    );
    assert!(restore_file(dir.path(), &first, "collections/api/get.nyawit.yaml").unwrap());
    assert_eq!(
        std::fs::read_to_string(&file)
            .unwrap()
            .replace("\r\n", "\n"),
        "name: V1\n"
    );
    // Restore is an uncommitted edit, not a new commit.
    assert_eq!(full_log(dir.path(), 10).len(), 3);
}

#[test]
fn restore_file_refuses_git_internals_and_traversal() {
    let dir = repo("vcs-restore-git");
    std::fs::write(dir.path().join("req.yml"), "name: V1\n").unwrap();
    let first = commit(dir.path(), &me(), "add request").unwrap();
    for evil in [
        ".git/hooks/pre-commit",
        ".git/config",
        "sub/.git/hooks/pre-commit",
        "../outside.txt",
        "/tmp/outside.txt",
    ] {
        assert!(
            restore_file(dir.path(), &first, evil).is_err(),
            "restore_file allowed {evil}"
        );
        assert!(
            file_at_commit(dir.path(), &first, evil).is_err(),
            "file_at_commit allowed {evil}"
        );
    }
    assert!(!dir.path().join(".git/hooks/pre-commit").exists());
}

#[test]
fn blame_attributes_each_line_to_the_commit_that_last_changed_it() {
    let dir = repo("vcs-blame");
    let file = dir.path().join("req.nyawit.yaml");
    let path = "req.nyawit.yaml";
    std::fs::write(&file, "name: One\nurl: https://one.example\nmethod: GET\n").unwrap();
    let first = commit(dir.path(), &me(), "add request").unwrap();
    // The second commit changes only the URL line; blame should keep the
    // other two lines attributed to the first commit.
    std::fs::write(&file, "name: One\nurl: https://two.example\nmethod: GET\n").unwrap();
    let second = commit(dir.path(), &me(), "change url").unwrap();

    let blame = blame_file(dir.path(), path).unwrap();
    assert_eq!(blame.len(), 3, "{blame:?}");
    assert_eq!(blame[0].line_no, 1);
    assert_eq!(blame[0].commit_id, first);
    assert_eq!(blame[0].text, "name: One");
    assert_eq!(blame[1].line_no, 2);
    assert_eq!(blame[1].commit_id, second);
    assert_eq!(blame[1].short_id, &second[..8]);
    assert_eq!(blame[1].text, "url: https://two.example");
    assert_eq!(blame[2].commit_id, first);
    assert_eq!(blame[2].text, "method: GET");
    assert_eq!(blame[0].author, "Nyawit Test");
    assert!(blame[0].timestamp > 1_700_000_000);
}

#[test]
fn blame_reports_uncommitted_files_and_fresh_repos_friendly() {
    let fresh = repo("vcs-blame-fresh");
    std::fs::write(fresh.path().join("x.txt"), "x\n").unwrap();
    let err = blame_file(fresh.path(), "x.txt").unwrap_err().to_string();
    assert!(err.contains("commit the workspace first"), "{err}");

    let dir = repo("vcs-blame-uncommitted");
    std::fs::write(dir.path().join("committed.txt"), "x\n").unwrap();
    commit(dir.path(), &me(), "first").unwrap();
    std::fs::write(dir.path().join("new.txt"), "y\n").unwrap();
    let err = blame_file(dir.path(), "new.txt").unwrap_err().to_string();
    assert!(err.contains("has not been committed yet"), "{err}");

    assert!(blame_file(dir.path(), "../escape.txt").is_err());
    assert!(matches!(
        blame_file(&dir.path().join("gone"), "committed.txt"),
        Err(GitError::Missing(_))
    ));
}

#[test]
fn checkout_commit_restores_the_tree_without_moving_head() {
    let (dir, first) = committed_repo("First");
    write_working_tree(dir.path(), &renamed("Second"), "", "").unwrap();
    let second = commit(dir.path(), &me(), "second").unwrap();
    assert!(dir.path().join(format!("{COLLECTION_ID}.yml")).exists());

    checkout_commit(dir.path(), &first).unwrap();
    let loaded = load_collections_from(dir.path()).unwrap();
    assert_eq!(names(&loaded), ["First"]);
    // HEAD is untouched: the restore is an uncommitted change to review.
    assert_eq!(full_log(dir.path(), 1)[0].id, second);
}

// ── Staging, discarding, per-file diff, pull ─────────────────────────────────

const GET: &str = "collections/api/get.yaml";
const LIST: &str = "collections/api/list.yaml";

fn request_yaml(name: &str, url: &str) -> String {
    format!("name: {name}\nurl: {url}\nmethod: GET\n")
}

fn write_file(dir: &TempDir, relative: &str, text: &str) {
    let path = dir.path().join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read_file(dir: &TempDir, relative: &str) -> String {
    std::fs::read_to_string(dir.path().join(relative)).unwrap()
}

/// The status entry for `relative`, panicking with the whole status when
/// the file is not listed as changed.
fn change(dir: &TempDir, relative: &str) -> FileChange {
    let st = status(dir.path()).unwrap();
    st.changes
        .iter()
        .find(|c| c.path == relative)
        .cloned()
        .unwrap_or_else(|| panic!("{relative} not in changes: {:?}", st.changes))
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

/// System git in `dir`, for the setup the API deliberately has no call
/// for (a bare remote, a local identity for merge commits).
fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn configure_identity(dir: &TempDir) {
    git(dir.path(), &["config", "user.name", "Nyawit Test"]);
    git(
        dir.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    git(dir.path(), &["config", "commit.gpgsign", "false"]);
}

#[test]
fn commit_staged_commits_only_what_is_staged() {
    let dir = repo("vcs-stage-partial");
    write_file(&dir, GET, &request_yaml("Get", "https://one.example"));
    write_file(&dir, LIST, &request_yaml("List", "https://list.example"));

    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    let staged = change(&dir, GET);
    assert_eq!(staged.state, "new");
    assert!(staged.staged && !staged.unstaged && !staged.conflicted);
    let untracked = change(&dir, LIST);
    assert!(!untracked.staged && untracked.unstaged);

    let first = commit_staged(dir.path(), &me(), "add get").unwrap();
    let files = commit_files(dir.path(), &first);
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].path, GET);
    assert_eq!(files[0].state, "new");
    assert!(!files[0].staged && !files[0].unstaged && !files[0].conflicted);
    assert_eq!(file_at_commit(dir.path(), &first, LIST).unwrap(), None);
    assert!(change(&dir, LIST).unstaged, "the rest stays uncommitted");

    let log = full_log(dir.path(), 10);
    assert_eq!(log[0].author, "Nyawit Test");
    assert_eq!(log[0].author_email, "test@example.invalid");
    assert!(log[0].parents.is_empty(), "a root commit has no parents");

    // Staged, then edited again: the commit takes the staged text, the
    // later edit stays in the working tree.
    write_file(&dir, GET, &request_yaml("Get", "https://two.example"));
    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    write_file(&dir, GET, &request_yaml("Get", "https://three.example"));
    let both = change(&dir, GET);
    assert_eq!(both.state, "modified");
    assert!(both.staged && both.unstaged, "staged and edited again");

    let second = commit_staged(dir.path(), &me(), "two").unwrap();
    assert_eq!(
        file_at_commit(dir.path(), &second, GET).unwrap().as_deref(),
        Some(request_yaml("Get", "https://two.example").as_str())
    );
    assert!(read_file(&dir, GET).contains("three.example"));
    let left = change(&dir, GET);
    assert!(!left.staged && left.unstaged);
    assert_eq!(full_log(dir.path(), 10)[0].parents, [first]);

    // Untracked and unstaged work is not staged work.
    let err = commit_staged(dir.path(), &me(), "nothing").unwrap_err();
    assert!(err.to_string().contains("nothing is staged"), "{err}");
}

#[test]
fn unstage_and_discard_put_files_back() {
    let dir = repo("vcs-unstage-discard");
    write_file(&dir, GET, &request_yaml("Get", "https://one.example"));
    write_file(&dir, LIST, &request_yaml("List", "https://one.example"));
    commit(dir.path(), &me(), "base").unwrap();

    write_file(&dir, GET, &request_yaml("Get", "https://two.example"));
    write_file(&dir, LIST, &request_yaml("List", "https://two.example"));
    stage_paths(dir.path(), &paths(&[GET, LIST])).unwrap();
    unstage_paths(dir.path(), &paths(&[GET])).unwrap();
    let get = change(&dir, GET);
    assert!(!get.staged && get.unstaged, "unstaged, edit kept");
    assert!(read_file(&dir, GET).contains("two.example"));
    assert!(change(&dir, LIST).staged);

    discard_paths(dir.path(), &paths(&[GET])).unwrap();
    assert!(read_file(&dir, GET).contains("one.example"));
    assert!(
        status(dir.path())
            .unwrap()
            .changes
            .iter()
            .all(|c| c.path != GET),
        "discarded file is clean"
    );
    assert!(change(&dir, LIST).staged, "the other file is untouched");

    // Discard takes the staged edit with it: the file goes back to HEAD
    // in the index and the working tree alike.
    write_file(&dir, LIST, &request_yaml("List", "https://three.example"));
    discard_paths(dir.path(), &paths(&[LIST])).unwrap();
    assert!(read_file(&dir, LIST).contains("one.example"));
    assert!(status(dir.path()).unwrap().changes.is_empty());

    // An untracked file is deleted, and a folder it leaves empty goes too.
    write_file(
        &dir,
        "scratch/new.yaml",
        &request_yaml("New", "https://x.example"),
    );
    discard_paths(dir.path(), &paths(&["scratch/new.yaml"])).unwrap();
    assert!(!dir.path().join("scratch").exists());

    // A staged-as-new file is deleted from the index and the disk.
    write_file(
        &dir,
        "scratch/new.yaml",
        &request_yaml("New", "https://x.example"),
    );
    stage_paths(dir.path(), &paths(&["scratch/new.yaml"])).unwrap();
    discard_paths(dir.path(), &paths(&["scratch/new.yaml"])).unwrap();
    assert!(!dir.path().join("scratch/new.yaml").exists());
    assert!(status(dir.path()).unwrap().changes.is_empty());

    // Deletions stage, unstage and discard like edits.
    std::fs::remove_file(dir.path().join(GET)).unwrap();
    let deleted = change(&dir, GET);
    assert_eq!(deleted.state, "deleted");
    assert!(!deleted.staged && deleted.unstaged);
    discard_paths(dir.path(), &paths(&[GET])).unwrap();
    assert!(read_file(&dir, GET).contains("one.example"), "restored");

    std::fs::remove_file(dir.path().join(GET)).unwrap();
    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    let deleted = change(&dir, GET);
    assert!(deleted.staged && !deleted.unstaged, "deletion staged");
    unstage_paths(dir.path(), &paths(&[GET])).unwrap();
    let deleted = change(&dir, GET);
    assert!(!deleted.staged && deleted.unstaged);
    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    let id = commit_staged(dir.path(), &me(), "remove get").unwrap();
    let files = commit_files(dir.path(), &id);
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(
        (files[0].path.as_str(), files[0].state.as_str()),
        (GET, "deleted")
    );
}

#[test]
fn staging_paths_never_point_outside_the_repository() {
    let parent = TempDir::new("vcs-stage-traversal");
    let outside = parent.path().join("outside.yaml");
    std::fs::write(&outside, "name: Outside\n").unwrap();
    let dir = repo("vcs-stage-traversal-repo");
    write_file(&dir, GET, &request_yaml("Get", "https://one.example"));
    commit(dir.path(), &me(), "base").unwrap();

    for bad in [
        "../outside.yaml",
        "a/../../outside.yaml",
        "/etc/passwd",
        ".git/config",
        "",
    ] {
        assert!(
            stage_paths(dir.path(), &paths(&[bad])).is_err(),
            "stage {bad:?}"
        );
        assert!(
            unstage_paths(dir.path(), &paths(&[bad])).is_err(),
            "unstage {bad:?}"
        );
        assert!(
            discard_paths(dir.path(), &paths(&[bad])).is_err(),
            "discard {bad:?}"
        );
        assert!(file_diff(dir.path(), bad).is_err(), "diff {bad:?}");
    }
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "name: Outside\n"
    );
    assert!(
        dir.path().join(".git/config").exists(),
        "git internals untouched"
    );

    // A batch with one bad path changes nothing at all.
    write_file(&dir, GET, &request_yaml("Get", "https://two.example"));
    assert!(stage_paths(dir.path(), &paths(&[GET, "../outside.yaml"])).is_err());
    assert!(
        !change(&dir, GET).staged,
        "the good path was not staged either"
    );

    assert!(stage_paths(dir.path(), &paths(&["nope.yaml"])).is_err());
    assert!(discard_paths(dir.path(), &paths(&["nope.yaml"])).is_err());
}

#[test]
fn unstage_before_the_first_commit_makes_the_file_untracked_again() {
    let dir = repo("vcs-unstage-unborn");
    write_file(&dir, GET, &request_yaml("Get", "https://one.example"));
    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    assert!(change(&dir, GET).staged);
    unstage_paths(dir.path(), &paths(&[GET])).unwrap();
    let untracked = change(&dir, GET);
    assert!(!untracked.staged && untracked.unstaged);
    let err = commit_staged(dir.path(), &me(), "nothing").unwrap_err();
    assert!(err.to_string().contains("nothing is staged"), "{err}");

    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    let id = commit_staged(dir.path(), &me(), "first").unwrap();
    assert_eq!(full_log(dir.path(), 10)[0].id, id);
    assert!(status(dir.path()).unwrap().changes.is_empty());
}

#[test]
fn file_diff_shows_one_file_against_head() {
    let dir = repo("vcs-file-diff");
    write_file(&dir, GET, &request_yaml("Get", "https://one.example"));
    write_file(&dir, LIST, &request_yaml("List", "https://one.example"));
    let first = commit(dir.path(), &me(), "base").unwrap();
    assert_eq!(
        file_diff(dir.path(), GET).unwrap(),
        "",
        "clean file, no diff"
    );

    write_file(&dir, GET, &request_yaml("Get", "https://two.example"));
    write_file(&dir, LIST, &request_yaml("List", "https://two.example"));
    let diff = file_diff(dir.path(), GET).unwrap();
    assert!(diff.contains("-url: https://one.example"), "{diff}");
    assert!(diff.contains("+url: https://two.example"), "{diff}");
    assert!(!diff.contains("list.yaml"), "only the one file: {diff}");

    // Staged edits show too, and an untracked file with its content.
    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    assert!(
        file_diff(dir.path(), GET)
            .unwrap()
            .contains("+url: https://two.example")
    );
    write_file(
        &dir,
        "collections/api/new.yaml",
        &request_yaml("New", "https://new.example"),
    );
    let diff = file_diff(dir.path(), "collections/api/new.yaml").unwrap();
    assert!(diff.contains("+name: New"), "{diff}");

    // A staged deletion shows as removed lines.
    discard_paths(dir.path(), &paths(&[GET, LIST, "collections/api/new.yaml"])).unwrap();
    std::fs::remove_file(dir.path().join(GET)).unwrap();
    stage_paths(dir.path(), &paths(&[GET])).unwrap();
    let diff = file_diff(dir.path(), GET).unwrap();
    assert!(diff.contains("-name: Get"), "{diff}");

    // The root commit lists everything as new, by path.
    let files = commit_files(dir.path(), &first);
    let listed: Vec<(&str, &str)> = files
        .iter()
        .map(|f| (f.path.as_str(), f.state.as_str()))
        .collect();
    assert_eq!(listed, [(GET, "new"), (LIST, "new")]);
    assert!(commit_files(dir.path(), "not-a-commit").is_empty());
}

#[test]
fn commit_files_reports_modified_deleted_and_renamed() {
    let dir = repo("vcs-commit-files");
    write_file(&dir, GET, &request_yaml("Get", "https://one.example"));
    write_file(&dir, LIST, &request_yaml("List", "https://one.example"));
    write_file(
        &dir,
        "collections/api/old.yaml",
        &request_yaml("Old", "https://old.example"),
    );
    commit(dir.path(), &me(), "base").unwrap();

    write_file(&dir, GET, &request_yaml("Get", "https://two.example"));
    std::fs::remove_file(dir.path().join(LIST)).unwrap();
    std::fs::rename(
        dir.path().join("collections/api/old.yaml"),
        dir.path().join("collections/api/renamed.yaml"),
    )
    .unwrap();
    let id = commit(dir.path(), &me(), "second").unwrap();

    let files = commit_files(dir.path(), &id);
    let listed: Vec<(&str, &str)> = files
        .iter()
        .map(|f| (f.path.as_str(), f.state.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            (GET, "modified"),
            (LIST, "deleted"),
            ("collections/api/renamed.yaml", "renamed"),
        ]
    );
}

/// A bare origin, a seed repository that pushed to it, and a second clone:
/// two working copies of one remote, no network.
fn remote_pair(label: &str) -> (TempDir, TempDir, TempDir) {
    let origin = TempDir::new(&format!("{label}-origin"));
    git(origin.path(), &["init", "--bare"]);
    let seed = repo(&format!("{label}-seed"));
    write_file(&seed, GET, &request_yaml("Get", "https://one.example"));
    write_file(&seed, LIST, &request_yaml("List", "https://one.example"));
    commit(seed.path(), &me(), "base").unwrap();
    set_remote(seed.path(), origin.path().to_str().unwrap()).unwrap();
    push(seed.path()).unwrap();
    configure_identity(&seed);

    let other = TempDir::new(&format!("{label}-other"));
    clone_repo(origin.path().to_str().unwrap(), other.path()).unwrap();
    configure_identity(&other);
    (origin, seed, other)
}

#[test]
fn pull_fast_forwards_then_merges_a_diverged_branch() {
    let (_origin, seed, other) = remote_pair("vcs-pull-merge");

    // Behind only: a fast-forward.
    write_file(&other, LIST, &request_yaml("List", "https://two.example"));
    commit(other.path(), &me(), "list two").unwrap();
    push(other.path()).unwrap();
    let summary = pull(seed.path()).unwrap();
    assert!(summary.contains("Fast-forward"), "{summary}");
    assert!(read_file(&seed, LIST).contains("two.example"));
    assert!(status(seed.path()).unwrap().changes.is_empty());

    // Diverged on different files: a merge commit, both edits kept.
    write_file(&seed, GET, &request_yaml("Get", "https://seed.example"));
    let local = commit(seed.path(), &me(), "get seed").unwrap();
    write_file(&other, LIST, &request_yaml("List", "https://three.example"));
    let remote = commit(other.path(), &me(), "list three").unwrap();
    push(other.path()).unwrap();

    let summary = pull(seed.path()).unwrap();
    assert!(summary.contains("Merge made"), "{summary}");
    assert!(read_file(&seed, GET).contains("seed.example"));
    assert!(read_file(&seed, LIST).contains("three.example"));
    let st = status(seed.path()).unwrap();
    assert!(st.changes.is_empty(), "{:?}", st.changes);
    assert_eq!(
        (st.ahead, st.behind),
        (2, 0),
        "local commit and merge unpushed"
    );
    let log = full_log(seed.path(), 10);
    assert_eq!(log[0].parents.len(), 2, "a merge commit");
    assert!(log[0].parents.contains(&local));
    assert!(log[0].parents.contains(&remote));

    let summary = pull(seed.path()).unwrap();
    assert!(summary.contains("Up to date"), "{summary}");

    // The branch list carries the remote-tracking branch beside the
    // local one, without the symbolic origin/HEAD.
    let listed = branches(other.path()).unwrap();
    assert!(
        listed.iter().any(|b| b.is_head && !b.is_remote),
        "{listed:?}"
    );
    assert!(
        listed
            .iter()
            .any(|b| b.is_remote && b.name.starts_with("origin/") && !b.is_head),
        "{listed:?}"
    );
    assert!(
        listed.iter().all(|b| !b.name.ends_with("/HEAD")),
        "{listed:?}"
    );
}

#[test]
fn pull_conflict_names_the_file_and_leaves_it_for_the_panel() {
    let (_origin, seed, other) = remote_pair("vcs-pull-conflict");
    write_file(&seed, GET, &request_yaml("Get", "https://seed.example"));
    commit(seed.path(), &me(), "get seed").unwrap();
    write_file(&other, GET, &request_yaml("Get", "https://other.example"));
    commit(other.path(), &me(), "get other").unwrap();
    push(other.path()).unwrap();

    let err = pull(seed.path()).unwrap_err().to_string();
    assert!(err.contains(GET), "{err}");
    assert!(err.contains("conflicts panel"), "{err}");

    let conflicted = change(&seed, GET);
    assert_eq!(conflicted.state, "conflicted");
    assert!(conflicted.conflicted);
    assert_eq!(conflicts(seed.path()).unwrap().len(), 1);
    // Discarding is not how a conflict is settled.
    assert!(discard_paths(seed.path(), &paths(&[GET])).is_err());
    assert_eq!(conflicts(seed.path()).unwrap().len(), 1, "still standing");

    // Resolving and committing the staged result concludes the merge.
    let remaining = resolve_conflict(seed.path(), GET, &Resolution::Ours).unwrap();
    assert!(remaining.is_empty());
    let id = commit_staged(seed.path(), &me(), "merge").unwrap();
    assert_eq!(full_log(seed.path(), 10)[0].parents.len(), 2);
    assert_eq!(full_log(seed.path(), 10)[0].id, id);
    assert!(status(seed.path()).unwrap().changes.is_empty());
    assert!(
        !seed.path().join(".git/MERGE_HEAD").exists(),
        "merge concluded"
    );
    assert!(read_file(&seed, GET).contains("seed.example"));
}

#[test]
fn pull_refuses_to_overwrite_a_dirty_working_tree() {
    let (_origin, seed, other) = remote_pair("vcs-pull-dirty");
    write_file(&other, GET, &request_yaml("Get", "https://other.example"));
    commit(other.path(), &me(), "get other").unwrap();
    push(other.path()).unwrap();

    write_file(&seed, GET, &request_yaml("Get", "https://dirty.example"));
    let err = pull(seed.path()).unwrap_err().to_string();
    assert!(
        err.contains("would be overwritten"),
        "git's own words: {err}"
    );
    assert!(read_file(&seed, GET).contains("dirty.example"), "edit kept");
    let dirty = change(&seed, GET);
    assert!(dirty.unstaged && !dirty.conflicted);
}
