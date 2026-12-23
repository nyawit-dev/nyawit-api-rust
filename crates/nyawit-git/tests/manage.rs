//! Stash, tag and multi-remote management against throwaway repositories.
//! No network: remotes point at local paths or URLs never contacted, and
//! the one fetch/push pair talks to a second local repository.

use std::path::Path;

use nyawit_git::vcs::*;
use nyawit_testkit::TempDir;

fn me() -> GitIdentity {
    GitIdentity {
        name: "Nyawit Test".into(),
        email: "test@example.invalid".into(),
    }
}

/// A repository with one committed file, `a.txt` holding "one".
fn committed(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    init(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    commit(dir.path(), &me(), "first").unwrap();
    dir
}

fn write(path: &Path, name: &str, text: &str) {
    std::fs::write(path.join(name), text).unwrap();
}

fn read(path: &Path, name: &str) -> String {
    std::fs::read_to_string(path.join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn remotes_can_be_added_renamed_repointed_and_removed() {
    let dir = committed("manage-remotes");
    assert!(list_remotes(dir.path()).unwrap().is_empty());

    add_remote(dir.path(), "origin", "https://example.invalid/a.git").unwrap();
    add_remote(dir.path(), "upstream", "https://example.invalid/b.git").unwrap();
    let remotes = list_remotes(dir.path()).unwrap();
    assert_eq!(
        remotes.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["origin", "upstream"]
    );
    assert_eq!(remotes[0].url, "https://example.invalid/a.git");

    // A second remote under a taken name, and names that are options or
    // paths in disguise, are refused without changing anything.
    assert!(add_remote(dir.path(), "origin", "https://example.invalid/c.git").is_err());
    for bad in ["-f", "a/b", "..", "a b", ""] {
        assert!(
            add_remote(dir.path(), bad, "https://example.invalid/c.git").is_err(),
            "{bad}"
        );
    }
    assert!(add_remote(dir.path(), "mirror", "  ").is_err());
    assert_eq!(list_remotes(dir.path()).unwrap().len(), 2);

    set_remote_url(dir.path(), "upstream", "https://example.invalid/b2.git").unwrap();
    assert!(set_remote_url(dir.path(), "ghost", "https://example.invalid/x.git").is_err());
    rename_remote(dir.path(), "upstream", "fork").unwrap();
    assert!(rename_remote(dir.path(), "fork", "origin").is_err());
    let remotes = list_remotes(dir.path()).unwrap();
    assert_eq!(remotes[0].name, "fork");
    assert_eq!(remotes[0].url, "https://example.invalid/b2.git");

    remove_remote(dir.path(), "fork").unwrap();
    assert_eq!(list_remotes(dir.path()).unwrap().len(), 1);
    assert!(remove_remote(dir.path(), "fork").is_err());
}

#[test]
fn fetch_and_push_address_one_remote_of_several() {
    let dir = committed("manage-push");
    let other = TempDir::new("manage-push-other");
    // Bare, as a push target is: pushing into a checked-out branch of a
    // non-bare repository is refused by git itself.
    git2::Repository::init_bare(other.path()).unwrap();
    add_remote(dir.path(), "origin", "https://example.invalid/never.git").unwrap();
    add_remote(dir.path(), "local", other.path().to_str().unwrap()).unwrap();

    push_remote(dir.path(), "local").unwrap();
    // The other repository now holds the pushed branch.
    let pushed = git2::Repository::open(other.path()).unwrap();
    assert_eq!(pushed.branches(None).unwrap().count(), 1);
    assert!(fetch_remote(dir.path(), "local").is_ok());
    assert!(fetch_remote(dir.path(), "ghost").is_err());
    assert!(push_remote(dir.path(), "-f").is_err());
}

#[test]
fn tags_are_created_listed_and_deleted() {
    let dir = committed("manage-tags");
    create_tag(dir.path(), "v1.0.0", None, &me()).unwrap();
    create_tag(dir.path(), "v1.1.0", Some("Rilis berikutnya"), &me()).unwrap();

    let tags = list_tags(dir.path()).unwrap();
    assert_eq!(
        tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["v1.0.0", "v1.1.0"]
    );
    assert_eq!(tags[0].message, None, "lightweight");
    assert_eq!(tags[1].message.as_deref(), Some("Rilis berikutnya"));
    assert_eq!(tags[0].commit, tags[1].commit, "both peel to HEAD");

    // Existing tags never move; invalid names never land.
    assert!(create_tag(dir.path(), "v1.0.0", None, &me()).is_err());
    for bad in ["-f", "a/b", "a..b", ""] {
        assert!(create_tag(dir.path(), bad, None, &me()).is_err(), "{bad}");
    }

    delete_tag(dir.path(), "v1.0.0").unwrap();
    assert_eq!(list_tags(dir.path()).unwrap().len(), 1);
    assert!(delete_tag(dir.path(), "v1.0.0").is_err());
}

#[test]
fn stash_round_trips_and_keeps_entries_until_dropped() {
    let dir = committed("manage-stash");
    // A clean tree says so instead of stashing nothing.
    assert!(stash_push(dir.path(), &me(), "x", false).is_err());

    write(dir.path(), "a.txt", "two\n");
    write(dir.path(), "new.txt", "untracked\n");
    stash_push(dir.path(), &me(), "kerja sementara", true).unwrap();
    assert_eq!(read(dir.path(), "a.txt"), "one\n");
    assert!(
        !dir.path().join("new.txt").exists(),
        "untracked stashed too"
    );

    let stashes = list_stashes(dir.path()).unwrap();
    assert_eq!(stashes.len(), 1);
    assert_eq!(stashes[0].index, 0);
    assert!(stashes[0].message.contains("kerja sementara"));

    // Apply keeps the entry; pop applies and drops it.
    stash_apply(dir.path(), 0).unwrap();
    assert_eq!(read(dir.path(), "a.txt"), "two\n");
    assert_eq!(list_stashes(dir.path()).unwrap().len(), 1);
    write(dir.path(), "a.txt", "one\n");
    std::fs::remove_file(dir.path().join("new.txt")).unwrap();
    stash_pop(dir.path(), 0).unwrap();
    assert_eq!(read(dir.path(), "a.txt"), "two\n");
    assert!(list_stashes(dir.path()).unwrap().is_empty());

    // Drop discards without applying.
    stash_push(dir.path(), &me(), "buang", true).unwrap();
    stash_drop(dir.path(), 0).unwrap();
    assert_eq!(read(dir.path(), "a.txt"), "one\n");
    assert!(list_stashes(dir.path()).unwrap().is_empty());
    assert!(stash_pop(dir.path(), 0).is_err());
}
