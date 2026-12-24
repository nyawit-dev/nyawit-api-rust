    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn default_git_repo_follows_brunos_three_shapes() {
        let dir = TempDir::new("default-git-repo");
        let ws = dir.path().join("api-tim");
        let coll = ws.join("collections/Batamfast");
        std::fs::create_dir_all(&coll).unwrap();
        let collection = crate::domain::collection::Collection::new("Batamfast".to_owned());
        let folders = std::collections::HashMap::from([(collection.id.clone(), coll.clone())]);
        let collections = vec![collection];
        // Collection-level: no workspace .git, collection starts on itself.
        assert!(default_git_repo(&collections, &folders, &ws).starts_with("collection:"));
        // Workspace-level: .git only at the root starts on the workspace.
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        assert_eq!(
            default_git_repo(&collections, &folders, &ws),
            crate::services::repos::WORKSPACE_ID
        );
        // Hybrid: the collection's own .git wins for the first collection.
        std::fs::create_dir_all(coll.join(".git")).unwrap();
        assert!(default_git_repo(&collections, &folders, &ws).starts_with("collection:"));
    }

    #[test]
    fn data_dir_override_and_smoke_delay_parse() {
        assert_eq!(
            data_dir_from(Some("/tmp/nyawit-smoke".into())),
            PathBuf::from("/tmp/nyawit-smoke")
        );
        // Empty means unset: fall back to the platform data dir.
        assert!(data_dir_from(Some(String::new().into())).ends_with("nyawit"));
        assert!(data_dir_from(None).ends_with("nyawit"));
        assert_eq!(
            smoke_exit_delay(Some("1500")),
            Some(std::time::Duration::from_millis(1500))
        );
        assert_eq!(smoke_exit_delay(Some("soon")), None);
        assert_eq!(smoke_exit_delay(None), None);
    }

    /// Boot shows the window before the workspace is read: the
    /// placeholder holds no store or lock (nothing can be saved over the
    /// real data), input is held while it is up, and the background
    /// result then replaces it through `BootLoaded`.
    #[test]
    fn boot_placeholder_holds_input_until_the_background_load_lands() {
        let dir = TempDir::new("boot-placeholder");
        let mut state = load_inner(dir.path().to_path_buf(), false);
        assert!(state.boot_loading);
        assert!(state.store.is_none(), "no store before the load");
        assert!(state._data_lock.is_none(), "no data lock before the load");
        assert!(state.collections.is_empty());

        // Input that would edit the placeholder is held.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::NewCollection),
        );
        assert!(state.collections.is_empty(), "held input changed nothing");
        assert!(state.sidebar.folder_dialog.is_none());

        // The background load lands in the boot result slot; BootLoaded
        // swaps it in and clears the loading state.
        let loaded = load_workspace(
            &state.workspace_dir.clone(),
            "Default",
            true,
            Some(&state.collection_folders.clone()),
            &bruno_state_root(dir.path(), &state.workspace_dir.clone()),
        );
        *boot_result().lock().unwrap() = Some(loaded);
        let _ = crate::app::update::update(
            &mut state,
            Message::App(crate::message::AppMsg::BootLoaded),
        );
        assert!(!state.boot_loading, "loading cleared");
        assert!(state.store.is_some(), "the real store is in");
    }

    #[test]
    fn boot_placeholder_paints_the_saved_theme_not_the_default() {
        let dir = TempDir::new("boot-placeholder-theme");
        // First boot creates the workspace + state root layout.
        let state = load_inner(dir.path().to_path_buf(), false);
        let state_root = bruno_state_root(dir.path(), &state.workspace_dir.clone());
        std::fs::create_dir_all(state_root.join(".nyawit")).unwrap();
        std::fs::write(
            state_root.join(".nyawit/session.json"),
            r#"{"tabs":[],"theme_idx":3}"#,
        )
        .unwrap();
        let state = load_inner(dir.path().to_path_buf(), false);
        assert!(state.boot_loading);
        assert_eq!(state.theme_idx, 3, "saved theme, not Violet default");
        assert_eq!(crate::ui::theme::Palette::theme_idx(), 3);
        crate::ui::theme::Palette::set_theme_idx(0);
    }

    #[test]
    fn an_unreadable_session_is_backed_up_before_the_first_save_replaces_it() {
        let dir = TempDir::new("boot-unreadable-session");
        let unreadable = r#"{"tabs": "from a newer version"}"#;
        std::fs::create_dir_all(dir.path().join(".nyawit")).unwrap();
        std::fs::write(dir.path().join(".nyawit/session.json"), unreadable).unwrap();

        let mut state = load(dir.path().to_path_buf());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("couldn't be restored"), "{status}");
        let key = status
            .split_whitespace()
            .find_map(|word| word.strip_prefix("session_unreadable_"))
            .map(|rest| format!("session_unreadable_{}", rest.trim_end_matches('.')))
            .expect("the status names the backup");

        crate::app::session::persist_session(&mut state);
        let kept = std::fs::read_to_string(
            bruno_state_root(dir.path(), dir.path())
                .join(".nyawit")
                .join(format!("{key}.json")),
        )
        .unwrap();
        assert_eq!(kept, unreadable);
    }

    #[test]
    fn a_second_window_on_the_same_data_is_read_only_and_says_so() {
        let dir = TempDir::new("boot-second-window");
        let mut first = load(dir.path().to_path_buf());
        let second = load(dir.path().to_path_buf());

        assert_eq!(first.storage_error, None);
        let error = second.storage_error.clone().unwrap_or_default();
        assert!(error.contains("already open in another window"), "{error}");
        assert!(!second.store.as_ref().unwrap().writable());
        second.write(vec![nyawit_core::store::Change::PutEnvironment(
            crate::test_support::environments()[0].clone(),
        )]);
        // The first window seeds the global environment at boot, so the
        // workspace holds exactly that one environment file — and
        // nothing the read-only second window tried to write.
        persist_workspace_folders(&mut first);
        let stored = storage::bruno_workspace::global_environments(&first.workspace_dir);
        assert_eq!(
            stored.len(),
            1,
            "the second window can't overwrite the first one's data"
        );
        assert_eq!(
            stored[0].id,
            nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID
        );
    }

    #[test]
    fn the_global_environment_is_seeded_exactly_once() {
        let dir = TempDir::new("boot-global-seed");
        let globals = |state: &AppState| {
            state
                .environments
                .iter()
                .filter(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
                .count()
        };

        let first = load(dir.path().to_path_buf());
        assert_eq!(
            globals(&first),
            1,
            "a fresh workspace boots with the global scope"
        );
        let seeded =
            nyawit_core::domain::environment::global_environment(&first.environments).unwrap();
        assert_eq!(
            seeded.name,
            nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_NAME
        );
        assert!(!seeded.is_active && seeded.variables.is_empty());
        drop(first);

        // Idempotent across boots, in memory and in the workspace
        // files: the second boot loads the seeded copy (files win
        // there) instead of seeding again.
        let mut second = load(dir.path().to_path_buf());
        assert_eq!(
            globals(&second),
            1,
            "booting again doesn't duplicate the seed"
        );
        persist_workspace_folders(&mut second);
        let stored = storage::bruno_workspace::global_environments(&second.workspace_dir);
        assert_eq!(
            stored
                .iter()
                .filter(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
                .count(),
            1,
            "the workspace holds one global environment file"
        );
    }

    #[test]
    fn a_session_that_loses_a_tab_on_load_is_backed_up_first() {
        let dir = TempDir::new("boot-dropped-tab");
        let mut saved = serde_json::to_value(crate::test_support::full_session()).unwrap();
        saved["tabs"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"id": "broken", "method": "NOT_A_METHOD"}));
        let conn = storage::open(dir.path()).unwrap();
        nyawit_store::save_session(&conn, &saved).unwrap();
        drop(conn);

        let state = load(dir.path().to_path_buf());

        assert_eq!(state.tabs.tabs.len(), 2, "the readable tabs are restored");
        let status = state.status_message.clone().unwrap_or_default();
        assert!(
            status.starts_with(
                "1 tab couldn't be restored. The saved session was kept as session_unreadable_"
            ),
            "{status}"
        );
    }

    #[test]
    fn a_fresh_data_dir_boots_without_a_status() {
        let dir = TempDir::new("boot-fresh");
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.status_message, None);
        assert_eq!(state.storage_error, None);
    }

    #[test]
    fn a_workspace_that_fails_to_load_opens_read_only() {
        let dir = TempDir::new("boot-bad-workspace");
        let bad = dir.path().join("collections/bad");
        nyawit_store::collection_folder::create(&bad, "Bad").unwrap();
        std::fs::write(bad.join("broken.yml"), "info: [unclosed").unwrap();
        ensure_bruno_workspace(dir.path(), "WS").unwrap();

        let state = load(dir.path().to_path_buf());

        let error = state.storage_error.clone().unwrap_or_default();
        assert!(
            error.starts_with("Couldn't load your collections, so nothing is being saved"),
            "{error}"
        );
        assert!(
            !state.store.as_ref().unwrap().writable(),
            "an empty sidebar can't be saved over the data"
        );
    }

    #[test]
    fn history_with_unreadable_lines_still_boots() {
        let dir = TempDir::new("boot-bad-history");
        std::fs::create_dir_all(dir.path().join(".nyawit")).unwrap();
        std::fs::write(dir.path().join(".nyawit/history.jsonl"), "{not json").unwrap();
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.storage_error, None);
        assert_eq!(state.status_message, None);
    }

    #[test]
    fn a_database_that_cannot_open_is_reported_and_nothing_claims_to_save() {
        let dir = TempDir::new("boot-no-db");
        let blocked = dir.path().join("a-file-not-a-dir");
        std::fs::write(&blocked, b"").unwrap();
        let mut state = load(blocked);
        assert!(state.store.is_none());
        assert!(
            state
                .storage_error
                .as_deref()
                .is_some_and(|e| e.contains("nothing is being saved"))
        );

        state
            .tabs
            .active_tab_mut()
            .set_url("https://example.com".to_owned());
        state.tabs.active_tab_mut().modified = true;
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Request(crate::message::RequestMsg::SaveRequest),
        );
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::SaveDialog(crate::message::SaveDialogMsg::Confirm),
        );
        assert!(state.tabs.active_tab().modified, "still unsaved");
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.starts_with("Couldn't save"))
        );
    }

    #[test]
    fn a_failed_write_keeps_the_save_pending_and_says_so() {
        let dir = TempDir::new("boot-read-only");
        let mut state = load(dir.path().to_path_buf());
        // Session writes and workspace writes both fail from here on: the
        // session path and the secrets file path are directories, so the
        // atomic rename onto them fails.
        let state_root = bruno_state_root(dir.path(), dir.path());
        std::fs::create_dir_all(state_root.join(".nyawit/session.json")).unwrap();

        state.session_dirty = true;
        crate::app::session::persist_session(&mut state);
        crate::app::settle(&mut state, Task::none());
        assert!(state.session_dirty, "the next manual save retries");
        assert!(
            state
                .storage_error
                .as_deref()
                .is_some_and(|m| m.starts_with("Couldn't save"))
        );

        state.tabs.active_tab_mut().modified = true;
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Request(crate::message::RequestMsg::SaveRequest),
        );
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::SaveDialog(crate::message::SaveDialogMsg::Confirm),
        );
        crate::app::settle(&mut state, task);
        // The request itself saves into its collection folder even
        // while the local session state cannot be written.
        assert!(!state.tabs.active_tab().modified);
        assert!(state.session_dirty, "the session save stays pending");
    }

    /// A Bruno-style folder registered in the data dir merges its
    /// collection beside the workspace's own at load, and a save writes
    /// its edits back to the folder — never into the workspace files.
    #[test]
    fn a_registered_collection_folder_merges_at_load_and_saves_to_its_own_folder() {
        let dir = TempDir::new("boot-collection-folder");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        std::fs::write(
            folder.join("login.yml"),
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: https://x.io/login\n",
        )
        .unwrap();
        let mut registry = nyawit_store::CollectionFolderRegistry::load_or_create(
            &bruno_state_root(&data_dir, &data_dir),
        )
        .unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = load(data_dir.clone());
        let collection = state
            .collections
            .iter()
            .find(|c| c.name == "Demo")
            .expect("the folder's collection merged at load")
            .clone();
        assert_eq!(
            state.folder_collections.get(&collection.id),
            Some(&folder),
            "the collection is known to live in the folder"
        );
        let request_id = {
            let requests = state.requests.get(&collection.id).expect("bucket");
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].name, "Login");
            requests[0].id.clone()
        };

        // An in-memory edit saved through the usual path lands in the
        // folder's YAML and nowhere in the workspace files. The request
        // loads in full first, as clicking it would.
        crate::app::lazy::load_request(&mut state, &request_id);
        state.requests.get_mut(&collection.id).unwrap()[0].url = "https://x.io/changed".to_owned();
        persist_workspace_folders(&mut state);
        let text = std::fs::read_to_string(folder.join("login.yml")).unwrap();
        assert!(text.contains("x.io/changed"), "folder updated: {text}");
        assert!(
            !yaml_files(&state.workspace_dir).contains("x.io/changed"),
            "the workspace files must not gain a copy of the folder's request"
        );
        assert!(
            !yaml_files(&state.workspace_dir).contains("Login"),
            "nor the folder collection itself"
        );

        // Rebooting reads the edited folder back under the same ids.
        let rebooted = load(data_dir);
        let again = rebooted.requests.get(&collection.id).expect("bucket");
        assert_eq!(again[0].id, request_id);
        assert_eq!(again[0].url, "https://x.io/changed");
    }

    /// A folder's environments merge at load beside the workspace's, an
    /// edit saves back to the folder's `environments/`, and the store
    /// path never writes a shadow copy into the workspace files.
    #[test]
    fn a_folders_environments_merge_and_save_back_to_the_folder() {
        let dir = TempDir::new("boot-folder-env");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        std::fs::write(
            folder.join("login.yml"),
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: \"{{baseUrl}}/login\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(folder.join("environments")).unwrap();
        std::fs::write(
            folder.join("environments/dev.yml"),
            "name: dev\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n",
        )
        .unwrap();
        let mut registry = nyawit_store::CollectionFolderRegistry::load_or_create(
            &bruno_state_root(&data_dir, &data_dir),
        )
        .unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = load(data_dir);
        let env = state
            .environments
            .iter()
            .find(|e| e.name == "dev")
            .expect("the folder environment merged")
            .clone();
        assert_eq!(
            state.folder_environments.get(&env.id),
            Some(&folder),
            "the environment is known to live in the folder"
        );

        // The store path drops folder-environment writes…
        let mut edited = env.clone();
        edited
            .variables
            .insert("baseUrl".to_owned(), "https://changed.example".to_owned());
        state.write(vec![nyawit_core::store::Change::PutEnvironment(
            edited.clone(),
        )]);
        let _ = state.db();
        assert!(
            !yaml_files(&state.workspace_dir).contains("changed.example"),
            "no shadow copy in the workspace files"
        );

        // …and the save path writes it back to the folder.
        if let Some(env) = state.environments.iter_mut().find(|e| e.name == "dev") {
            env.variables
                .insert("baseUrl".to_owned(), "https://changed.example".to_owned());
        }
        persist_workspace_folders(&mut state);
        let text = std::fs::read_to_string(folder.join("environments/dev.yml")).unwrap();
        assert!(
            text.contains("changed.example"),
            "folder env updated: {text}"
        );
        assert!(
            !yaml_files(&state.workspace_dir).contains("changed.example"),
            "still nothing in the workspace files"
        );
    }

    /// A collection folder environment's secret: the value set in the
    /// app persists in local app data keyed to that folder, the
    /// folder's environment file keeps only the name, and a restart
    /// restores the value.
    #[test]
    fn a_folder_environments_secret_survives_restart_outside_the_folder() {
        let dir = TempDir::new("boot-folder-env-secret");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        std::fs::create_dir_all(folder.join("environments")).unwrap();
        std::fs::write(
            folder.join("environments/dev.yml"),
            "name: dev\nvariables:\n  - name: apiKey\n    secret: true\n",
        )
        .unwrap();
        let mut registry = nyawit_store::CollectionFolderRegistry::load_or_create(
            &bruno_state_root(&data_dir, &data_dir),
        )
        .unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = load(data_dir.clone());
        let env = state
            .environments
            .iter_mut()
            .find(|e| e.name == "dev")
            .expect("the folder environment merged");
        assert_eq!(env.variables["apiKey"], "", "no value yet on this machine");
        env.variables
            .insert("apiKey".to_owned(), "folder-s3cret".to_owned());
        persist_workspace_folders(&mut state);

        let text = std::fs::read_to_string(folder.join("environments/dev.yml")).unwrap();
        assert!(!text.contains("folder-s3cret"), "{text}");
        assert!(text.contains("secret: true"), "{text}");
        let stored = nyawit_store::env_secrets::load(&bruno_state_root(
            &state.data_dir,
            &state.workspace_dir,
        ))
        .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].owner, folder.to_string_lossy().replace('\\', "/"));

        drop(state);
        let rebooted = load(data_dir);
        let env = rebooted
            .environments
            .iter()
            .find(|e| e.name == "dev")
            .expect("the folder environment after restart");
        assert_eq!(env.variables["apiKey"], "folder-s3cret");
    }

    /// Converting a workspace-native collection writes its folder,
    /// registers it, and removes the workspace copy; the reload reads
    /// it back from the folder.
    #[test]
    fn converting_a_workspace_collection_moves_it_into_a_folder() {
        let dir = TempDir::new("convert-collection");
        let data_dir = dir.path().join("data");
        let mut state = load(data_dir.clone());
        let mut collection = crate::domain::collection::Collection::new("ConvertMe".to_owned());
        let old_id = collection.id.clone();
        let mut request =
            SavedRequest::new_in_group(old_id.clone(), None, "ConvertMeReq".to_owned(), 0);
        request.url = "https://x.io/convert".to_owned();
        state
            .requests
            .entry(old_id.clone())
            .or_default()
            .push(request);
        state.collections.push(collection.clone());
        collection.name = "ConvertMe".to_owned();

        let parent = dir.path().join("converted");
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Workspace(
                crate::message::WorkspaceMsg::CollectionConvertPicked(Some(parent.clone())),
            ),
        );

        let folder = parent.join("convertme");
        assert!(
            folder.join("convertmereq.yml").is_file(),
            "folder file written"
        );
        let text = std::fs::read_to_string(folder.join("convertmereq.yml")).unwrap();
        assert!(text.contains("ConvertMeReq"), "{text}");

        let converted = state
            .collections
            .iter()
            .find(|c| c.name == "ConvertMe")
            .expect("still listed, now from the folder");
        assert_eq!(state.folder_collections.get(&converted.id), Some(&folder));
        assert_ne!(converted.id, old_id, "the folder read rekeys the id");
        assert_eq!(state.requests[&converted.id][0].name, "ConvertMeReq");
        assert!(
            !yaml_files(&state.workspace_dir).contains("ConvertMeReq"),
            "the workspace copy is gone"
        );
        assert!(
            state
                .collection_folders
                .recent()
                .iter()
                .any(|f| f.path == folder),
            "and the folder is registered"
        );
    }

    /// The text of every YAML file a workspace folder holds, for asserting
    /// that stripped values never reached disk.
    fn yaml_files(dir: &std::path::Path) -> String {
        fn walk(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != ".nyawit") {
                        walk(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "yaml" || e == "yml") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut out = String::new();
        walk(dir, &mut out);
        out
    }

    #[test]
    fn a_legacy_native_workspace_migrates_at_boot_with_a_backup() {
        let dir = TempDir::new("boot-legacy-migration");
        let collection_dir = dir.path().join("collections/payments-api-col1");
        std::fs::create_dir_all(&collection_dir).unwrap();
        std::fs::write(
            dir.path().join("workspace.nyawit.yaml"),
            "nyawit: 1\nkind: workspace\nname: Team\n",
        )
        .unwrap();
        std::fs::write(
            collection_dir.join("collection.nyawit.yaml"),
            "nyawit: 1\nkind: collection\nid: col-1\nname: Payments API\ncreated_at: 7\n",
        )
        .unwrap();
        std::fs::write(
            collection_dir.join("ping.nyawit.yaml"),
            "nyawit: 1\nkind: request\nid: req-1\ncollection_id: col-1\nsort_order: 1\nname: Ping\nmethod: Get\nurl: https://api.example/ping\nheaders: []\nparams: []\nbody: ''\nbody_type: None\nauth_type: None\nbearer_token: ''\nbasic_user: ''\nbasic_pass: ''\napi_key_name: ''\napi_key_value: ''\napi_key_location: Header\nform_data_fields: []\ncookie_string: ''\ncookies: []\npre_request_script: ''\ntest_script: ''\n",
        )
        .unwrap();

        let state = load(dir.path().to_path_buf());
        assert_eq!(state.storage_error, None);
        assert_eq!(state.collections.len(), 1);
        assert_eq!(state.collections[0].name, "Payments API");
        assert_eq!(state.requests.values().flatten().count(), 1);
        assert!(nyawit_store::bruno_workspace::is_workspace(dir.path()));
        assert!(!collection_dir.exists());
        let backups: Vec<_> = std::fs::read_dir(dir.path().join(".nyawit"))
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("native-backup-")
            })
            .collect();
        assert_eq!(backups.len(), 1, "one migration backup");
        assert!(
            backups[0]
                .path()
                .join("collections/payments-api-col1/ping.nyawit.yaml")
                .is_file()
        );
        let files = yaml_files(dir.path());
        assert!(files.contains("Ping"), "{files}");
        assert!(!files.contains("req-1"), "no legacy id in Bruno files");
    }
