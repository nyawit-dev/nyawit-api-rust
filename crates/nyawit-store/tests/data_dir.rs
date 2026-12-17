use nyawit_store::{ReadOnly, load_session, open, open_app_data, save_session, session_array_len};
use nyawit_testkit::TempDir;

#[test]
fn a_second_process_gets_the_data_read_only_until_the_first_lets_go() {
    let dir = TempDir::new("data-dir-in-use");
    let first = open_app_data(dir.path()).unwrap();
    assert_eq!(first.read_only, None);
    save_session(&first.store, &"kept").unwrap();

    let second = open_app_data(dir.path()).unwrap();
    assert_eq!(second.read_only, Some(ReadOnly::InUse));
    let session: Option<String> = load_session(&second.store).unwrap();
    assert_eq!(session.as_deref(), Some("kept"), "it can still read");

    drop((first, second));
    let third = open_app_data(dir.path()).unwrap();
    assert_eq!(third.read_only, None);
}

#[test]
fn a_leftover_database_file_is_ignored() {
    let dir = TempDir::new("data-dir-legacy");
    std::fs::write(dir.path().join("nyawit.db"), b"not a database").unwrap();

    let data = open_app_data(dir.path()).unwrap();
    assert_eq!(data.read_only, None);
    save_session(&data.store, &"ours").unwrap();
    let session: Option<String> = load_session(&data.store).unwrap();
    assert_eq!(session.as_deref(), Some("ours"));
}

#[cfg(unix)]
#[test]
fn the_data_is_readable_by_its_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("data-dir-modes");
    let data_dir = dir.path().join("nyawit");
    let data = open_app_data(&data_dir).unwrap();
    save_session(&data.store, &"c").unwrap();

    let mode = |name: &str| {
        std::fs::metadata(data_dir.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(""), 0o700);
    for file in ["nyawit.lock", ".nyawit/session.json"] {
        assert_eq!(mode(file), 0o600, "{file}");
    }
}

#[test]
fn the_saved_session_s_arrays_can_be_counted_without_decoding() {
    let dir = TempDir::new("data-dir-session-len");
    let store = open(dir.path()).unwrap();
    assert_eq!(session_array_len(&store, "$.tabs").unwrap(), None);
    save_session(
        &store,
        &serde_json::json!({ "tabs": [1, {"x": 2}, "three"] }),
    )
    .unwrap();
    assert_eq!(session_array_len(&store, "$.tabs").unwrap(), Some(3));
    assert_eq!(session_array_len(&store, "$.missing").unwrap(), None);
}
